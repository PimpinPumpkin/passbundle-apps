//! Restoring a backup (the meta repo's DESIGN.md, "Backups" and "Backups in
//! the core (piece 5)"): read and checked as "Opening one, in order" says,
//! opened with its own master password, then made a vault of its own under
//! a new id here, or put in place of the vault here that's a copy of it,
//! which is kept as a previous copy. Nothing about the file or its keys
//! changes: a vault restored as its own is the backup's own bytes, and one
//! that replaces another is a save under the backup's own keys.

use std::fs::{File, OpenOptions};
use std::io::{Seek, SeekFrom};
use std::path::Path;

use zeroize::Zeroizing;

use super::backups::{listed_files, same_bytes};
use super::disk::{self, Folder, Kind};
use super::folders::{
    keep_damaged, look_at_names, newest_whole, FolderId, KeepError, Local, KEEPING, LOCK, PARTIAL,
    PREVIOUS, VAULT,
};
use super::read::{read_header, Checked, Opened};
use super::saving::{keep_old, mac_of, may_take_lock, write_new, Kept};
use super::{Body, FileError, Header, LocalError, MasterPassword, MAC};
use crate::crypto::SymmetricKey;

/// What the design says to a file this device has never seen, as it's
/// restored ("Backups").
pub const NEVER_SEEN: &str =
    "Only open a vault you made. PassBundle will offer its logins on the sites they name.";

/// Why a backup wasn't restored. Nothing on this device changed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RestoreError {
    /// The file isn't a whole vault, or doesn't open: why.
    File(FileError),
    /// That isn't its master password, and how many wrong ones in a row
    /// for this file.
    WrongPassword { unknown_character: bool, tries: u32 },
    /// No backup is open to restore.
    NothingOpen,
    /// A vault here is a copy of it (the same `vaultId`): it can replace
    /// that one, and isn't restored beside it.
    Here,
    /// The vault it was to replace isn't a copy of it.
    NotACopy,
    /// The vault here, or a copy of it in its folder, has another master
    /// password than the backup, so replacing it would lose that copy.
    OtherPassword,
}

/// A backup to restore: its file, whole, opened with its master password.
/// Held until it's restored or let go, as an open vault is; its keys and
/// body are wiped when it's dropped.
pub struct Backup {
    /// Read where it is, through the handle it was checked through.
    file: Checked<File>,
    opened: Opened,
    /// Its header's MAC, which a copy of it must have.
    mac: [u8; MAC],
    name: Option<String>,
    items: usize,
    attachments: usize,
    missing: usize,
}

/// A backup's file, at the path the app gives: a plain file, opened without
/// waiting on a pipe and read up to its password, steps 1 to 7.
fn read(path: &Path) -> Result<Checked<File>, FileError> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(&mut options, libc::O_NONBLOCK);
    let file = match options.open(path) {
        Ok(file) => file,
        // Windows won't open a folder as a file, and says access is
        // denied: it's refused as not a vault, as it is elsewhere.
        Err(_) if std::fs::metadata(path).is_ok_and(|meta| meta.is_dir()) => {
            return Err(FileError::NotAVault);
        }
        Err(error) => return Err(error.into()),
    };
    if !file.metadata()?.is_file() {
        return Err(FileError::NotAVault);
    }
    Checked::read(file)
}

impl Backup {
    /// Whether the file at `path` is a whole vault, before its password is
    /// asked for: each refusal its own.
    pub fn check(path: &Path) -> Result<(), FileError> {
        read(path).map(|_| ())
    }

    /// Reads the file at `path` again and opens it with its master
    /// password, in NFC, as opening a vault does.
    pub fn open(path: &Path, typed: &[u8]) -> Result<Backup, FileError> {
        let password = MasterPassword::for_opening(typed)?;
        let mut file = read(path)?;
        let opened = file.open(&password)?;
        let mac = file.mac();
        let attachments = listed_files(&opened.body);
        let mut missing = 0;
        let listed = opened.each_attachment(|attachment| {
            missing += usize::from(attachment.id.is_none() || attachment.at.is_none());
            Ok(())
        })?;
        if !listed {
            missing = attachments;
        }
        let keys = &opened.vault;
        let vault = super::items::opened(&opened.body, keys.vault_id(), keys.user_key());
        Ok(Backup {
            name: super::items::name(&opened.body, keys.user_key()),
            items: super::backups::item_count(&vault),
            file,
            opened,
            mac,
            attachments,
            missing,
        })
    }

    /// The vault's id, the same for every copy of it.
    pub fn vault_id(&self) -> &str {
        self.opened.vault.vault_id()
    }

    /// How many times it had been saved.
    pub fn saved(&self) -> u64 {
        self.opened.vault.saved()
    }

    /// Its name.
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// How many items it has, not counting the trash.
    pub fn items(&self) -> usize {
        self.items
    }

    /// How many attachments its body lists.
    pub fn attachments(&self) -> usize {
        self.attachments
    }

    /// How many of those aren't all in the file.
    pub fn missing(&self) -> usize {
        self.missing
    }

    pub(super) fn user_key(&self) -> &SymmetricKey {
        self.opened.vault.user_key()
    }

    /// Its body, again, for the vault it becomes.
    fn body(&self) -> Result<Body, FileError> {
        Body::new(Zeroizing::new(self.opened.body.text().to_owned()))
    }

    /// Steps 3 and 4 of making a vault, for one restored as its own:
    /// `PARTIAL` made new with the backup's own part (its signature to its
    /// body's end) copied in pieces, and flushed; then read again by a new
    /// handle (on Linux from the disk), every byte compared with the
    /// backup's, and opened with its key, to its header's MAC and its body.
    fn write_own(&mut self, folder: &Folder) -> Result<(), KeepError> {
        let unread = |error| match error {
            FileError::Io(kind) => KeepError::Io(kind),
            other => KeepError::OnDisk(other),
        };
        let mut file = folder.create(PARTIAL)?;
        let mut own = self.file.vault().map_err(unread)?;
        let length = own.limit();
        file.copy_from(&mut own, length)?;
        file.flush()?;
        drop(file);
        let mut back = folder.read(PARTIAL)?;
        disk::drop_cache(&back);
        let mut own = self.file.vault().map_err(unread)?;
        if !same_bytes(&mut back, &mut own)? {
            return Err(KeepError::ReadBack);
        }
        back.seek(SeekFrom::Start(0))?;
        let not_back = |error| match error {
            FileError::Io(kind) => KeepError::Io(kind),
            FileError::NoMemory => KeepError::Refused(FileError::NoMemory),
            _ => KeepError::ReadBack,
        };
        let mut checked = Checked::read(back).map_err(not_back)?;
        if checked.mac() != self.mac {
            return Err(KeepError::ReadBack);
        }
        let opened = checked.open_with_key(self.user_key()).map_err(not_back)?;
        if opened.body.text() != self.opened.body.text() {
            return Err(KeepError::ReadBack);
        }
        Ok(())
    }
}

/// A file's header, if it's a plain file that's whole as far as that can be
/// said without its password (`Checked::read`).
fn whole_header(folder: &Folder, name: &str) -> Option<Header> {
    if folder.kind(name).ok()? != Kind::File {
        return None;
    }
    Checked::read(folder.read(name).ok()?)
        .ok()
        .map(|checked| checked.header().clone())
}

/// What the vault in a folder says it is: its `vault`'s header where that's
/// whole, or else its newest whole previous copy's, which opening offers in
/// its place. None if neither is there.
fn identity_in(folder: &Folder) -> Option<Header> {
    whole_header(folder, VAULT)
        .or_else(|| newest_whole(folder).and_then(|copy| whole_header(folder, copy.copy.name())))
}

/// Whether `backup` may replace the vault in `folder`: it's a copy of it
/// (`identity_in`'s `vaultId` is the backup's), and nothing there is under
/// another master password. Opening a vault deletes each previous copy
/// whose `key` isn't its own ("Copies a stopped new password left"), so
/// after a replace that would delete the vault here, which "Replace" keeps;
/// so `vault` and each previous copy, as far as their headers read, must
/// have the backup's `key`. Gives the most times any of them, or the
/// backup, was saved.
fn replaceable(folder: &Folder, backup: &Backup) -> Result<u64, LocalError> {
    let ours = identity_in(folder).ok_or(LocalError::Restore(RestoreError::NotACopy))?;
    if ours.vault_id() != backup.vault_id() {
        return Err(LocalError::Restore(RestoreError::NotACopy));
    }
    let mut most = backup.saved();
    for name in std::iter::once(&VAULT).chain(&PREVIOUS) {
        if folder.kind(name).map_err(KeepError::from)? != Kind::File {
            continue;
        }
        let Ok(there) = read_header(folder.read(name).map_err(KeepError::from)?) else {
            continue;
        };
        if there.header.key != *backup.opened.vault.wrapped_key() {
            return Err(LocalError::Restore(RestoreError::OtherPassword));
        }
        most = most.max(there.header.saved);
    }
    Ok(most)
}

impl Local {
    /// What the vault in `id`'s folder says it is (`identity_in`), without
    /// its password: only the file's word. Nothing changes.
    pub(super) fn identity(&self, id: &FolderId) -> Option<Header> {
        identity_in(&self.vault_folder(id, false).ok()?)
    }

    /// Whether `backup` may replace the vault in `id`'s folder now
    /// (`replaceable`). Nothing changes; `replace` asks again under the
    /// vault's lock.
    pub(super) fn may_replace(&self, id: &FolderId, backup: &Backup) -> Result<(), LocalError> {
        replaceable(&self.vault_folder(id, false)?, backup).map(|_| ())
    }

    /// Restores `backup` as a vault of its own, as making a vault makes one
    /// ("Making a vault", steps 1 to 6), under a new id from this device's
    /// random source, its first file the backup's own part
    /// (`Backup::write_own`). If anything fails before it's in place, the
    /// folder is deleted. Gives it, open, with its body.
    pub(super) fn restore_new(&self, backup: &mut Backup) -> Result<(Kept, Body), LocalError> {
        let body = backup.body()?;
        let id = self.make_first(|folder| backup.write_own(folder))?;
        let kept = Kept {
            local: self.clone(),
            id,
            vault: backup.opened.vault.clone(),
            mac: backup.mac,
            unconfirmed: None,
        };
        Ok((kept, body))
    }

    /// Replaces the vault in `id`'s folder with `backup`, a copy of it,
    /// under its lock: the backup's body is that vault's next save, under
    /// the backup's own keys, one more than the most the vault here, its
    /// previous copies, or the backup was saved. It's a save's steps 3 and
    /// 6 to 13, the vault here kept as `previous-1` (the others moved
    /// along) where it's whole, or as `damaged-<n>` where it isn't, so it
    /// never pushes a whole copy out. Nothing is deleted. Gives the vault,
    /// open, with its body.
    pub(super) fn replace(
        &self,
        id: &FolderId,
        backup: &Backup,
    ) -> Result<(Kept, Body), LocalError> {
        let body = backup.body()?;
        // 1 to 3.
        let folder = self.vault_folder(id, true)?;
        may_take_lock()?;
        let _lock = folder
            .lock(LOCK, self.wait)
            .map_err(KeepError::from)?
            .ok_or(KeepError::Busy)?;
        look_at_names(&folder, true)?;
        let most = replaceable(&folder, backup)?;
        // Whether the vault here is whole: a file that can't be read now is
        // an error, never taken for a damaged one.
        let here = match folder.kind(VAULT).map_err(KeepError::from)? {
            Kind::Missing => None,
            _ => match Checked::read(folder.read(VAULT).map_err(KeepError::from)?) {
                Ok(_) => Some(true),
                Err(FileError::Io(kind)) => return Err(KeepError::Io(kind).into()),
                Err(_) => Some(false),
            },
        };
        // 5: the next save after the most there's been.
        let saved = backup
            .opened
            .vault
            .counting_from(most)
            .save(&backup.opened.body)
            .map_err(KeepError::Refused)?;
        let new_mac = saved.file.mac();
        // 6.
        folder.remove(PARTIAL).map_err(KeepError::from)?;
        folder.remove(KEEPING).map_err(KeepError::from)?;
        // 7 to 11.
        let written = write_new(&folder, &saved, &backup.opened.body).and_then(|()| match here {
            Some(true) => keep_old(&folder),
            Some(false) => keep_damaged(&folder).map(|_| ()),
            None => Ok(()),
        });
        if let Err(error) = written {
            let _ = folder.remove(PARTIAL);
            let _ = folder.remove(KEEPING);
            return Err(error.into());
        }
        // 12. If the rename says it failed, the new file may be there all
        // the same.
        if let Err(error) = folder.rename(PARTIAL, VAULT) {
            if mac_of(&folder, VAULT) != Some(new_mac) {
                let _ = folder.remove(PARTIAL);
                return Err(KeepError::from(error).into());
            }
        }
        // 13.
        folder
            .flush(Some(VAULT))
            .map_err(|_| KeepError::NotConfirmed)?;
        let kept = Kept {
            local: self.clone(),
            id: id.clone(),
            vault: saved.vault,
            mac: new_mac,
            unconfirmed: None,
        };
        Ok((kept, body))
    }
}
