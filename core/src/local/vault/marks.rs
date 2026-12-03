//! The trash, Archive, favorites, and several items at once, on a local
//! vault (the meta repo's DESIGN.md, "A local vault in the core (piece 4)",
//! "The rest"). Each sets one member of an item's text (`deletedDate`,
//! `archivedDate`, `favorite`, `folderId`) and leaves every other byte as it
//! was, `revisionDate` included; deleting for good takes an item in the trash
//! out and puts its id and date in `removed`. Each is a change (edit.rs), so
//! one another PassBundle made to the same item since is refused, and a bulk
//! action leaves just that item.
//!
//! A bulk action plans with an account's rules (`app::bulk::plan`), which
//! with no organizations leave only "gone", "not in the trash", and "asks
//! for the master password"; a kind this version doesn't know is trashed,
//! restored, and deleted for good, and left for anything else.

use serde_json::{json, Value};

use super::super::edit::{Change, List, Step};
use super::super::items;
use super::{may_change, LocalError, LocalVault, Open};
use crate::app::bulk::{self, Bulk, Outcome, Plan, Skip, Step as Planned};
use crate::local::FileError;
use crate::vault::{now_iso8601, ItemKind};

impl LocalVault {
    /// Moves an item to the trash. One in the trash already stays as it is.
    pub fn trash(&mut self, id: &str) -> Result<(), LocalError> {
        self.mark(id, &Bulk::Trash)
    }

    /// Archives an item, or takes it out of the archive (`archived` false).
    /// One in the trash is refused (`InTrash`, "Restore it first."), as for
    /// an account, and nothing is saved.
    pub fn set_archived(&mut self, id: &str, archived: bool) -> Result<(), LocalError> {
        self.mark(id, &Bulk::Archive(archived))
    }

    /// Favorites an item, or not.
    pub fn set_favorite(&mut self, id: &str, favorite: bool) -> Result<(), LocalError> {
        self.mark(id, &Bulk::Favorite(favorite))
    }

    /// One item's mark, saved: refused as a bulk action of that one item
    /// would leave it, and nothing saved when it's as asked already.
    fn mark(&mut self, id: &str, action: &Bulk) -> Result<(), LocalError> {
        may_change(true)?;
        let open = self.unlocked()?;
        let item = open.vault.item(id).ok_or(LocalError::NoSuchItem)?;
        let already = match action {
            Bulk::Trash => item.deleted,
            _ if item.deleted => return Err(LocalError::InTrash),
            _ if matches!(item.kind, ItemKind::Other(_)) => return Err(LocalError::NewerKind),
            Bulk::Archive(archived) => item.archived == *archived,
            Bulk::Favorite(favorite) => item.favorite == *favorite,
            _ => false,
        };
        if already {
            return Ok(());
        }
        let mut change = Change::default();
        open.marked(id, action, &now_iso8601(), &mut change)?;
        self.commit(&change)
    }

    /// What `bulk` would do with these items, from the vault as this process
    /// last opened or saved it: which it would act on, and which it would
    /// leave, with why. Nothing is saved.
    pub fn bulk_plan(&self, ids: &[String], action: &Bulk) -> Result<Plan, LocalError> {
        may_change(true)?;
        let (steps, skipped) = self.planned(ids, action, false)?;
        Ok(Plan {
            go: steps.into_iter().map(|(id, _)| id).collect(),
            skipped,
        })
    }

    /// Does one thing to several items, in one save. Items it may not do it
    /// to are left as they are, with why (`bulk_plan`), and so is each that
    /// another PassBundle changed since (`Skip::Changed`); the rest are
    /// saved. Items that ask for the master password are done only when
    /// it's given here (`typed`, in NFC): checked first, and when it's wrong
    /// nothing is done at all. Giving it doesn't open their secrets.
    pub fn bulk(
        &mut self,
        ids: &[String],
        action: &Bulk,
        typed: Option<&[u8]>,
    ) -> Result<Outcome, LocalError> {
        may_change(true)?;
        if let Some(typed) = typed {
            self.check_master_password(typed)?;
        }
        let (steps, mut skipped) = self.planned(ids, action, typed.is_some())?;
        let mut done = Vec::new();
        let mut change = Change::default();
        let now = now_iso8601();
        let open = self.unlocked()?;
        for (id, step) in steps {
            match step {
                Planned::Already => done.push(id),
                _ => open.marked(&id, action, &now, &mut change)?,
            }
        }
        let going: Vec<String> = change.steps.iter().map(|s| s.id.clone()).collect();
        if !going.is_empty() {
            let left = self.commit_each(change, true)?;
            for id in going {
                if left.contains(&id) {
                    skipped.push((id, Skip::Changed));
                } else {
                    done.push(id);
                }
            }
        }
        Ok(Outcome {
            done,
            skipped,
            failed: Vec::new(),
            error: None,
            synced: true,
        })
    }

    /// An account's plan for a bulk action, on this vault: each item's part,
    /// and the items it leaves. A kind this version doesn't know is left for
    /// anything but the trash, restoring, and deleting for good.
    #[allow(clippy::type_complexity)]
    fn planned(
        &self,
        ids: &[String],
        action: &Bulk,
        password_given: bool,
    ) -> Result<(Vec<(String, Planned)>, Vec<(String, Skip)>), LocalError> {
        let open = self.unlocked()?;
        let (steps, mut skipped) = bulk::plan(&open.vault, ids, action, |item| {
            password_given || self.may_use(item)
        })
        .map_err(|error| match error {
            crate::Error::Damaged("no such folder") => LocalError::NoSuchFolder,
            error => LocalError::Core(error),
        })?;
        let for_any_kind = matches!(action, Bulk::Trash | Bulk::Restore | Bulk::DeleteForever);
        let mut kept = Vec::with_capacity(steps.len());
        for (id, step) in steps {
            let newer = open
                .vault
                .item(&id)
                .is_some_and(|item| matches!(item.kind, ItemKind::Other(_)));
            if newer && !for_any_kind {
                skipped.push((id, Skip::NewerKind));
            } else {
                kept.push((id, step));
            }
        }
        Ok((kept, skipped))
    }
}

impl Open {
    /// Adds what `action` does to one item to `change`: its one member set,
    /// in its text as this process has it, or for deleting for good its
    /// text taken out and its id and date in `removed`. A move to a folder
    /// needs the folder on the disk too.
    fn marked(
        &self,
        id: &str,
        action: &Bulk,
        now: &str,
        change: &mut Change,
    ) -> Result<(), LocalError> {
        let was = self.text_of(List::Items, id)?;
        let fresh = match action {
            Bulk::Trash => json!({ "deletedDate": now }),
            Bulk::Restore => json!({ "deletedDate": null }),
            Bulk::Archive(true) => json!({ "archivedDate": now }),
            Bulk::Archive(false) => json!({ "archivedDate": null }),
            Bulk::Favorite(favorite) => json!({ "favorite": favorite }),
            Bulk::Folder(folder) => {
                change.folders.extend(folder.clone());
                json!({ "folderId": folder })
            }
            Bulk::DeleteForever => {
                change.steps.push(Step {
                    list: List::Items,
                    id: id.to_owned(),
                    was: Some(was),
                    now: None,
                });
                change.removed.push((id.to_owned(), now.to_owned()));
                return Ok(());
            }
            // A local vault has no shared folders: `plan` leaves every item.
            Bulk::SharedFolder { .. } => return Err(LocalError::NoOrganizations),
        };
        let Value::Object(fresh) = fresh else {
            unreachable!("an object")
        };
        let key = self.kept.vault().user_key();
        let now = items::merged(&was, &fresh, key).ok_or(LocalError::OnDisk(FileError::Damaged))?;
        change.steps.push(Step {
            list: List::Items,
            id: id.to_owned(),
            was: Some(was),
            now: Some(now),
        });
        Ok(())
    }
}
