//! The trash, Archive, favorites, and several items at once, on a local
//! vault (vault/marks.rs): each sets only its own member of an item's text,
//! deleting for good takes only an item in the trash, a bulk action keeps to
//! an account's rules and goes in one save, and each is made again on
//! another handle's save: a different item kept, the same item refused (or,
//! in a bulk action, left with why), nothing lost.

use std::fs;

use serde_json::Value;
use zeroize::Zeroizing;

use super::super::read::read_header;
use super::super::*;
use super::merging::{item_text_of, Other};
use super::saving::Sandbox;
use super::vault::{login, made, typed, vectors_vault};
use crate::app::{Bulk, Skip};
use crate::vault::ItemDraft;

/// A member of an item's text, as it's stored.
fn member(text: &str, name: &str) -> Value {
    serde_json::from_str::<Value>(text).unwrap()[name].clone()
}

/// The item's text with one member as `was` in place of what it is now:
/// the text it had, if nothing else changed.
fn with_member(text: &str, name: &str, was: &str) -> String {
    let now = format!("\"{name}\":{}", member(text, name));
    assert_eq!(text.matches(&now).count(), 1, "{now} in {text}");
    text.replace(&now, &format!("\"{name}\":{was}"))
}

/// How many times the vault's file on the disk was saved.
fn saves(sandbox: &Sandbox, vault: &LocalVault) -> u64 {
    let file = fs::File::open(sandbox.vault_dir(vault.id()).join("vault")).unwrap();
    read_header(file).unwrap().header.saved
}

/// The vault as it is on the disk, opened again.
fn on_disk(local: &Local, vault: &LocalVault) -> LocalVault {
    let mut again = LocalVault::locked(local, vault.id().clone());
    again.unlock(&typed("decomposed")).unwrap();
    again
}

fn item<'a>(vault: &'a LocalVault, id: &str) -> Option<&'a crate::vault::Item> {
    vault.vault().unwrap().item(id)
}

fn ids(list: &[&str]) -> Vec<String> {
    list.iter().map(|id| (*id).to_owned()).collect()
}

fn skipped(skipped: &[(String, Skip)]) -> Vec<(&str, Skip)> {
    skipped
        .iter()
        .map(|(id, why)| (id.as_str(), *why))
        .collect()
}

#[test]
fn the_trash_sets_only_its_date_restores_archived_items_to_archive_and_deletes_for_good_only_from_it(
) {
    let (sandbox, local, mut vault) = made();
    let a = vault.save(None, &login("A", "pw-a")).unwrap();
    let b = vault.save(None, &login("B", "pw-b")).unwrap();
    let before = item_text_of(&vault, &a);

    vault.trash(&a).unwrap();
    let after = item_text_of(&vault, &a);
    let date = member(&after, "deletedDate");
    assert!(date.is_string());
    // Every other byte as it was, its revision date included.
    assert_eq!(with_member(&after, "deletedDate", "null"), before);
    assert!(item(&vault, &a).unwrap().deleted);
    // In the trash already: nothing changes, and nothing is saved.
    let count = saves(&sandbox, &vault);
    vault.trash(&a).unwrap();
    assert_eq!(item_text_of(&vault, &a), after);
    assert_eq!(saves(&sandbox, &vault), count);

    // An archived item goes to the trash and comes back to Archive.
    vault.set_archived(&b, true).unwrap();
    let archived = member(&item_text_of(&vault, &b), "archivedDate");
    vault.trash(&b).unwrap();
    assert_eq!(
        vault.set_archived(&b, false),
        Err(LocalError::InTrash),
        "restore it first"
    );
    let outcome = vault.bulk(&ids(&[&b]), &Bulk::Restore, None).unwrap();
    assert_eq!(outcome.done, ids(&[&b]));
    let restored = item_text_of(&vault, &b);
    assert_eq!(member(&restored, "deletedDate"), Value::Null);
    assert_eq!(member(&restored, "archivedDate"), archived);
    assert!(item(&vault, &b).unwrap().archived && !item(&vault, &b).unwrap().deleted);

    // Deleting for good takes only what's in the trash.
    let outcome = vault
        .bulk(&ids(&[&a, &b]), &Bulk::DeleteForever, None)
        .unwrap();
    assert_eq!(outcome.done, ids(&[&a]));
    assert_eq!(skipped(&outcome.skipped), [(b.as_str(), Skip::NotInTrash)]);
    assert!(item(&vault, &a).is_none());
    let body: Value = serde_json::from_str(vault.body_text().unwrap()).unwrap();
    let removed = body["removed"].as_array().unwrap();
    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0]["id"], a.as_str());
    assert!(removed[0]["date"].is_string());
    // And it's so on the disk.
    let disk = on_disk(&local, &vault);
    assert!(item(&disk, &a).is_none() && item(&disk, &b).unwrap().archived);
}

#[test]
fn archive_and_favorites_set_only_their_own_member_and_nothing_is_saved_when_its_so_already() {
    let (sandbox, local, mut vault) = made();
    let a = vault.save(None, &login("A", "pw-a")).unwrap();
    let folder = vault.create_folder("Work").unwrap();

    let before = item_text_of(&vault, &a);
    vault.set_archived(&a, true).unwrap();
    let after = item_text_of(&vault, &a);
    assert!(member(&after, "archivedDate").is_string());
    assert_eq!(with_member(&after, "archivedDate", "null"), before);
    let count = saves(&sandbox, &vault);
    vault.set_archived(&a, true).unwrap();
    assert_eq!(saves(&sandbox, &vault), count);
    vault.set_archived(&a, false).unwrap();
    assert_eq!(item_text_of(&vault, &a), before);

    vault.set_favorite(&a, true).unwrap();
    let after = item_text_of(&vault, &a);
    assert_eq!(with_member(&after, "favorite", "false"), before);
    assert!(item(&vault, &a).unwrap().favorite);
    let count = saves(&sandbox, &vault);
    vault.set_favorite(&a, true).unwrap();
    assert_eq!(saves(&sandbox, &vault), count);
    vault.set_favorite(&a, false).unwrap();

    // A folder for several, only its own member too.
    let outcome = vault
        .bulk(&ids(&[&a]), &Bulk::Folder(Some(folder.clone())), None)
        .unwrap();
    assert_eq!(outcome.done, ids(&[&a]));
    let after = item_text_of(&vault, &a);
    assert_eq!(with_member(&after, "folderId", "null"), before);
    let disk = on_disk(&local, &vault);
    assert_eq!(
        item(&disk, &a).unwrap().folder_id.as_deref(),
        Some(folder.as_str())
    );
    // An item that isn't there.
    assert_eq!(
        vault.set_favorite("nope", true),
        Err(LocalError::NoSuchItem)
    );
    assert_eq!(vault.trash("nope"), Err(LocalError::NoSuchItem));
}

#[test]
fn a_bulk_action_keeps_to_an_accounts_rules_and_goes_in_one_save() {
    let (sandbox, _local, mut vault) = made();
    let a = vault.save(None, &login("A", "pw-a")).unwrap();
    let b = vault.save(None, &login("B", "pw-b")).unwrap();
    let mut asks = login("Asks", "pw-c");
    asks.reprompt = Some(true);
    let c = vault.save(None, &asks).unwrap();
    let trashed = vault.save(None, &login("Trashed", "pw-d")).unwrap();
    vault.trash(&trashed).unwrap();
    let all = ids(&[&a, &b, &c, &trashed, "gone", &a]);

    let plan = vault.bulk_plan(&all, &Bulk::Archive(true)).unwrap();
    assert_eq!(plan.go, [a.clone(), b.clone()]);
    assert_eq!(
        skipped(&plan.skipped),
        [
            (c.as_str(), Skip::MasterPassword),
            (trashed.as_str(), Skip::Gone),
            ("gone", Skip::Gone),
        ]
    );
    let plan = vault.bulk_plan(&all, &Bulk::DeleteForever).unwrap();
    assert_eq!(plan.go, ids(&[&trashed]));
    let plan = vault
        .bulk_plan(
            &all,
            &Bulk::SharedFolder {
                to: "folder".into(),
                from: None,
            },
        )
        .unwrap_err();
    assert_eq!(plan, LocalError::NoSuchFolder);
    assert_eq!(
        vault.bulk_plan(&all, &Bulk::Folder(Some("nope".into()))),
        Err(LocalError::NoSuchFolder)
    );

    // Without the master password: the item that asks for it is left.
    let count = saves(&sandbox, &vault);
    let outcome = vault.bulk(&all, &Bulk::Favorite(true), None).unwrap();
    assert_eq!(outcome.done, [a.clone(), b.clone()]);
    assert_eq!(saves(&sandbox, &vault), count + 1, "one save for all");
    assert!(!item(&vault, &c).unwrap().favorite);
    // A wrong one does nothing at all.
    assert!(matches!(
        vault.bulk(&all, &Bulk::Favorite(false), Some(b"not it at all")),
        Err(LocalError::WrongPassword { .. })
    ));
    assert_eq!(saves(&sandbox, &vault), count + 1);
    assert!(item(&vault, &a).unwrap().favorite);
    // The right one, typed either way, takes it in too, without opening its
    // secrets.
    let outcome = vault
        .bulk(&all, &Bulk::Archive(true), Some(&typed("decomposed")))
        .unwrap();
    assert_eq!(outcome.done, [a.clone(), b.clone(), c.clone()]);
    assert!(item(&vault, &c).unwrap().archived);
    assert!(!vault.may_use(item(&vault, &c).unwrap()));
    // As asked already: done, with no save.
    let count = saves(&sandbox, &vault);
    let outcome = vault
        .bulk(
            &ids(&[&a, &b]),
            &Bulk::Archive(true),
            Some(&typed("composed")),
        )
        .unwrap();
    assert_eq!(outcome.done, [a.clone(), b.clone()]);
    assert_eq!(saves(&sandbox, &vault), count);
}

#[test]
fn a_kind_a_newer_passbundle_made_goes_to_the_trash_and_back_and_is_left_for_anything_else() {
    let (_sandbox, _local, mut vault) = vectors_vault("laterVersion");
    let newer = vault
        .vault()
        .unwrap()
        .items
        .iter()
        .find(|i| matches!(i.kind, crate::vault::ItemKind::Other(_)))
        .expect("the later version's kind")
        .id
        .clone();
    let before = item_text_of(&vault, &newer);
    assert_eq!(vault.set_favorite(&newer, true), Err(LocalError::NewerKind));
    assert_eq!(vault.set_archived(&newer, true), Err(LocalError::NewerKind));
    let outcome = vault
        .bulk(&ids(&[&newer]), &Bulk::Favorite(true), None)
        .unwrap();
    assert_eq!(
        skipped(&outcome.skipped),
        [(newer.as_str(), Skip::NewerKind)]
    );
    assert_eq!(item_text_of(&vault, &newer), before);

    vault.trash(&newer).unwrap();
    assert_eq!(
        with_member(&item_text_of(&vault, &newer), "deletedDate", "null"),
        before
    );
    let outcome = vault.bulk(&ids(&[&newer]), &Bulk::Restore, None).unwrap();
    assert_eq!(outcome.done, ids(&[&newer]));
    assert_eq!(
        item_text_of(&vault, &newer),
        before,
        "what it doesn't know kept"
    );
    vault.trash(&newer).unwrap();
    let outcome = vault
        .bulk(&ids(&[&newer]), &Bulk::DeleteForever, None)
        .unwrap();
    assert_eq!(outcome.done, ids(&[&newer]));
    assert!(vault.vault().unwrap().item(&newer).is_none());
}

/// A vault with three items, open in two handles.
fn two_handles() -> (Sandbox, Local, LocalVault, LocalVault, [String; 3]) {
    let (sandbox, local, mut a) = made();
    let x = a.save(None, &login("X", "pw-x")).unwrap();
    let y = a.save(None, &login("Y", "pw-y")).unwrap();
    let z = a.save(None, &login("Z", "pw-z")).unwrap();
    let key = a.user_key().unwrap().clone();
    let mut b = LocalVault::locked(&local, a.id().clone());
    b.unlock_with_key(&key).unwrap();
    (sandbox, local, a, b, [x, y, z])
}

/// An item as it is, with another password.
fn with_password(vault: &LocalVault, id: &str, password: &str) -> ItemDraft {
    let mut draft = ItemDraft::of(item(vault, id).unwrap());
    draft.password = Some(Zeroizing::new(password.to_owned()));
    draft
}

#[test]
fn the_trash_archive_and_favorites_made_again_on_another_handles_save_keep_both_and_refuse_the_same_item(
) {
    let (_sandbox, local, mut a, mut b, [x, y, z]) = two_handles();
    // Different items: both kept, whichever saves first.
    a.trash(&x).unwrap();
    b.set_archived(&y, true).unwrap();
    a.set_favorite(&z, true).unwrap();
    let disk = on_disk(&local, &a);
    assert!(item(&disk, &x).unwrap().deleted);
    assert!(item(&disk, &y).unwrap().archived);
    assert!(item(&disk, &z).unwrap().favorite);

    // The same item: B's edit of Z, which A favorited since, is refused, and
    // B shows A's favorite; made again, it's saved.
    let typed_in_b = with_password(&b, &z, "pw-b");
    assert!(matches!(
        b.save(Some(&z), &typed_in_b),
        Err(LocalError::Changed { .. })
    ));
    assert!(item(&b, &z).unwrap().favorite);
    b.save(Some(&z), &with_password(&b, &z, "pw-b")).unwrap();
    // Then A's archive of it is refused, and A shows B's edit.
    assert_eq!(
        a.set_archived(&z, true),
        Err(LocalError::Changed {
            id: z.clone(),
            folder: false
        })
    );
    assert_eq!(
        item(&a, &z).unwrap().password.as_deref().unwrap().as_str(),
        "pw-b"
    );
    assert!(!item(&a, &z).unwrap().archived);
    // Trashed in one, edited in the other: refused, and the trash is kept.
    b.trash(&y).unwrap();
    assert!(matches!(
        a.save(Some(&y), &with_password(&a, &y, "pw-a")),
        Err(LocalError::Changed { .. })
    ));
    assert!(item(&a, &y).unwrap().deleted);
    // Deleted for good in one: restoring it in the other leaves it, and
    // it's gone.
    b.bulk(&ids(&[&y]), &Bulk::DeleteForever, None).unwrap();
    let outcome = a.bulk(&ids(&[&y]), &Bulk::Restore, None).unwrap();
    assert!(outcome.done.is_empty());
    assert_eq!(skipped(&outcome.skipped), [(y.as_str(), Skip::Changed)]);
    assert!(item(&a, &y).is_none());
    let disk = on_disk(&local, &a);
    assert!(item(&disk, &y).is_none());
    assert_eq!(
        item(&disk, &z)
            .unwrap()
            .password
            .as_deref()
            .unwrap()
            .as_str(),
        "pw-b"
    );
    // Deleting for good in one what the other just restored: left, and not
    // in `removed`. (A handle that's seen both trashes.)
    b.trash(&z).unwrap();
    let mut a = on_disk(&local, &a);
    assert!(item(&a, &x).unwrap().deleted && item(&a, &z).unwrap().deleted);
    let restored = b.bulk(&ids(&[&x]), &Bulk::Restore, None).unwrap();
    assert_eq!(restored.done, ids(&[&x]));
    let outcome = a.bulk(&ids(&[&x, &z]), &Bulk::DeleteForever, None).unwrap();
    assert_eq!(outcome.done, ids(&[&z]));
    assert_eq!(skipped(&outcome.skipped), [(x.as_str(), Skip::Changed)]);
    let body: Value = serde_json::from_str(a.body_text().unwrap()).unwrap();
    let removed: Vec<&str> = body["removed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    assert!(removed.contains(&z.as_str()) && !removed.contains(&x.as_str()));
    assert!(!item(&a, &x).unwrap().deleted && item(&a, &z).is_none());
}

#[test]
fn a_bulk_action_made_again_on_another_handles_save_leaves_the_item_it_changed_with_why_and_saves_the_rest(
) {
    let (sandbox, local, mut a, mut b, [x, y, z]) = two_handles();
    let all = ids(&[&x, &y, &z]);
    // B edits Y; A, which hasn't seen it, archives all three.
    b.save(Some(&y), &with_password(&b, &y, "pw-y2")).unwrap();
    let outcome = a.bulk(&all, &Bulk::Archive(true), None).unwrap();
    assert_eq!(outcome.done, [x.clone(), z.clone()]);
    assert_eq!(skipped(&outcome.skipped), [(y.as_str(), Skip::Changed)]);
    let disk = on_disk(&local, &a);
    assert!(item(&disk, &x).unwrap().archived && item(&disk, &z).unwrap().archived);
    // Y has B's edit, and isn't archived: nothing of either is lost.
    assert!(!item(&disk, &y).unwrap().archived);
    assert_eq!(
        item(&disk, &y)
            .unwrap()
            .password
            .as_deref()
            .unwrap()
            .as_str(),
        "pw-y2"
    );

    // Each one changed meanwhile: nothing to save. (B takes A's save first,
    // so its own is made on all three as they are.)
    b.save(None, &login("Seen", "pw")).unwrap();
    let outcome = b.bulk(&all, &Bulk::Favorite(true), None).unwrap();
    assert_eq!(outcome.done.len(), 3);
    let count = saves(&sandbox, &b);
    let outcome = a.bulk(&all, &Bulk::Trash, None).unwrap();
    assert_eq!(saves(&sandbox, &a), count, "nothing saved");
    assert!(outcome.done.is_empty());
    assert_eq!(outcome.skipped.len(), 3);
    assert!(outcome.skipped.iter().all(|(_, why)| *why == Skip::Changed));
    for id in &all {
        let item = item(&a, id).unwrap();
        assert!(!item.deleted && item.favorite);
    }

    // A folder the other deleted isn't one to move items to.
    let folder = a.create_folder("Work").unwrap();
    b.save(None, &login("Seen 2", "pw")).unwrap();
    b.delete_folder(&folder).unwrap();
    assert_eq!(
        a.bulk(&all, &Bulk::Folder(Some(folder.clone())), None),
        Err(LocalError::Changed {
            id: folder.clone(),
            folder: true
        })
    );
    // And neither is it for an item saved into it.
    let folder = b.create_folder("Home").unwrap();
    a.save(None, &login("Sync", "pw")).unwrap();
    let mut into = with_password(&a, &x, "pw-x");
    into.folder_id = Some(folder.clone());
    b.delete_folder(&folder).unwrap();
    assert_eq!(
        a.save(Some(&x), &into),
        Err(LocalError::Changed {
            id: folder,
            folder: true
        })
    );
    let disk = on_disk(&local, &a);
    assert!(disk
        .vault()
        .unwrap()
        .items
        .iter()
        .all(|i| i.folder_id.is_none()));
}

#[test]
fn the_trash_archive_and_bulk_actions_made_again_on_another_processs_save_keep_both_and_refuse_the_same_item(
) {
    let (sandbox, local, mut here) = made();
    let x = here.save(None, &login("X", "pw-x")).unwrap();
    let y = here.save(None, &login("Y", "pw-y")).unwrap();
    let z = here.save(None, &login("Z", "pw-z")).unwrap();
    let mut other = Other::start(&sandbox.app(), here.id(), here.user_key().unwrap());
    assert_eq!(other.ask("open"), "Ok(())");

    // Different items: both kept.
    assert_eq!(other.ask(&format!("trash {x}")), "saved");
    here.set_archived(&y, true).unwrap();
    assert!(item(&here, &x).unwrap().deleted, "taken in from the other");
    // The same item: the other archives Z, then this one's trash of it is
    // refused, and shows the archive.
    assert_eq!(other.ask(&format!("archive {z}")), "saved");
    assert_eq!(
        here.trash(&z),
        Err(LocalError::Changed {
            id: z.clone(),
            folder: false
        })
    );
    assert!(item(&here, &z).unwrap().archived && !item(&here, &z).unwrap().deleted);
    // A bulk action there, on what it hasn't seen of this one's: Y, which
    // this one archived and edited, is left with why, X is in the trash
    // already, and Z goes.
    here.save(Some(&y), &with_password(&here, &y, "pw-y2"))
        .unwrap();
    assert_eq!(
        other.ask(&format!("bulk-trash {x},{y},{z}")),
        format!("done {z} skipped {x}:gone,{y}:changed")
    );
    let disk = on_disk(&local, &here);
    let y_now = item(&disk, &y).unwrap();
    assert!(y_now.archived && !y_now.deleted);
    assert_eq!(y_now.password.as_deref().unwrap().as_str(), "pw-y2");
    assert!(item(&disk, &z).unwrap().deleted && item(&disk, &z).unwrap().archived);
    drop(other);
}
