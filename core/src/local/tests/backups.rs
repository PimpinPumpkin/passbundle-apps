//! Saving a backup (backups.rs, vault/backups.rs; piece 5), on real files in
//! folders of the tests' own: the vault's own file, byte for byte, opened
//! with its master password; never over a file, a link, or a folder, and
//! never into a folder that isn't there; each step failing in turn, leaving
//! no file and the vault as it was; a read-back that isn't the vault's; a
//! newer save from another window taken in first, and none under another
//! master password; a backup for a phone's picker; `local.json`, keeping
//! what it doesn't know; and the reminders' rules at each edge.

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::super::backups::{reminder_due, FIRST_ITEMS, NOT_NOW_WAITS, OLD_AFTER};
use super::super::disk::layer::{self, Fault, Op, Plan};
use super::super::*;
use super::saving::{snapshot, Sandbox};
use super::vault::{login, made, typed, NEW_COMPOSED};

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const SECOND: Duration = Duration::from_secs(1);

/// A fixed time, for what's kept of a backup.
fn when() -> SystemTime {
    UNIX_EPOCH + Duration::from_secs(1_800_000_000)
}

fn millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).unwrap().as_millis() as u64
}

/// A backup's file, opened with the vault's master password, typed as
/// given: its body.
fn opened_body(path: &Path, form: &str) -> String {
    let mut checked = Checked::read(fs::File::open(path).unwrap()).unwrap();
    let password = MasterPassword::for_opening(&typed(form)).unwrap();
    checked.open(&password).unwrap().body.text().to_owned()
}

fn vault_file(sandbox: &Sandbox, vault: &LocalVault) -> PathBuf {
    sandbox.vault_dir(vault.id()).join("vault")
}

#[test]
fn a_backup_is_the_vaults_own_file_and_opens_with_its_master_password() {
    let (sandbox, _local, mut vault) = made();
    vault.save(None, &login("Mail", "pw-mail")).unwrap();
    let dir = sandbox.vault_dir(vault.id());
    let inside = snapshot(&dir);
    let to = sandbox.outside().join("On this device.pbvault");
    let done = vault.back_up_at(&to, false, when()).unwrap();
    assert_eq!(
        done,
        BackedUp {
            recorded: true,
            left_out: 0
        }
    );
    // The same bytes as the vault's own file.
    assert_eq!(
        fs::read(&to).unwrap(),
        fs::read(vault_file(&sandbox, &vault)).unwrap()
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&to).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // It opens with the master password, however it's typed, to the body
    // open here.
    for form in ["composed", "decomposed"] {
        assert_eq!(opened_body(&to, form), vault.body_text().unwrap());
    }
    // The vault's folder is as it was, and when is kept: made, then saved.
    assert_eq!(snapshot(&dir), inside);
    assert_eq!(
        vault.last_backup(),
        Some(LastBackup {
            at: when(),
            saved: 2
        })
    );
    // No master password is asked, so a locked vault isn't backed up.
    vault.lock();
    let locked = sandbox.outside().join("locked.pbvault");
    assert_eq!(vault.back_up(&locked, false), Err(LocalError::Locked));
    assert!(!locked.exists());
}

#[test]
fn a_backup_for_a_phones_picker_counts_once_the_app_says_the_picker_kept_it() {
    let (sandbox, _local, mut vault) = made();
    let none = Err(LocalError::Backup(BackupError::NoneToHandOn));
    assert_eq!(vault.handed_on_at(when()), none);
    let to = sandbox.outside().join("to-hand-on.pbvault");
    let done = vault.back_up_at(&to, true, when()).unwrap();
    assert!(!done.recorded && to.is_file());
    assert_eq!(vault.last_backup(), None);
    // Locking keeps it: the picker can take a while.
    vault.lock();
    let later = when() + 60 * SECOND;
    assert_eq!(vault.handed_on_at(later), Ok(true));
    assert_eq!(
        vault.last_backup(),
        Some(LastBackup {
            at: later,
            saved: 1
        })
    );
    assert_eq!(vault.handed_on_at(later), none);
}

#[test]
fn a_backup_is_never_written_over_a_file_a_link_or_a_folder_or_into_a_folder_that_isnt_there() {
    let (sandbox, _local, mut vault) = made();
    let out = sandbox.outside();
    let inside = snapshot(&sandbox.vault_dir(vault.id()));
    let there = out.join("there.pbvault");
    fs::write(&there, "someone's own file").unwrap();
    let folder = out.join("folder.pbvault");
    fs::create_dir(&folder).unwrap();
    // Links are added only on Apple systems and Linux.
    #[cfg_attr(not(unix), allow(unused_mut))]
    let mut names = vec![there, folder];
    #[cfg(unix)]
    {
        let target = out.join("target");
        fs::write(&target, "the link's target").unwrap();
        let link = out.join("link.pbvault");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let dangling = out.join("dangling.pbvault");
        std::os::unix::fs::symlink(out.join("nowhere"), &dangling).unwrap();
        names.extend([link, dangling]);
    }
    let before = snapshot(&out);
    for name in &names {
        assert_eq!(
            vault.back_up(name, false),
            Err(LocalError::Backup(BackupError::There)),
            "{}",
            name.display()
        );
    }
    assert_eq!(snapshot(&out), before);
    assert!(!out.join("nowhere").exists());
    let missing = out.join("not here").join("backup.pbvault");
    assert_eq!(
        vault.back_up(&missing, false),
        Err(LocalError::Backup(BackupError::NoFolder))
    );
    assert!(!out.join("not here").exists());
    assert_eq!(snapshot(&sandbox.vault_dir(vault.id())), inside);
    assert_eq!(vault.last_backup(), None);
    // The words say so.
    assert!(LocalError::Backup(BackupError::There)
        .to_string()
        .contains("Choose another name"));
}

#[test]
fn a_backup_that_fails_at_any_step_leaves_no_file_and_the_vault_as_it_was() {
    let (sandbox, _local, mut vault) = made();
    vault.save(None, &login("Mail", "pw-mail")).unwrap();
    let dir = sandbox.vault_dir(vault.id());
    let inside = snapshot(&dir);
    let to = sandbox.outside().join("backup.pbvault");
    let (done, run) = layer::run(Plan::default(), || vault.back_up(&to, false));
    done.unwrap();
    fs::remove_file(&to).unwrap();
    let ops: Vec<Op> = run.seen.iter().map(|(op, _)| *op).collect();
    // The vault's file read, then the backup made, written, flushed, and
    // read back.
    assert_eq!(ops, [Op::Read, Op::Create, Op::Copy, Op::Flush, Op::Read]);
    let recorded = vault.last_backup();
    let mut cases = 0;
    for (at, op) in ops.iter().enumerate() {
        for fault in [Fault::Full, Fault::ReadOnly, Fault::Broken] {
            // After it's done, too: a write or a flush that did and said it
            // didn't. Not for making the file, which leaves no handle to it.
            for after in [false, true] {
                if after && *op == Op::Create {
                    continue;
                }
                let mut plan = Plan::default();
                if after {
                    plan.fail_after = Some((at, fault));
                } else {
                    plan.fail = Some((at, fault));
                }
                let what = format!("{fault:?} {op:?} #{at}, after: {after}");
                let (done, run) = layer::run(plan, || vault.back_up(&to, false));
                let error = done.expect_err(&what);
                if at > 0 {
                    let full = fault == Fault::Full;
                    assert_eq!(
                        error,
                        LocalError::Backup(BackupError::Disk { full }),
                        "{what}"
                    );
                }
                assert!(!to.exists(), "{what}: a file left");
                if at > 1 || (at == 1 && after) {
                    let deleted = run.seen.iter().any(|(op, _)| *op == Op::Delete);
                    assert!(deleted, "{what}");
                }
                assert_eq!(snapshot(&dir), inside, "{what}");
                assert_eq!(vault.last_backup(), recorded, "{what}");
                cases += 1;
            }
        }
    }
    assert_eq!(cases, 27);
    // And it backs up after all that.
    vault.back_up(&to, false).unwrap();
    assert_eq!(opened_body(&to, "composed"), vault.body_text().unwrap());
}

/// Changes one byte of the file at `path`, where it is: the one `at` gives
/// for the file's length.
fn change_byte(path: &Path, at: fn(u64) -> u64) {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let at = at(file.metadata().unwrap().len());
    file.seek(SeekFrom::Start(at)).unwrap();
    let mut byte = [0u8];
    std::io::Read::read_exact(&mut file, &mut byte).unwrap();
    file.seek(SeekFrom::Start(at)).unwrap();
    file.write_all(&[byte[0] ^ 1]).unwrap();
}

/// A byte in a vault's header, and its last byte, in its body.
fn in_header(_: u64) -> u64 {
    40
}

fn last(length: u64) -> u64 {
    length - 1
}

#[test]
fn a_backup_that_doesnt_read_back_as_the_vault_is_deleted() {
    let (sandbox, _local, mut vault) = made();
    vault.save(None, &login("Mail", "pw-mail")).unwrap();
    let to = sandbox.outside().join("backup.pbvault");
    // A byte of the backup changed before it's read back: in its header,
    // then in its body.
    for at in [in_header, last] {
        let plan = Plan {
            tamper: Some((4, Box::new(move |path: &Path| change_byte(path, at)))),
            ..Plan::default()
        };
        let (done, _) = layer::run(plan, || vault.back_up(&to, false));
        assert_eq!(done, Err(LocalError::Backup(BackupError::ReadBack)));
        assert!(!to.exists());
    }
    // The vault's own file changed where it is, as the backup is made (a
    // failing disk): what's copied and compared with it is the same, and
    // opening it is what refuses it.
    let file = vault_file(&sandbox, &vault);
    let plan = Plan {
        tamper: Some((1, Box::new(move |_: &Path| change_byte(&file, last)))),
        ..Plan::default()
    };
    let (done, _) = layer::run(plan, || vault.back_up(&to, false));
    assert_eq!(done, Err(LocalError::Backup(BackupError::ReadBack)));
    assert!(!to.exists());
    assert_eq!(vault.last_backup(), None);
}

#[cfg(unix)]
#[test]
fn a_failed_backup_never_deletes_a_file_put_at_its_name_meanwhile() {
    let (sandbox, _local, mut vault) = made();
    let to = sandbox.outside().join("backup.pbvault");
    let aside = sandbox.outside().join("moved aside");
    let (moved, put) = (aside.clone(), to.clone());
    // Just before the flush, which fails, the backup is moved aside and
    // another file is put at its name: it isn't the file this made.
    let plan = Plan {
        fail: Some((3, Fault::Broken)),
        tamper: Some((
            3,
            Box::new(move |_: &Path| {
                fs::rename(&put, &moved).unwrap();
                fs::write(&put, "put here meanwhile").unwrap();
            }),
        )),
        ..Plan::default()
    };
    let (done, run) = layer::run(plan, || vault.back_up(&to, false));
    assert!(done.is_err());
    assert!(!run.seen.iter().any(|(op, _)| *op == Op::Delete));
    assert_eq!(fs::read(&to).unwrap(), b"put here meanwhile");
    assert!(aside.is_file());
}

#[test]
fn a_backup_takes_in_another_windows_newer_save_and_none_is_made_under_another_password() {
    let (sandbox, local, mut vault) = made();
    let mut other = LocalVault::locked(&local, vault.id().clone());
    other.unlock(&typed("composed")).unwrap();
    other
        .save(None, &login("From the other window", "pw"))
        .unwrap();
    let to = sandbox.outside().join("newer.pbvault");
    vault.back_up(&to, false).unwrap();
    // It backed up the other window's save, and shows it here.
    assert_eq!(vault.vault().unwrap().items.len(), 1);
    assert_eq!(opened_body(&to, "composed"), other.body_text().unwrap());
    assert_eq!(vault.last_backup().unwrap().saved, 2);
    // An older save put back on the disk is refused, with nothing written.
    let dir = sandbox.vault_dir(vault.id());
    let now = fs::read(dir.join("vault")).unwrap();
    fs::copy(dir.join("previous-1"), dir.join("vault")).unwrap();
    let older = sandbox.outside().join("older.pbvault");
    assert_eq!(vault.back_up(&older, false), Err(LocalError::Older));
    assert!(!older.exists());
    fs::write(dir.join("vault"), now).unwrap();
    // A new master password in the other window: this one locks, as for a
    // save, and nothing is written.
    other
        .change_password(&typed("composed"), NEW_COMPOSED.as_bytes())
        .unwrap();
    let after = sandbox.outside().join("after.pbvault");
    assert_eq!(vault.back_up(&after, false), Err(LocalError::NewPassword));
    assert!(!vault.is_unlocked() && !after.exists());
}

#[test]
fn local_json_keeps_what_it_doesnt_know_and_isnt_written_over_when_it_cant_be_read() {
    let (sandbox, _local, mut vault) = made();
    let id = vault.id().as_str().to_owned();
    let path = sandbox.app().join("local.json");
    let before = json!({
        "order": [id, "another"],
        "shown": id,
        "vaults": [
            { "id": "another", "name": "Other", "tone": "ruby" },
            { "id": id, "name": "Mine", "lastBackup": { "at": 5, "saved": 1, "where": "USB" } },
        ],
        "later": { "anything": [1, 2] },
    });
    fs::write(&path, before.to_string()).unwrap();
    assert_eq!(
        vault.last_backup(),
        Some(LastBackup {
            at: UNIX_EPOCH + Duration::from_millis(5),
            saved: 1
        })
    );
    let to = sandbox.outside().join("backup.pbvault");
    vault.back_up_at(&to, false, when()).unwrap();
    let after: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let mut wanted = before.clone();
    wanted["vaults"][1]["lastBackup"]["at"] = json!(millis(when()));
    assert_eq!(after, wanted);
    // A form it doesn't read is never written over, and the backup is saved
    // all the same.
    for kept in ["[1, 2, 3]", r#"{"vaults": {"not": "a list"}}"#, "not JSON"] {
        fs::write(&path, kept).unwrap();
        let again = sandbox.outside().join(format!("{}.pbvault", kept.len()));
        let done = vault.back_up_at(&again, false, when()).unwrap();
        assert!(!done.recorded && again.is_file(), "{kept}");
        assert_eq!(fs::read_to_string(&path).unwrap(), kept);
    }
    // Nor is one that's there but can't be read as text: it isn't taken
    // for one that isn't there.
    let unreadable = b"{\"vaults\": [\"\xff\"]}";
    fs::write(&path, unreadable).unwrap();
    let again = sandbox.outside().join("unreadable.pbvault");
    let done = vault.back_up_at(&again, false, when()).unwrap();
    assert!(!done.recorded && again.is_file());
    assert_eq!(fs::read(&path).unwrap(), unreadable);
    // What isn't a time and a save count reads as none.
    for last in [
        json!({ "at": "noon", "saved": 1 }),
        json!({ "at": 5, "saved": 0 }),
    ] {
        let text = json!({ "vaults": [{ "id": id, "lastBackup": last }] });
        fs::write(&path, text.to_string()).unwrap();
        assert_eq!(vault.last_backup(), None, "{last}");
    }
    // Deleting the vault takes its entry out, and leaves the rest.
    fs::write(&path, before.to_string()).unwrap();
    vault.delete(&typed("composed")).unwrap();
    let after: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
    let mut wanted = before;
    wanted["vaults"] = json!([{ "id": "another", "name": "Other", "tone": "ruby" }]);
    assert_eq!(after, wanted);
}

#[test]
fn the_reminders_rules_at_each_edge() {
    assert_eq!(
        (FIRST_ITEMS, OLD_AFTER, NOT_NOW_WAITS),
        (5, 30 * DAY, 7 * DAY)
    );
    let now = when();
    let backed = |ago: Duration, saved| {
        Some(LastBackup {
            at: now - ago,
            saved,
        })
    };
    // Never backed up here: five items, not four.
    assert!(!reminder_due(4, 9, None, None, now));
    assert!(reminder_due(5, 9, None, None, now));
    // Backed up: something changed, and more than 30 days ago.
    assert!(!reminder_due(5, 9, backed(30 * DAY, 8), None, now));
    assert!(reminder_due(5, 9, backed(30 * DAY + SECOND, 8), None, now));
    assert!(!reminder_due(5, 9, backed(400 * DAY, 9), None, now));
    assert!(reminder_due(0, 9, backed(31 * DAY, 8), None, now));
    // "Not now" waits a week, then the rules apply again.
    let not_now = |ago: Duration| Some(now - ago);
    assert!(!reminder_due(5, 9, None, not_now(7 * DAY - SECOND), now));
    assert!(reminder_due(5, 9, None, not_now(7 * DAY), now));
    assert!(!reminder_due(4, 9, None, not_now(8 * DAY), now));
    assert!(!reminder_due(
        5,
        9,
        backed(60 * DAY, 8),
        not_now(6 * DAY),
        now
    ));
    // A clock set back silences nothing: a time later than now is no wait
    // and no backup's age.
    let later = Some(now + DAY);
    assert!(reminder_due(5, 9, None, later, now));
    let ahead = Some(LastBackup {
        at: now + DAY,
        saved: 8,
    });
    assert!(reminder_due(5, 9, ahead, None, now));
    // Unless nothing changed since.
    let ahead_same = Some(LastBackup {
        at: now + DAY,
        saved: 9,
    });
    assert!(!reminder_due(5, 9, ahead_same, None, now));
}

#[test]
fn a_vault_reminds_after_five_items_waits_a_week_after_not_now_and_counts_on_from_a_backup() {
    let (sandbox, _local, mut vault) = made();
    let now = when();
    for n in 0..4 {
        vault
            .save(None, &login(&format!("Item {n}"), "pw"))
            .unwrap();
    }
    assert!(!vault.backup_reminder_at(now));
    let fifth = vault.save(None, &login("Item 4", "pw")).unwrap();
    assert!(vault.backup_reminder_at(now));
    // The trash doesn't count; archived items do.
    vault.trash(&fifth).unwrap();
    assert!(!vault.backup_reminder_at(now));
    let sixth = vault.save(None, &login("Item 5", "pw")).unwrap();
    vault.set_archived(&sixth, true).unwrap();
    assert!(vault.backup_reminder_at(now));
    // "Not now": a week, kept in the vault's folder.
    vault.backup_not_now_at(now).unwrap();
    assert!(sandbox
        .vault_dir(vault.id())
        .join("backup-reminder.json")
        .is_file());
    assert!(!vault.backup_reminder_at(now + 7 * DAY - SECOND));
    assert!(vault.backup_reminder_at(now + 7 * DAY));
    // Locked, nothing's counted, so none.
    vault.lock();
    assert!(!vault.backup_reminder_at(now + 7 * DAY));
    vault.unlock(&typed("composed")).unwrap();
    // Backed up: none until something changes and that's over 30 days old.
    let at = now + 8 * DAY;
    let to = sandbox.outside().join("backup.pbvault");
    vault.back_up_at(&to, false, at).unwrap();
    assert!(!vault.backup_reminder_at(at));
    assert!(!vault.backup_reminder_at(at + 400 * DAY));
    vault.save(None, &login("Item 6", "pw")).unwrap();
    assert!(!vault.backup_reminder_at(at + 30 * DAY));
    assert!(vault.backup_reminder_at(at + 30 * DAY + SECOND));
}

/// A vault's file with its KDF's passes changed from 6 to 7 in its header
/// and its checksum put right, around the same MAC: whole, as far as that
/// can be said without a key, and no longer the file that MAC is of.
pub(super) fn changed_around_its_mac(file: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let length = u32::from_be_bytes(file[12..16].try_into().unwrap()) as usize;
    let header = std::str::from_utf8(&file[16..16 + length]).unwrap();
    assert_eq!(header.matches(r#""kdfIterations":6"#).count(), 1);
    let header = header.replace(r#""kdfIterations":6"#, r#""kdfIterations":7"#);
    let mut changed = file[..16].to_vec();
    changed.extend_from_slice(header.as_bytes());
    let checksum = Sha256::digest(&changed);
    changed.extend_from_slice(&checksum);
    changed.extend_from_slice(&file[16 + length + 32..]);
    assert_eq!(changed.len(), file.len());
    changed
}

/// The same vault's file saved once more with the same body, under its
/// user key: a header that's right, and another save's.
pub(super) fn saved_again(file: &[u8], key: &crate::crypto::SymmetricKey) -> Vec<u8> {
    let length = u32::from_be_bytes(file[12..16].try_into().unwrap()) as usize;
    let text = std::str::from_utf8(&file[16..16 + length]).unwrap();
    let mut header = Header::parse(text.as_bytes()).unwrap();
    assert!(header.saved < 9, "the same length");
    header.saved += 1;
    let again = super::file_of(header.text().as_bytes(), &file[16 + length + 64..], key);
    assert_eq!(again.len(), file.len());
    again
}

/// Writes `bytes` over the file at `path`, where it is: the same file, so a
/// handle open on it reads them.
pub(super) fn write_in_place(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new().write(true).open(path).unwrap();
    file.write_all(bytes).unwrap();
}

#[test]
fn a_vault_changed_around_its_mac_is_never_backed_up_before_or_while_its_copied() {
    let (sandbox, _local, mut vault) = made();
    vault.save(None, &login("Mail", "pw-mail")).unwrap();
    let file = vault_file(&sandbox, &vault);
    let saved = fs::read(&file).unwrap();
    let changed = changed_around_its_mac(&saved);
    let to = sandbox.outside().join("backup.pbvault");
    // Before: the vault's file isn't the one open here.
    fs::write(&file, &changed).unwrap();
    assert_eq!(
        vault.back_up(&to, false),
        Err(LocalError::OnDisk(FileError::Changed))
    );
    assert!(!to.exists());
    fs::write(&file, &saved).unwrap();
    // While it's copied, where it is: the copy is the same bytes and reads
    // as whole, and opening it with the key is what refuses it.
    let (path, bytes) = (file.clone(), changed.clone());
    let plan = Plan {
        tamper: Some((1, Box::new(move |_: &Path| write_in_place(&path, &bytes)))),
        ..Plan::default()
    };
    let (done, _) = layer::run(plan, || vault.back_up(&to, false));
    assert_eq!(done, Err(LocalError::Backup(BackupError::ReadBack)));
    assert!(!to.exists());
    // Or another save of it, right under its key, with the same body: it
    // isn't the save open here, and its MAC says so.
    fs::write(&file, &saved).unwrap();
    let again = saved_again(&saved, vault.user_key().unwrap());
    let (path, bytes) = (file.clone(), again);
    let plan = Plan {
        tamper: Some((1, Box::new(move |_: &Path| write_in_place(&path, &bytes)))),
        ..Plan::default()
    };
    let (done, _) = layer::run(plan, || vault.back_up(&to, false));
    assert_eq!(done, Err(LocalError::Backup(BackupError::ReadBack)));
    assert!(!to.exists());
    assert_eq!(vault.last_backup(), None);
}

/// The vectors' vault, with two attachments in its body, in a sandbox's
/// `local/`, open.
fn vectors_vault() -> (Sandbox, LocalVault) {
    let v = &super::vectors()["vault"];
    let sandbox = Sandbox::new();
    let id = FolderId::parse("0123456789abcdef0123456789abcdef").unwrap();
    let dir = sandbox.vault_dir(&id);
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("vault"), super::b64(&v["file"])).unwrap();
    let local = Local::in_app_folder(&sandbox.app());
    let mut vault = LocalVault::locked(&local, id);
    vault.unlock(&super::b64(&v["passwordBytes"])).unwrap();
    (sandbox, vault)
}

#[test]
fn a_backup_leaves_out_its_attachments_until_piece_12_and_reads_back_nothing_more() {
    let (sandbox, mut vault) = vectors_vault();
    let to = sandbox.outside().join("vectors.pbvault");
    let done = vault.back_up(&to, false).unwrap();
    assert_eq!(done.left_out, 2);
    assert_eq!(
        fs::read(&to).unwrap(),
        fs::read(vault_file(&sandbox, &vault)).unwrap()
    );
    // A byte after the vault's own part, which its attachments' length
    // would allow: only comparing every byte finds it.
    fs::remove_file(&to).unwrap();
    let plan = Plan {
        tamper: Some((
            4,
            Box::new(|path: &Path| {
                let mut file = OpenOptions::new().append(true).open(path).unwrap();
                file.write_all(b"x").unwrap();
            }),
        )),
        ..Plan::default()
    };
    let (done, _) = layer::run(plan, || vault.back_up(&to, false));
    assert_eq!(done, Err(LocalError::Backup(BackupError::ReadBack)));
    assert!(!to.exists());
}
