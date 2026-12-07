//! Saving a local vault that's kept on this device, so a save can't lose
//! it (the meta repo's DESIGN.md, "Saving without losing it" and "The order
//! of the calls, on each system"). The step numbers in the comments are
//! that table's.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::time::Duration;

use super::disk::{self, Folder, Kind};
use super::folders::{
    look_at_names, FolderId, KeepError, Local, PreviousCopy, KEEPING, LOCK, PARTIAL, PREVIOUS,
    VAULT,
};
use super::read::read_header;
use super::{Body, Checked, FileError, NewMasterPassword, Opened, Saved, Unlocked, MAC};
use crate::crypto::SymmetricKey;

/// Test builds only (the test-hooks feature, never a release): a save the
/// disk is taken not to confirm, for the app's tests of what the screens say
/// then (`pb_test_unconfirmed`). The folder's flush after the rename (step
/// 13) is still made; only its answer is taken as a failure, once, for the
/// vault's next save, as `NotConfirmed` is when the disk doesn't confirm.
#[cfg(feature = "test-hooks")]
pub(crate) mod test_hooks {
    use std::io;
    use std::sync::Mutex;

    use super::FolderId;

    /// The vaults whose next save isn't confirmed, by their folder's id.
    static UNCONFIRMED: Mutex<Vec<String>> = Mutex::new(Vec::new());

    /// The next save of the local vault `id` here isn't confirmed.
    pub(crate) fn unconfirm_next(id: &str) {
        UNCONFIRMED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .push(id.to_owned());
    }

    /// Step 13's flush, as this save of `id` takes it: a failure, once,
    /// after `unconfirm_next`.
    pub(super) fn confirmed(id: &FolderId) -> io::Result<()> {
        let mut ids = UNCONFIRMED
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match ids.iter().position(|given| given == id.as_str()) {
            Some(at) => {
                ids.remove(at);
                Err(io::Error::other("not confirmed, by a test hook"))
            }
            None => Ok(()),
        }
    }
}

/// A vault that's open, kept on this device in `local/<id>/`: its keys, and
/// the MAC of the file this process last opened or saved, which each save
/// compares with what's on the disk.
#[derive(Debug)]
pub struct Kept {
    pub(super) local: Local,
    pub(super) id: FolderId,
    pub(super) vault: Unlocked,
    pub(super) mac: [u8; MAC],
    /// The MAC before the last save, and the user key it's under, when that
    /// save's file was put in place but the disk didn't confirm it was kept:
    /// whichever of the two a power cut leaves is this vault's own.
    pub(super) unconfirmed: Option<([u8; MAC], SymmetricKey)>,
}

/// What another save put on the disk since this process opened or saved
/// the vault, opened with the keys in memory. Nothing of this process's was
/// saved; making its change on this one is the caller's.
#[derive(Debug)]
pub struct Newer {
    opened: Opened,
    mac: [u8; MAC],
}

impl Newer {
    pub fn body(&self) -> &Body {
        &self.opened.body
    }

    /// How many times it's been saved.
    pub fn saved(&self) -> u64 {
        self.opened.vault.saved()
    }
}

impl Kept {
    /// The folder it's kept in, as this device names it.
    pub fn id(&self) -> &FolderId {
        &self.id
    }

    /// Its keys, and what its header says of them.
    pub fn vault(&self) -> &Unlocked {
        &self.vault
    }

    /// Saves `body` as the vault's next save. Done only when every step is:
    /// otherwise nothing is saved, and the error says what's on the disk.
    pub fn save(&mut self, body: &Body) -> Result<(), KeepError> {
        self.store(None, body).map(|_| ())
    }

    /// Saves `body` under a new master password: a new salt and user key,
    /// and every value encrypted again. The previous copies, which open
    /// with the old password, are deleted once the new file is in place and
    /// flushed; any that can't be are given back, and the new password is
    /// saved all the same.
    pub fn change_password(
        &mut self,
        body: &Body,
        password: &NewMasterPassword,
    ) -> Result<Vec<PreviousCopy>, KeepError> {
        let (new, body) = self
            .vault
            .change_password(body, password)
            .map_err(KeepError::Refused)?;
        self.change_to(&new, &body)
    }

    /// The new master password's save, once every value is encrypted again
    /// under `new`.
    pub(super) fn change_to(
        &mut self,
        new: &Unlocked,
        body: &Body,
    ) -> Result<Vec<PreviousCopy>, KeepError> {
        self.store(Some(new), body)
    }

    /// Takes what another save put on the disk as this vault from now on,
    /// and gives its body, to make this process's change on.
    pub fn take(&mut self, newer: Newer) -> Body {
        self.vault = newer.opened.vault;
        self.mac = newer.mac;
        self.unconfirmed = None;
        newer.opened.body
    }

    /// The save: under the vault's own keys, or a new master password's.
    /// Gives the previous copies a new password left.
    fn store(
        &mut self,
        new: Option<&Unlocked>,
        body: &Body,
    ) -> Result<Vec<PreviousCopy>, KeepError> {
        // 1.
        let folder = self.local.vault_folder(&self.id, true)?;
        // 2.
        may_take_lock()?;
        let lock = folder.lock(LOCK, self.local.wait)?.ok_or(KeepError::Busy)?;
        // 3.
        look_at_names(&folder, false)?;
        // 4.
        let on_disk = Checked::read(folder.read(VAULT)?).map_err(KeepError::OnDisk)?;
        let mac = on_disk.mac();
        let known = if mac == self.mac {
            Some(self.vault.user_key())
        } else {
            self.unconfirmed
                .as_ref()
                .filter(|(before, _)| *before == mac)
                .map(|(_, key)| key)
        };
        match known {
            // The same MAC, and a header it's right for.
            Some(key) if on_disk.is_made_with(key) => {}
            Some(_) => return Err(KeepError::OnDisk(FileError::Changed)),
            None => return Err(self.compare(on_disk, mac)),
        }
        drop(on_disk);
        // 5.
        let saved = new
            .unwrap_or(&self.vault)
            .save(body)
            .map_err(KeepError::Refused)?;
        let new_mac = saved.file.mac();
        // 6.
        folder.remove(PARTIAL)?;
        folder.remove(KEEPING)?;
        // 7 to 11.
        if let Err(error) = write_new(&folder, &saved, body).and_then(|()| keep_old(&folder)) {
            let _ = folder.remove(PARTIAL);
            let _ = folder.remove(KEEPING);
            return Err(error);
        }
        // 12. If the rename says it failed, the new file may be there all
        // the same: then it's as if it hadn't.
        if let Err(error) = folder.rename(PARTIAL, VAULT) {
            if mac_of(&folder, VAULT) != Some(new_mac) {
                let _ = folder.remove(PARTIAL);
                return Err(error.into());
            }
        }
        // 13. Whether or not the disk confirms it, `vault` is the new file
        // now, so the next save compares with it and counts on from it.
        let flushed = folder.flush(Some(VAULT));
        #[cfg(feature = "test-hooks")]
        let flushed = flushed.and_then(|()| test_hooks::confirmed(&self.id));
        self.unconfirmed = flushed
            .is_err()
            .then(|| (self.mac, self.vault.user_key().clone()));
        self.vault = saved.vault;
        self.mac = new_mac;
        if flushed.is_err() {
            return Err(KeepError::NotConfirmed);
        }
        if new.is_none() {
            return Ok(Vec::new());
        }
        // 15 and 16, under the lock still: a new master password's
        // previous copies open with the old one.
        let there: Vec<PreviousCopy> = PreviousCopy::ALL
            .into_iter()
            .filter(|copy| !matches!(folder.kind(copy.name()), Ok(Kind::Missing)))
            .collect();
        let mut left: Vec<PreviousCopy> = there
            .iter()
            .copied()
            .filter(|copy| folder.remove(copy.name()).is_err())
            .collect();
        if folder.flush(Some(VAULT)).is_err() {
            left = there;
        }
        // 14.
        drop(lock);
        Ok(left)
    }

    /// Finishes what a new master password that stopped between steps 13
    /// and 15 left: previous copies that open with the old password. Under
    /// the lock, tried once, and only while `vault` is the file this process
    /// last opened or saved (the same MAC, right under the key in memory),
    /// so a process that still has an old key never deletes a copy under a
    /// newer one. Each previous copy whose header's `key` isn't the vault's
    /// is deleted, by its header alone; one whose header can't be read is
    /// left, and so is every `damaged-<n>`. Gives the ones that couldn't be
    /// deleted, or `None` when the lock was held or `vault` isn't the one in
    /// memory: nothing was deleted, and the next opening tries again.
    pub fn finish_new_password(&self) -> Result<Option<Vec<PreviousCopy>>, KeepError> {
        let folder = self.local.vault_folder(&self.id, true)?;
        may_take_lock()?;
        let Some(lock) = folder.lock(LOCK, Duration::ZERO)? else {
            return Ok(None);
        };
        look_at_names(&folder, false)?;
        let on_disk = read_header(folder.read(VAULT)?).map_err(KeepError::OnDisk)?;
        if on_disk.mac != self.mac || !on_disk.is_made_with(self.vault.user_key()) {
            return Ok(None);
        }
        let ours = self.vault.wrapped_key();
        let old: Vec<PreviousCopy> = PreviousCopy::ALL
            .into_iter()
            .filter(|copy| matches!(folder.kind(copy.name()), Ok(Kind::File)))
            .filter(|copy| {
                folder
                    .read(copy.name())
                    .ok()
                    .and_then(|file| read_header(file).ok())
                    .is_some_and(|other| other.header.key != *ours)
            })
            .collect();
        if old.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let mut left: Vec<PreviousCopy> = old
            .iter()
            .copied()
            .filter(|copy| folder.remove(copy.name()).is_err())
            .collect();
        if folder.flush(Some(VAULT)).is_err() {
            left = old;
        }
        drop(lock);
        Ok(Some(left))
    }

    /// The vault's `vault` as it is on the disk now, read up to its
    /// password, when it's the file this process last opened or saved (the
    /// same MAC, right under the key in memory): what a backup copies
    /// (backups.rs). Read without the lock, as opening reads it: a save
    /// never changes a file in place, so the handle keeps reading this file.
    /// Otherwise why not, as a save's step 4 says it: `Newer` (another
    /// PassBundle's save, opened, to take in), `NewPassword`, `Older`, or
    /// what's wrong with it (`OnDisk`).
    pub(super) fn current(&self) -> Result<Checked<File>, KeepError> {
        let folder = self.local.vault_folder(&self.id, false)?;
        match folder.kind(VAULT)? {
            Kind::File => {}
            Kind::Missing => return Err(KeepError::Missing),
            Kind::Folder | Kind::Other => return Err(KeepError::NotOurs),
        }
        let on_disk = Checked::read(folder.read(VAULT)?).map_err(KeepError::OnDisk)?;
        let mac = on_disk.mac();
        if mac != self.mac {
            return Err(self.compare(on_disk, mac));
        }
        if !on_disk.is_made_with(self.vault.user_key()) {
            return Err(KeepError::OnDisk(FileError::Changed));
        }
        Ok(on_disk)
    }

    /// Step 4, when the file on the disk isn't the one this process last
    /// opened or saved: why nothing is saved.
    fn compare(&self, mut on_disk: Checked<File>, mac: [u8; MAC]) -> KeepError {
        if on_disk.header().key != *self.vault.wrapped_key() {
            return KeepError::NewPassword;
        }
        match on_disk.open_with_key(self.vault.user_key()) {
            Ok(opened) if opened.vault.vault_id() != self.vault.vault_id() => {
                KeepError::OnDisk(FileError::Changed)
            }
            Ok(opened) if opened.vault.saved() > self.vault.saved() => {
                KeepError::Newer(Box::new(Newer { opened, mac }))
            }
            Ok(_) => KeepError::Older,
            Err(error) => KeepError::OnDisk(error),
        }
    }
}

/// Where a save may take the lock. On the iPhone, iOS ends an app that's
/// suspended while it holds a lock in a shared folder (`0xdead10cc`), so a
/// save takes it only inside a background task, and one that can't start a
/// task doesn't start: that's piece 15's, here. Everywhere else a save goes
/// straight on.
pub(super) fn may_take_lock() -> Result<(), KeepError> {
    Ok(())
}

/// Steps 7 and 8: `PARTIAL` made new, written, flushed, and read back.
pub(super) fn write_new(folder: &Folder, saved: &Saved, body: &Body) -> Result<(), KeepError> {
    let mut file = folder.create(PARTIAL)?;
    for part in saved.file.parts() {
        file.write_all(part)?;
    }
    file.flush()?;
    drop(file);
    read_back(folder, saved, body)
}

/// Step 8: `PARTIAL` read again with a new handle, from the disk where the
/// OS can be asked to (disk.rs, `drop_cache`). Every byte has to be what
/// was meant, and it has to open with the keys it was saved under to the
/// body that was meant.
fn read_back(folder: &Folder, saved: &Saved, body: &Body) -> Result<(), KeepError> {
    let mut back = folder.read(PARTIAL)?;
    disk::drop_cache(&back);
    if !is_just(&mut back, &saved.file.parts())? {
        return Err(KeepError::ReadBack);
    }
    back.seek(SeekFrom::Start(0))?;
    let not_back = |error| match error {
        FileError::Io(kind) => KeepError::Io(kind),
        FileError::NoMemory => KeepError::Refused(FileError::NoMemory),
        _ => KeepError::ReadBack,
    };
    let opened = Checked::read(back)
        .and_then(|mut checked| checked.open_with_key(saved.vault.user_key()))
        .map_err(not_back)?;
    if opened.body.text() != body.text() {
        return Err(KeepError::ReadBack);
    }
    Ok(())
}

/// Whether `from` is exactly these bytes, one after another, and nothing
/// more. Read in pieces.
pub(super) fn is_just(from: &mut impl Read, parts: &[&[u8]]) -> io::Result<bool> {
    let mut piece = vec![0u8; 64 * 1024];
    for part in parts {
        let mut left = *part;
        while !left.is_empty() {
            let most = left.len().min(piece.len());
            let read = match from.read(&mut piece[..most]) {
                Ok(0) => return Ok(false),
                Ok(read) => read,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            if piece[..read] != left[..read] {
                return Ok(false);
            }
            left = &left[read..];
        }
    }
    Ok(from.read(&mut piece[..1])? == 0)
}

/// Steps 9 to 11: the old file kept as `previous-1`, the others moved
/// along, and the folder flushed before `vault` changes.
pub(super) fn keep_old(folder: &Folder) -> Result<(), KeepError> {
    // 9.
    second_name(folder, VAULT, KEEPING)?;
    // 10.
    if folder.kind(PREVIOUS[1])? == Kind::File {
        folder.rename(PREVIOUS[1], PREVIOUS[2])?;
    }
    if folder.kind(PREVIOUS[0])? == Kind::File {
        folder.rename(PREVIOUS[0], PREVIOUS[1])?;
    }
    folder.rename(KEEPING, PREVIOUS[0])?;
    // 11.
    folder.flush(Some(PREVIOUS[0]))?;
    Ok(())
}

/// `to`, which mustn't be there, as a second name for the plain file
/// `from` (a hard link), or where that's refused (Android's rules for apps,
/// FAT32, exFAT), a copy of it, flushed.
pub(super) fn second_name(folder: &Folder, from: &str, to: &str) -> Result<(), KeepError> {
    match folder.link(from, to) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists || disk::is_not_ours(&error) => {
            return Err(error.into())
        }
        Err(_) => {}
    }
    let mut source = folder.read(from)?;
    let length = source.metadata()?.len();
    let mut copy = folder.create(to)?;
    copy.copy_from(&mut source, length)?;
    copy.flush()?;
    Ok(())
}

/// The header's MAC of the file at `name`, if it's whole.
pub(super) fn mac_of(folder: &Folder, name: &str) -> Option<[u8; MAC]> {
    let file = folder.read(name).ok()?;
    Checked::read(file).ok().map(|checked| checked.mac())
}
