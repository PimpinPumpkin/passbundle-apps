//! Backups (the meta repo's DESIGN.md, "Backups" and "Backups in the core
//! (piece 5)"): writing one where the person chose and checking it, when
//! the last one was (`local.json`), and the reminders' rules. Restoring one
//! is restore.rs. Nothing here changes the file or its keys: a backup is the
//! vault's own file, the same bytes under the same master password.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};

use super::disk::{self, Folder, NewFile};
use super::{json, Body, Checked, FileError, FolderId, LocalError, MOST_NUMBER};
use crate::crypto::SymmetricKey;
use crate::store::Store;
use crate::vault::Vault;

/// Why a backup wasn't written. Whatever it is, no part of it is left where
/// it was to go, and the vault is as it was.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BackupError {
    /// Something has that name there already: a file, a link, or a folder.
    /// A backup is never written over anything, or through a link.
    There,
    /// The folder isn't there, or isn't a folder.
    NoFolder,
    /// It couldn't be written, flushed, or read back (`full`: there's no
    /// room).
    Disk { full: bool },
    /// What was read back isn't the vault's file.
    ReadBack,
    /// No backup was written to hand on (`LocalVault::handed_on`).
    NoneToHandOn,
}

/// How much of a file is compared at once.
const PIECE: usize = 64 * 1024;

/// Writes a backup of the vault's own file at `to` and checks it, as the
/// design says: `source` is the vault's `vault`, read up to its password
/// and the file this process has open (`Kept::current`), and `key` and
/// `body` are the vault's, open. Its own part (its signature to its body's
/// end) is copied in pieces into a file made new at `to`, never through a
/// link and never over anything there, flushed, read back through the same
/// handle, every byte compared with `vault`'s, then read and opened with
/// `key`, its header's MAC the vault's and its body `body`. If any of that
/// fails, the file is deleted while it's still the one made here.
pub(super) fn write(
    to: &Path,
    source: &mut Checked<File>,
    key: &SymmetricKey,
    body: &Body,
) -> Result<(), LocalError> {
    let backup = |why| LocalError::Backup(why);
    let name = to.file_name().ok_or(backup(BackupError::NoFolder))?;
    let parent = match to.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let folder = Folder::open_chosen(parent).map_err(|_| backup(BackupError::NoFolder))?;
    let mut file = folder.create_to_read_back(name).map_err(|error| {
        backup(match error.kind() {
            io::ErrorKind::AlreadyExists => BackupError::There,
            _ if disk::is_not_ours(&error) => BackupError::There,
            io::ErrorKind::NotFound => BackupError::NoFolder,
            kind => BackupError::Disk {
                full: kind == io::ErrorKind::StorageFull,
            },
        })
    })?;
    let written = write_and_check(&mut file, source, key, body);
    if written.is_err() {
        let _ = folder.remove_made(name, &file);
    }
    written
}

/// What `write` does once the file is made.
fn write_and_check(
    file: &mut NewFile,
    source: &mut Checked<File>,
    key: &SymmetricKey,
    body: &Body,
) -> Result<(), LocalError> {
    let disk = |error: io::Error| {
        LocalError::Backup(BackupError::Disk {
            full: error.kind() == io::ErrorKind::StorageFull,
        })
    };
    let mut own = source.vault()?;
    let length = own.limit();
    file.copy_from(&mut own, length).map_err(disk)?;
    file.flush().map_err(disk)?;
    let back = file.reread().map_err(disk)?;
    let mut own = source.vault()?;
    if !same_bytes(back, &mut own).map_err(disk)? {
        return Err(LocalError::Backup(BackupError::ReadBack));
    }
    back.seek(SeekFrom::Start(0)).map_err(disk)?;
    let not_back = |error| match error {
        FileError::Io(kind) => LocalError::Backup(BackupError::Disk {
            full: kind == io::ErrorKind::StorageFull,
        }),
        FileError::NoMemory => LocalError::File(FileError::NoMemory),
        _ => LocalError::Backup(BackupError::ReadBack),
    };
    let mut checked = Checked::read(back).map_err(not_back)?;
    if checked.mac() != source.mac() {
        return Err(LocalError::Backup(BackupError::ReadBack));
    }
    let opened = checked.open_with_key(key).map_err(not_back)?;
    if opened.body.text() != body.text() {
        return Err(LocalError::Backup(BackupError::ReadBack));
    }
    Ok(())
}

/// How many items a vault has, not counting the trash: what the reminders
/// count, and what a backup being restored says it has.
pub(super) fn item_count(vault: &Vault) -> usize {
    vault.items.iter().filter(|item| !item.deleted).count()
}

/// How many attachments a body lists, whatever the form of each: none
/// before piece 12 puts them in a backup.
pub(super) fn listed_files(body: &Body) -> usize {
    let mut listed = 0;
    json::each_field(body.text(), |name, value| {
        if name == "files" {
            json::each_element(value, |_| {
                listed += 1;
                true
            });
        }
        true
    });
    listed
}

/// Whether two readers give the same bytes to their ends. Read in pieces.
pub(super) fn same_bytes(a: &mut impl Read, b: &mut impl Read) -> io::Result<bool> {
    let (mut one, mut other) = (vec![0u8; PIECE], vec![0u8; PIECE]);
    loop {
        let read = fill(a, &mut one)?;
        if fill(b, &mut other)? != read || one[..read] != other[..read] {
            return Ok(false);
        }
        if read == 0 {
            return Ok(true);
        }
    }
}

/// Reads until `into` is full or the reader ends: how much it read.
fn fill(from: &mut impl Read, into: &mut [u8]) -> io::Result<usize> {
    let mut read = 0;
    while read < into.len() {
        match from.read(&mut into[read..]) {
            Ok(0) => break,
            Ok(more) => read += more,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(read)
}

/// The vaults' own file in the app's folder (DESIGN.md, "Where it lives"),
/// beside `accounts.json` and never in it. Piece 5 keeps when each was last
/// backed up there; piece 7 adds names, colors, order, and the vault shown
/// (listed.rs). Every part of it this version doesn't know is kept as it
/// is.
const LOCAL_JSON: &str = "local.json";

/// When a vault was last backed up on this device, and which of its saves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastBackup {
    pub at: SystemTime,
    /// The save count of what was backed up: a vault saved since has
    /// changed.
    pub saved: u64,
}

fn millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// `local.json`'s text: None if it isn't there. One that's there but can't
/// be read, or isn't UTF-8, is an error, never taken for one that isn't
/// there (and so written over).
fn local_text(app: &Path) -> io::Result<Option<String>> {
    match std::fs::read_to_string(app.join(LOCAL_JSON)) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// `local.json`, read: None if it isn't there, can't be read, or isn't a
/// JSON object.
pub(super) fn read_local(app: &Path) -> Option<Map<String, Value>> {
    match serde_json::from_str(&local_text(app).ok()??) {
        Ok(Value::Object(local)) => Some(local),
        _ => None,
    }
}

/// When a vault was last backed up, from `local.json`: None if it never
/// was here, or what's written isn't a time and a save count.
pub(super) fn last_backup(app: &Path, id: &FolderId) -> Option<LastBackup> {
    let local = read_local(app)?;
    let entry = local
        .get("vaults")?
        .as_array()?
        .iter()
        .find(|entry| entry["id"] == id.as_str())?;
    let last = entry.get("lastBackup")?;
    let at = last["at"].as_u64()?;
    let saved = last["saved"]
        .as_u64()
        .filter(|saved| (1..=MOST_NUMBER).contains(saved))?;
    Some(LastBackup {
        at: UNIX_EPOCH + Duration::from_millis(at),
        saved,
    })
}

/// Changes `local.json` as JSON values (made if it isn't there), keeping
/// everything `change` doesn't touch, at every level. Refused, with nothing
/// written, when what's there isn't a JSON object or can't be read, or
/// `change` refuses it (`refused`): it's never written over. `change` says
/// whether there's anything to write.
pub(super) fn change_local(
    app: &Path,
    change: impl FnOnce(&mut Map<String, Value>, LocalError) -> Result<bool, LocalError>,
) -> Result<(), LocalError> {
    let store = Store::new(app);
    let refused = LocalError::Disk { full: false };
    let mut local = match local_text(app) {
        Ok(None) => Map::new(),
        Ok(Some(text)) => match serde_json::from_str(&text) {
            Ok(Value::Object(local)) => local,
            _ => return Err(refused),
        },
        Err(_) => return Err(refused),
    };
    if !change(&mut local, refused)? {
        return Ok(());
    }
    let text = serde_json::to_string_pretty(&Value::Object(local)).expect("JSON always writes");
    store.write(LOCAL_JSON, &text).map_err(|error| match error {
        crate::Error::Disk { full } => LocalError::Disk { full },
        _ => LocalError::Disk { full: false },
    })
}

/// Changes one vault's entry in `local.json` (made if it isn't there, at
/// the end of the list), keeping everything it doesn't touch. `remove`
/// takes the entry out. Refused, with nothing written, when what's there
/// isn't the form this reads: it's never written over.
pub(super) fn change_entry(
    app: &Path,
    id: &FolderId,
    change: impl FnOnce(&mut Map<String, Value>),
    remove: bool,
) -> Result<(), LocalError> {
    change_local(app, |local, refused| {
        let vaults = local
            .entry("vaults")
            .or_insert_with(|| Value::Array(Vec::new()));
        let Value::Array(vaults) = vaults else {
            return Err(refused);
        };
        let at = vaults.iter().position(|entry| entry["id"] == id.as_str());
        if remove {
            let Some(at) = at else {
                return Ok(false);
            };
            vaults.remove(at);
            return Ok(true);
        }
        let at = at.unwrap_or_else(|| {
            vaults.push(json!({ "id": id.as_str() }));
            vaults.len() - 1
        });
        let Value::Object(entry) = &mut vaults[at] else {
            return Err(refused);
        };
        change(entry);
        Ok(true)
    })
}

/// Keeps a vault's last backup in `local.json`.
pub(super) fn record(app: &Path, id: &FolderId, last: LastBackup) -> Result<(), LocalError> {
    change_entry(
        app,
        id,
        |entry| {
            let kept = entry
                .entry("lastBackup")
                .or_insert_with(|| Value::Object(Map::new()));
            if !kept.is_object() {
                *kept = Value::Object(Map::new());
            }
            let kept = kept.as_object_mut().expect("an object");
            kept.insert("at".to_owned(), json!(millis(last.at)));
            kept.insert("saved".to_owned(), json!(last.saved));
        },
        false,
    )
}

/// Takes a deleted vault's entry out of `local.json`.
pub(super) fn forget(app: &Path, id: &FolderId) -> Result<(), LocalError> {
    change_entry(app, id, |_| {}, true)
}

/// The reminders' rules ("Backups"): never backed up here, once the vault
/// has this many items.
pub(super) const FIRST_ITEMS: usize = 5;
/// Backed up, once something changed and the last one is older than this.
pub(super) const OLD_AFTER: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// "Not now" waits this long.
pub(super) const NOT_NOW_WAITS: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Whether the backup reminder is due `now`, for a vault with `items` items
/// (not counting the trash) open at save `saved`, last backed up `last`,
/// and last told "Not now" at `not_now`.
///
/// Never backed up here: once it has `FIRST_ITEMS` items. Backed up: once
/// it was saved since (its count isn't the one backed up) and that backup
/// is more than `OLD_AFTER` old. Either way, not for `NOT_NOW_WAITS` after
/// "Not now". A time later than `now` (a clock set back) silences nothing:
/// the reminder can come early, never late.
pub(super) fn reminder_due(
    items: usize,
    saved: u64,
    last: Option<LastBackup>,
    not_now: Option<SystemTime>,
    now: SystemTime,
) -> bool {
    // Err: later than now.
    let since = |at: SystemTime| now.duration_since(at);
    let waiting = not_now.is_some_and(|at| since(at).is_ok_and(|waited| waited < NOT_NOW_WAITS));
    if waiting {
        return false;
    }
    match last {
        None => items >= FIRST_ITEMS,
        Some(last) => {
            let recent = since(last.at).is_ok_and(|age| age <= OLD_AFTER);
            last.saved != saved && !recent
        }
    }
}

/// When "Not now" was last said, from the vault's folder's
/// `backup-reminder.json`.
pub(super) fn not_now_of(text: &str) -> Option<SystemTime> {
    let value: Value = serde_json::from_str(text).ok()?;
    Some(UNIX_EPOCH + Duration::from_millis(value["notNow"].as_u64()?))
}

/// `backup-reminder.json`, for "Not now" said at `at`.
pub(super) fn not_now_text(at: SystemTime) -> String {
    json!({ "notNow": millis(at) }).to_string()
}
