//! Making a vault, saving one, and writing a backup ("The file"): each gives
//! the exact bytes. What's saved goes through the reader's own checks first,
//! so nothing is made that it would refuse. Getting the bytes safely onto
//! the disk is the next piece's.

use std::fmt;
use std::io::{self, Read, Seek, Write};

use hmac::Mac;
use sha2::{Digest, Sha256};

use super::keys::{body_key, header_mac, stretched, Os, Random};
use super::read::{Checked, Opened};
use super::{
    AttachmentId, Body, FileError, Header, MasterPassword, NewMasterPassword, Result, Settings,
    CHECKSUM, MAC, MOST_BODY, MOST_HEADER, MOST_NUMBER, SIGNATURE, START, VERSION,
};
use crate::crypto::{EncString, FileToEncrypt, SymmetricKey};

/// An open vault's keys, and what its header says of them: what each save of
/// it has in common. It comes from a vault that was opened, so its header's
/// MAC was right, or from one made or changed here.
#[derive(Clone)]
pub struct Unlocked {
    vault_id: String,
    /// How many times it's been saved: 0 for one that never was.
    saved: u64,
    settings: Settings,
    salt: [u8; 16],
    /// The user key under the stretched master key.
    key: EncString,
    user_key: SymmetricKey,
}

/// Never its keys.
impl fmt::Debug for Unlocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Unlocked")
            .field("vault_id", &self.vault_id)
            .field("saved", &self.saved)
            .finish_non_exhaustive()
    }
}

/// A save that's ready to be written.
#[derive(Debug)]
pub struct Saved {
    pub file: File,
    /// The vault as of this save, for the next one, once this one is kept.
    pub vault: Unlocked,
}

/// A vault's file, ready to be written. The body isn't copied to join the
/// rest, so it's in memory once.
pub struct File {
    /// Everything before the body.
    head: Vec<u8>,
    body: Vec<u8>,
}

impl fmt::Debug for File {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("File(..)")
    }
}

impl File {
    pub fn write_to(&self, out: &mut impl Write) -> io::Result<()> {
        out.write_all(&self.head)?;
        out.write_all(&self.body)
    }

    /// Everything before the body, then the body: the whole file.
    pub(super) fn parts(&self) -> [&[u8]; 2] {
        [&self.head, &self.body]
    }

    /// The header's MAC, the last part of the head.
    pub(super) fn mac(&self) -> [u8; MAC] {
        let mut mac = [0u8; MAC];
        mac.copy_from_slice(&self.head[self.head.len() - MAC..]);
        mac
    }
}

impl Unlocked {
    /// A new vault's keys, under its master password. It isn't a vault until
    /// it's first saved, with a body whose values are under `user_key`.
    pub fn create(password: &NewMasterPassword) -> Result<Unlocked> {
        Unlocked::create_from(password, &mut Os)
    }

    pub(super) fn create_from(
        password: &NewMasterPassword,
        random: &mut impl Random,
    ) -> Result<Unlocked> {
        let vault_id = random.vault_id();
        Unlocked::keyed(vault_id, 0, Settings::WRITTEN, password, random)
    }

    /// Keys under a master password that was just set: a new salt and a new
    /// user key, each time.
    pub(super) fn keyed(
        vault_id: String,
        saved: u64,
        settings: Settings,
        password: &NewMasterPassword,
        random: &mut impl Random,
    ) -> Result<Unlocked> {
        let salt = random.salt();
        let user_key = random.user_key();
        let key = stretched(password.password(), &salt, settings)?
            .encrypt_with_iv(&user_key.to_bytes(), random.iv());
        Ok(Unlocked {
            vault_id,
            saved,
            settings,
            salt,
            key,
            user_key,
        })
    }

    /// What a vault that's open has: the header whose MAC is right, and the
    /// key it's right for.
    pub(super) fn of(header: &Header, user_key: &SymmetricKey) -> Unlocked {
        Unlocked {
            vault_id: header.vault_id.clone(),
            saved: header.saved,
            settings: header.settings,
            salt: header.salt,
            key: header.key.clone(),
            user_key: user_key.clone(),
        }
    }

    pub fn vault_id(&self) -> &str {
        &self.vault_id
    }

    /// How many times it's been saved.
    pub fn saved(&self) -> u64 {
        self.saved
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// The key every value in the body is under.
    pub fn user_key(&self) -> &SymmetricKey {
        &self.user_key
    }

    /// The same keys, counting on from `saved`: its next save is one more.
    /// A backup that replaces a vault here is saved that way, one more than
    /// the most that vault and its copies were saved (restore.rs).
    pub(super) fn counting_from(&self, saved: u64) -> Unlocked {
        Unlocked {
            saved,
            ..self.clone()
        }
    }

    /// The same keys, for a vault with another id.
    #[cfg(test)]
    pub(super) fn with_vault_id(&self, vault_id: &str) -> Unlocked {
        Unlocked {
            vault_id: vault_id.to_owned(),
            ..self.clone()
        }
    }

    /// The same keys, as if saved this many times.
    #[cfg(test)]
    pub(super) fn with_saved(&self, saved: u64) -> Unlocked {
        Unlocked {
            saved,
            ..self.clone()
        }
    }

    /// The user key under the stretched master key, as the header has it.
    pub(super) fn wrapped_key(&self) -> &EncString {
        &self.key
    }

    /// Whether this is the vault's master password: it opens the header's
    /// `key`, with the header's salt and KDF settings, as opening the file
    /// does, to the user key in memory (compared in constant time). Nothing
    /// is kept. `NoMemory` if the KDF can't have its memory.
    pub(super) fn is_master_password(&self, password: &MasterPassword) -> Result<bool> {
        let stretched = stretched(password, &self.salt, self.settings)?;
        let Ok(opened) = self.key.decrypt(&stretched) else {
            return Ok(false);
        };
        let ours = self.user_key.to_bytes();
        Ok(opened.len() == ours.len()
            && opened
                .iter()
                .zip(ours.iter())
                .fold(0u8, |differ, (a, b)| differ | (a ^ b))
                == 0)
    }

    /// The number of the next save, or `NoMoreSaves`. The count never wraps,
    /// starts again, or stays the same: an older copy could then pass for
    /// the newest.
    pub(super) fn next_save(&self) -> Result<u64> {
        self.saved
            .checked_add(1)
            .filter(|saved| *saved <= MOST_NUMBER)
            .ok_or(FileError::NoMoreSaves)
    }

    /// The vault's next save, with this body: its whole file, under the same
    /// keys, with a new IV for the body. Refused if it wouldn't open.
    pub fn save(&self, body: &Body) -> Result<Saved> {
        self.save_from(body, &mut Os)
    }

    pub(super) fn save_from(&self, body: &Body, random: &mut impl Random) -> Result<Saved> {
        let saved = self.next_save()?;
        // A list that can't be right would lose every attachment in the
        // vault's next backup.
        let files_length = body.files_length()?;
        let body = encrypt(body, &body_key(&self.user_key), random.iv())?;
        let header = Header {
            vault_id: self.vault_id.clone(),
            saved,
            settings: self.settings,
            salt: self.salt,
            key: self.key.clone(),
            body_length: body.len() as u64,
            body_sha256: Sha256::digest(&body).into(),
            files_length,
        };
        let text = header.text();
        if Header::parse(text.as_bytes())? != header {
            return Err(FileError::Damaged);
        }
        let head = head(&text, &self.user_key)?;
        Ok(Saved {
            file: File { head, body },
            vault: Unlocked {
                saved,
                ..self.clone()
            },
        })
    }
}

/// The body, encrypted in upstream's file format under the body key.
pub(super) fn encrypt(body: &Body, key: &SymmetricKey, iv: [u8; 16]) -> Result<Vec<u8>> {
    let mut text = body.text().as_bytes();
    let mut file = FileToEncrypt::with_room(text.len()).map_err(|_| FileError::NoMemory)?;
    while !text.is_empty() {
        file.read_from(&mut text, usize::MAX)?;
    }
    let encrypted = file.encrypt_with_iv(key, iv);
    if encrypted.len() as u64 > MOST_BODY {
        return Err(FileError::TooLarge);
    }
    Ok(encrypted)
}

/// Everything before the body: the start, the header, the checksum, and the
/// header's MAC.
pub(super) fn head(header: &str, user_key: &SymmetricKey) -> Result<Vec<u8>> {
    let length = u32::try_from(header.len())
        .ok()
        .filter(|length| *length <= MOST_HEADER)
        .ok_or(FileError::TooLarge)?;
    // At most 4,096 and the 80 around it.
    let mut head = Vec::with_capacity(START + header.len() + CHECKSUM + MAC);
    head.extend_from_slice(&SIGNATURE);
    head.extend_from_slice(&VERSION.to_be_bytes());
    head.extend_from_slice(&length.to_be_bytes());
    head.extend_from_slice(header.as_bytes());
    let checksum = Sha256::digest(&head);
    let mac = header_mac(user_key, &head).finalize().into_bytes();
    head.extend_from_slice(&checksum);
    head.extend_from_slice(&mac);
    Ok(head)
}

/// Writes a backup: the vault's file as it is, since a backup isn't a save,
/// then each attachment's encrypted file in the order the body lists them.
/// `opened` is what `vault` opened to, and `attachment` opens an
/// attachment's file. Each is read and written in pieces, and has to be just
/// as long as the body says. After an error, what's been written isn't a
/// backup.
pub fn write_backup<S: Read + Seek, R: Read>(
    vault: &mut Checked<S>,
    opened: &Opened,
    out: &mut impl Write,
    mut attachment: impl FnMut(AttachmentId) -> io::Result<R>,
) -> Result<()> {
    // Every one has to be there, so the list is checked before anything is
    // written.
    let no_id = FileError::Damaged;
    if !opened.each_attachment(|file| file.id.map(|_| ()).ok_or(no_id))? {
        return Err(FileError::Damaged);
    }
    let mut own = vault.vault()?;
    let length = own.limit();
    copy(&mut own, length, out)?;
    opened.each_attachment(|file| {
        let mut source = attachment(file.id.ok_or(no_id)?)?;
        copy(&mut source, file.length, out)?;
        if io::copy(&mut source.take(1), &mut io::sink())? != 0 {
            return Err(FileError::Damaged);
        }
        Ok(())
    })?;
    Ok(())
}

/// Copies exactly this many bytes, in pieces.
fn copy(from: &mut impl Read, length: u64, to: &mut impl Write) -> Result<()> {
    if io::copy(&mut from.take(length), to)? != length {
        return Err(FileError::NotWhole);
    }
    Ok(())
}
