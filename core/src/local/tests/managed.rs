//! Local vaults while this device doesn't allow them (DESIGN.md in the meta
//! repo, "The managed setting (piece 6)"), with the setting given to each
//! test's own thread (`managed::test_hooks::given_here`), never this
//! computer's: making one, and restoring one as its own and in place of the
//! vault here, refused with nothing written; every change to a vault here
//! refused, each saying so before anything else it would say, with its
//! folder as it was; what still works; and a vault turned off and on again,
//! as it was and writable.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::super::edit::{Change, List, Step};
use super::super::*;
use super::saving::{copy_tree, snapshot, Sandbox};
use super::vault::{login, typed, NEW_COMPOSED};
use crate::accounts::Accounts;
use crate::app::Bulk;
use crate::autolock::Preferences;
use crate::export::Format;
use crate::managed::{test_hooks, LocalVaults, Policy};
use crate::secrets::MemorySecretStore;
use crate::vault::ItemDraft;

const SERVER: &str = "https://vault.example.test";
const FINGERPRINT: &str = "gpfywOP9ms6QtlYF65DLr2GSIBBe-lYsna8wlVbDQYE";

fn policy(server: Option<&str>, fingerprint: Option<&str>, local: Option<&str>) -> Policy {
    Policy {
        server_url: server.map(str::to_owned),
        org_key_fingerprint: fingerprint.map(str::to_owned),
        local_vaults: local.map(str::to_owned),
    }
}

/// Each way local vaults aren't allowed, and what it is: managed by the
/// server, by the fingerprint, or by both, with nothing set, with `off`, and
/// with another word; and turned off where nothing manages the device.
fn not_allowed() -> Vec<(Policy, LocalVaults)> {
    vec![
        (policy(Some(SERVER), None, None), LocalVaults::NotAllowed),
        (
            policy(None, Some(FINGERPRINT), None),
            LocalVaults::NotAllowed,
        ),
        (
            policy(Some(SERVER), Some(FINGERPRINT), Some("off")),
            LocalVaults::NotAllowed,
        ),
        (
            policy(Some(SERVER), None, Some("yes")),
            LocalVaults::NotAllowed,
        ),
        (policy(None, None, Some("off")), LocalVaults::TurnedOff),
    ]
}

/// The setting on this test's thread from now.
fn set(policy: Policy) {
    test_hooks::given_here(policy);
}

fn off(why: LocalVaults, existing: bool) -> LocalError {
    LocalError::Off { why, existing }
}

/// The app on a device whose folder is the sandbox's.
fn device(sandbox: &Sandbox) -> Accounts {
    Accounts::open(&sandbox.app(), Arc::new(MemorySecretStore::default()))
}

/// A vault made while allowed, with a login, a login that asks for the
/// master password, a favorite in a folder, an archived item, and one in
/// the trash; and its backup, beside the app's folder.
struct Here {
    sandbox: Sandbox,
    accounts: Accounts,
    id: String,
    item: String,
    asks: String,
    favorite: String,
    archived: String,
    trashed: String,
    folder: String,
    backup: std::path::PathBuf,
}

fn here() -> Here {
    set(Policy::default());
    let sandbox = Sandbox::new();
    let mut accounts = device(&sandbox);
    let id = accounts.make_local(&typed("composed"), "Mine").unwrap();
    let vault = accounts.local(&id).unwrap();
    let item = vault.save(None, &login("Mail", "pw-mail")).unwrap();
    let asks = vault
        .save(
            None,
            &ItemDraft {
                reprompt: Some(true),
                ..login("Bank", "pw-bank")
            },
        )
        .unwrap();
    let folder = vault.create_folder("Work").unwrap();
    let favorite = vault
        .save(
            None,
            &ItemDraft {
                folder_id: Some(folder.clone()),
                favorite: true,
                ..login("Work mail", "pw-work")
            },
        )
        .unwrap();
    let archived = vault.save(None, &login("Old", "pw-old")).unwrap();
    vault.set_archived(&archived, true).unwrap();
    let trashed = vault.save(None, &login("Gone", "pw-gone")).unwrap();
    vault.trash(&trashed).unwrap();
    let backup = sandbox.outside().join("Mine.pbvault");
    vault.back_up(&backup, false).unwrap();
    Here {
        sandbox,
        accounts,
        id,
        item,
        asks,
        favorite,
        archived,
        trashed,
        folder,
        backup,
    }
}

impl Here {
    fn vault(&mut self) -> &mut LocalVault {
        self.accounts.local(&self.id).unwrap()
    }

    fn dir(&self) -> std::path::PathBuf {
        self.sandbox.vault_dir(&FolderId::parse(&self.id).unwrap())
    }

    /// Its items' names, in order, as they're open here.
    fn names(&mut self) -> Vec<String> {
        let mut names: Vec<String> = self
            .vault()
            .vault()
            .unwrap()
            .items
            .iter()
            .map(|item| item.name.clone())
            .collect();
        names.sort();
        names
    }
}

/// The vault's file and its previous copies, by name: what a change writes.
fn saves(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut saves: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            let name = path.file_name().unwrap().to_string_lossy();
            name == "vault" || name.starts_with("previous") || name.ends_with(".partial")
        })
        .map(|path| {
            (
                path.file_name().unwrap().to_string_lossy().into_owned(),
                fs::read(&path).unwrap(),
            )
        })
        .collect();
    saves.sort();
    saves
}

#[test]
fn making_a_vault_is_refused_with_nothing_written() {
    for (policy, why) in not_allowed() {
        let sandbox = Sandbox::new();
        let local = Local::in_app_folder(&sandbox.app());
        let mut accounts = device(&sandbox);
        set(policy.clone());
        let before = snapshot(sandbox.root());
        assert_eq!(
            LocalVault::make(&local, &typed("composed"), "Mine").err(),
            Some(off(why, false)),
            "{policy:?}"
        );
        assert_eq!(
            accounts.make_local(&typed("composed"), "Mine"),
            Err(off(why, false)),
            "{policy:?}"
        );
        assert_eq!(snapshot(sandbox.root()), before, "{policy:?}");
        assert!(accounts.locals().is_empty());
        // Allowed again, it's made.
        set(Policy::default());
        accounts.make_local(&typed("composed"), "Mine").unwrap();
    }
}

#[test]
fn restoring_a_backup_is_refused_as_a_vault_of_its_own_and_in_place_with_nothing_changed() {
    let mut here = here();
    for (policy, why) in not_allowed() {
        // On another device: opening the backup changes nothing and still
        // works; restoring it is refused.
        set(Policy::default());
        let other = Sandbox::new();
        let mut device = device(&other);
        set(policy.clone());
        device.restore_check(&here.backup).unwrap();
        device
            .restore_open(&here.backup, &typed("composed"))
            .unwrap();
        let before = snapshot(other.root());
        assert_eq!(device.restore(""), Err(off(why, false)), "{policy:?}");
        assert_eq!(snapshot(other.root()), before, "{policy:?}");
        assert!(device.locals().is_empty());
        // The core's own, without the device's counts.
        let local = Local::in_app_folder(&other.app());
        let mut backup = Backup::open(&here.backup, &typed("composed")).unwrap();
        assert_eq!(
            LocalVault::restore(&local, &mut backup).err(),
            Some(off(why, false))
        );
        assert_eq!(snapshot(other.root()), before, "{policy:?}");
        device.restore_cancel();

        // In place of the vault here, which is a copy of it.
        let id = here.id.clone();
        let shown = here
            .accounts
            .restore_open(&here.backup, &typed("decomposed"))
            .unwrap();
        assert_eq!(
            shown.here.as_ref().map(|(at, _)| at.as_str()),
            Some(id.as_str())
        );
        let before = snapshot(here.sandbox.root());
        assert_eq!(
            here.accounts.restore(&id),
            Err(off(why, true)),
            "{policy:?}"
        );
        assert_eq!(
            here.vault().replace_with(&backup),
            Err(off(why, true)),
            "{policy:?}"
        );
        assert_eq!(snapshot(here.sandbox.root()), before, "{policy:?}");
        here.accounts.restore_cancel();
    }
    // Allowed again, "Replace" works.
    set(Policy::default());
    here.accounts
        .restore_open(&here.backup, &typed("composed"))
        .unwrap();
    let id = here.id.clone();
    assert_eq!(here.accounts.restore(&id), Ok(id));
}

#[test]
fn every_change_to_a_vault_here_is_refused_and_its_file_stays_as_it_was() {
    let mut here = here();
    let (item, asks, favorite, archived, trashed, folder) = (
        here.item.clone(),
        here.asks.clone(),
        here.favorite.clone(),
        here.archived.clone(),
        here.trashed.clone(),
        here.folder.clone(),
    );
    let names = here.names();
    let dir = here.dir();
    let before = saves(&dir);
    let all = vec![item.clone(), favorite.clone(), archived.clone()];
    for (policy, why) in not_allowed() {
        set(policy.clone());
        let refused = Err::<(), _>(off(why, true));
        let vault = here.vault();
        let mut tried: Vec<(&str, std::result::Result<(), LocalError>)> = vec![
            (
                "a new item",
                vault.save(None, &login("New", "pw")).map(drop),
            ),
            (
                "an edit",
                vault.save(Some(&item), &login("Mail", "changed")).map(drop),
            ),
            ("a new folder", vault.create_folder("Home").map(drop)),
            ("renaming a folder", vault.rename_folder(&folder, "Play")),
            ("deleting a folder", vault.delete_folder(&folder)),
            ("the trash", vault.trash(&item)),
            ("archiving", vault.set_archived(&item, true)),
            (
                "taking out of Archive",
                vault.set_archived(&archived, false),
            ),
            ("a favorite", vault.set_favorite(&item, true)),
            ("not a favorite", vault.set_favorite(&favorite, false)),
            (
                "a new master password",
                vault
                    .change_password(&typed("composed"), NEW_COMPOSED.as_bytes())
                    .map(drop),
            ),
        ];
        for action in [
            Bulk::Favorite(true),
            Bulk::Archive(true),
            Bulk::Trash,
            Bulk::Folder(Some(folder.clone())),
            Bulk::Folder(None),
        ] {
            tried.push(("a bulk plan", vault.bulk_plan(&all, &action).map(drop)));
            tried.push(("a bulk action", vault.bulk(&all, &action, None).map(drop)));
            tried.push((
                "a bulk action with the master password",
                vault
                    .bulk(
                        std::slice::from_ref(&asks),
                        &action,
                        Some(&typed("composed")),
                    )
                    .map(drop),
            ));
        }
        for action in [Bulk::Restore, Bulk::DeleteForever] {
            tried.push((
                "a bulk plan from the trash",
                vault
                    .bulk_plan(std::slice::from_ref(&trashed), &action)
                    .map(drop),
            ));
            tried.push((
                "a bulk action from the trash",
                vault
                    .bulk(std::slice::from_ref(&trashed), &action, None)
                    .map(drop),
            ));
        }
        for (what, result) in tried {
            assert_eq!(result, refused, "{what}, {policy:?}");
        }
        assert_eq!(saves(&dir), before, "{policy:?}");
        assert_eq!(here.names(), names);
        assert!(here.vault().is_unlocked(), "still open");
    }
}

/// Choosing the earlier copy of a vault that doesn't open puts back an
/// earlier save of the same vault so that it opens, as opening does, so it
/// works while local vaults aren't allowed too (piece 6): a damaged vault
/// here is never left with only deleting it. The damaged file is kept each
/// time, and the vault then opens, read-only.
#[test]
fn choosing_an_earlier_copy_still_works_while_local_vaults_arent_allowed() {
    let mut here = here();
    let dir = here.dir();
    here.vault().lock();
    for (at, (policy, why)) in not_allowed().into_iter().enumerate() {
        set(policy.clone());
        let mut damaged = fs::read(dir.join("vault")).unwrap();
        let last = damaged.len() - 1;
        damaged[last] ^= 1;
        // A new file in its place, the damage this save's alone: once a
        // copy is put back, `vault` can be a second name for `previous-1`
        // (a hard link), which writing over it in place would damage too.
        fs::remove_file(dir.join("vault")).unwrap();
        fs::write(dir.join("vault"), &damaged).unwrap();
        assert!(
            matches!(
                here.vault().unlock(&typed("composed")),
                Err(LocalError::NotWhole {
                    previous: Some(_),
                    ..
                })
            ),
            "{policy:?}"
        );
        let (_, kept_as) = here.vault().use_previous().unwrap();
        let kept_as = kept_as.unwrap();
        assert_eq!(kept_as, format!("damaged-{}", at + 1), "{policy:?}");
        assert_eq!(fs::read(dir.join(&kept_as)).unwrap(), damaged);
        here.vault().unlock(&typed("composed")).unwrap();
        // Read-only, as a vault here is while they aren't allowed.
        assert_eq!(
            here.vault().save(None, &login("New", "pw")).map(drop),
            Err(off(why, true)),
            "{policy:?}"
        );
        here.vault().lock();
    }
}

#[test]
fn each_says_so_before_anything_else_it_would_say() {
    let mut here = here();
    let (item, asks, favorite, trashed) = (
        here.item.clone(),
        here.asks.clone(),
        here.favorite.clone(),
        here.trashed.clone(),
    );
    let sandbox = Sandbox::new();
    let local = Local::in_app_folder(&sandbox.app());
    set(policy(Some(SERVER), None, None));
    let why = LocalVaults::NotAllowed;
    let refused = Err::<(), _>(off(why, true));
    // A password too weak to set.
    assert_eq!(
        LocalVault::make(&local, b"short", "Mine").err(),
        Some(off(why, false))
    );
    // Nothing held to restore.
    assert_eq!(here.accounts.restore(""), Err(off(why, false)));
    let vault = here.vault();
    for (what, result) in [
        // An item and a folder that aren't there, and a name that isn't one.
        (
            "an edit of an item that isn't there",
            vault
                .save(Some("no-such-item"), &login("X", "pw"))
                .map(drop),
        ),
        (
            "an item that asks for the master password, not given",
            vault.save(Some(&asks), &login("Bank", "pw")).map(drop),
        ),
        ("a folder with no name", vault.create_folder("  ").map(drop)),
        (
            "renaming a folder that isn't there to nothing",
            vault.rename_folder("no-such-folder", ""),
        ),
        (
            "deleting a folder that isn't there",
            vault.delete_folder("no-such-folder"),
        ),
        (
            "the trash, for an item that isn't there",
            vault.trash("no-such-item"),
        ),
        // What's done already.
        ("the trash, for an item in it", vault.trash(&trashed)),
        (
            "a favorite that is one",
            vault.set_favorite(&favorite, true),
        ),
        (
            "archiving an item in the trash",
            vault.set_archived(&trashed, true),
        ),
        // A plan, of an item that isn't there.
        (
            "a bulk plan",
            vault
                .bulk_plan(&["no-such-item".to_owned()], &Bulk::Trash)
                .map(drop),
        ),
        // A wrong master password.
        (
            "a bulk action with a wrong master password",
            vault
                .bulk(
                    std::slice::from_ref(&item),
                    &Bulk::Trash,
                    Some(b"not it at all"),
                )
                .map(drop),
        ),
        (
            "a new master password, with a wrong one now",
            vault
                .change_password(b"not it at all", NEW_COMPOSED.as_bytes())
                .map(drop),
        ),
    ] {
        assert_eq!(result, refused, "{what}");
    }
}

#[test]
fn every_change_is_checked_again_where_its_saved() {
    let mut here = here();
    let dir = here.dir();
    let before = saves(&dir);
    set(policy(None, None, Some("off")));
    // A change no call above makes, as a later piece's would be: an item
    // put in the body.
    let vault = here.vault();
    let change = Change::of(Step {
        list: List::Items,
        id: "later".to_owned(),
        was: None,
        now: Some(r#"{"id":"later","type":1,"name":"from a later piece"}"#.to_owned()),
    });
    assert_eq!(
        vault.commit_for_tests(&change),
        Err(off(LocalVaults::TurnedOff, true))
    );
    assert_eq!(saves(&dir), before);
    set(Policy::default());
    here.vault().commit_for_tests(&change).unwrap();
    assert_ne!(saves(&dir), before, "allowed, it's saved");
}

#[test]
fn a_vault_here_still_opens_reads_backs_up_exports_and_deletes() {
    let mut here = here();
    let (item, asks) = (here.item.clone(), here.asks.clone());
    let dir = here.dir();
    let outside = here.sandbox.outside();
    let before = saves(&dir);
    set(policy(Some(SERVER), Some(FINGERPRINT), None));
    let vault = here.vault();
    // Locked and opened again, with what's in it.
    vault.lock();
    assert!(!vault.is_unlocked());
    vault.unlock(&typed("decomposed")).unwrap();
    assert_eq!(vault.value(&item, "password").unwrap().as_str(), "pw-mail");
    // An item that asks for the master password, once it's given.
    assert!(vault.value(&asks, "password").is_err());
    vault
        .confirm_master_password(&asks, &typed("composed"))
        .unwrap();
    assert_eq!(vault.value(&asks, "password").unwrap().as_str(), "pw-bank");
    // Its choices in its folder, which aren't in its file.
    vault
        .set_preferences(Preferences {
            lock_after_minutes: Some(1),
            lock_on_sleep: true,
        })
        .unwrap();
    assert_eq!(vault.preferences().lock_after_minutes, Some(1));
    vault
        .generate(&crate::generator::Options::default())
        .unwrap();
    vault.reminders(&[]).unwrap();
    // Backups.
    let backed = vault
        .back_up(&outside.join("Again.pbvault"), false)
        .unwrap();
    assert!(backed.recorded);
    vault
        .back_up(&outside.join("Handed.pbvault"), true)
        .unwrap();
    assert!(vault.handed_on().unwrap());
    assert!(vault.last_backup().is_some());
    let _ = vault.backup_reminder();
    vault.backup_not_now().unwrap();
    // Export, after the master password.
    vault.confirm_export(&typed("composed")).unwrap();
    let exported = outside.join("export.json");
    vault.export_to(Format::Json, &exported, None).unwrap();
    assert!(exported.is_file());
    // Its file is as it was.
    assert_eq!(saves(&dir), before);
    // Checking and opening a backup to restore, and letting it go.
    here.accounts.restore_check(&here.backup).unwrap();
    here.accounts
        .restore_open(&here.backup, &typed("composed"))
        .unwrap();
    here.accounts.restore_cancel();
    // And deleting it.
    let id = here.id.clone();
    here.accounts.delete_local(&id, &typed("composed")).unwrap();
    assert!(!dir.exists());
    assert!(here.accounts.local(&id).is_none());
}

#[test]
fn turned_off_then_on_again_it_is_as_it_was_and_writable() {
    let mut here = here();
    let item = here.item.clone();
    let names = here.names();
    let dir = here.dir();
    let before = saves(&dir);
    set(policy(Some(SERVER), None, None));
    assert!(here.vault().set_favorite(&item, true).is_err());
    // Locked, the app opened again, and the vault opened, while off: found,
    // and as it was.
    here.vault().lock();
    let mut again = device(&here.sandbox);
    let vault = again.local(&here.id).expect("still here");
    vault.unlock(&typed("composed")).unwrap();
    assert!(vault.save(None, &login("New", "pw")).is_err());
    assert_eq!(saves(&dir), before);
    here.accounts = again;
    assert_eq!(here.names(), names);
    // Allowed on this managed device.
    set(policy(Some(SERVER), None, Some("on")));
    here.vault().set_favorite(&item, true).unwrap();
    // And with nothing managing it.
    set(Policy::default());
    here.vault().save(None, &login("New", "pw")).unwrap();
    let mut wanted = names.clone();
    wanted.push("New".to_owned());
    wanted.sort();
    assert_eq!(here.names(), wanted);
}

#[test]
fn at_five_vaults_making_one_says_its_not_allowed_first() {
    let mut here = here();
    // Four more vaults, copies of the one here under ids of their own.
    let from = here.dir();
    for n in 1..=4u8 {
        let id = format!("{:032x}", 0xf00d_0000_u128 + u128::from(n));
        copy_tree(&from, &here.sandbox.app().join("local").join(&id));
    }
    set(Policy::default());
    let mut accounts = device(&here.sandbox);
    assert_eq!(accounts.locals().len(), 5);
    assert_eq!(
        accounts.make_local(&typed("composed"), "Sixth"),
        Err(LocalError::TooMany)
    );
    set(policy(None, None, Some(" OFF ")));
    assert_eq!(
        accounts.make_local(&typed("composed"), "Sixth"),
        Err(off(LocalVaults::TurnedOff, false))
    );
    here.accounts = accounts;
}

#[test]
fn the_words() {
    let new = "Your organization manages PassBundle on this device and doesn't allow vaults that are only on this device.";
    let existing = "Your organization manages PassBundle on this device and doesn't allow vaults that are only on this device, so this one can't be changed. You can still open it, back it up, export it, or delete it.";
    assert_eq!(off(LocalVaults::NotAllowed, false).to_string(), new);
    assert_eq!(off(LocalVaults::NotAllowed, true).to_string(), existing);
    assert_eq!(
        off(LocalVaults::TurnedOff, false).to_string(),
        "Vaults that are only on this device are turned off here by an administrator."
    );
    assert_eq!(
        off(LocalVaults::TurnedOff, true).to_string(),
        "Vaults that are only on this device are turned off here by an administrator, so this one can't be changed. You can still open it, back it up, export it, or delete it."
    );
    let not_read = "PassBundle hasn't read this device's settings yet, so it can't make or change a vault that's only on this device. Close PassBundle and open it again.";
    assert_eq!(off(LocalVaults::NotRead, false).to_string(), not_read);
    assert_eq!(off(LocalVaults::NotRead, true).to_string(), not_read);
}
