//! Opening a vault's file ("Opening one, in order"). Nothing in it is
//! trusted before step 8, and nothing is taken from a number in it until
//! that number has been checked against its limit and against how long the
//! file really is. The numbers in the comments are the design's steps.
//!
//! - `Checked::read` is everything before the master password is asked for:
//!   steps 1 to 6, and the body's hash in step 7.
//! - `Checked::open` and `open_with_key` are the rest, with the master
//!   password or with the user key (a PIN's, or biometrics').
//!
//! The file is read where it is. Only its header, and then its body, are
//! ever in memory, and never the attachments in a backup.

use std::io::{Read, Seek, SeekFrom, Take};

use sha2::{Digest, Sha256};

use super::keys::{body_key, header_mac, stretched};
use super::write::Unlocked;
use super::{
    AttachmentId, Body, FileError, Header, MasterPassword, Result, CHECKSUM, MAC, MOST_HEADER,
    SIGNATURE, START, VERSION,
};
use crate::crypto::{decrypt_file, SymmetricKey};
use hmac::Mac;

/// How much of the body is in memory at once while only its hash is needed.
const PIECE: usize = 64 * 1024;

/// A vault's file that's whole, as far as that can be said without its
/// master password.
pub struct Checked<S> {
    source: S,
    /// How long the file is.
    length: u64,
    /// Everything before the checksum, just as it was when it was checked:
    /// what the header's MAC is of.
    signed: Vec<u8>,
    mac: [u8; MAC],
    header: Header,
    /// Where the body starts, and where it ends.
    body: (u64, u64),
}

/// An open vault.
#[derive(Debug)]
pub struct Opened {
    /// The vault's keys, to save it with.
    pub vault: Unlocked,
    pub body: Body,
    /// Where its attachments would start in its file, and where the file
    /// ends. None if the body's list of them can't be right.
    files: Option<(u64, u64)>,
}

impl Opened {
    /// Gives each attachment the body lists, in order, and where it is in
    /// this file, when the file is a backup. In the app's own `vault` none
    /// are: they're files of their own beside it. An error from `each` stops
    /// it.
    ///
    /// Answers false, and gives none, if the body's list can't be right.
    /// There's no telling where one ends and the next begins, so every
    /// attachment in a backup is missing.
    pub fn each_attachment(&self, mut each: impl FnMut(Attachment) -> Result<()>) -> Result<bool> {
        let Some((mut next, end)) = self.files else {
            return Ok(false);
        };
        // They add up to the header's `filesLength`, so none of these is
        // past where the whole file could end, and none can wrap.
        self.body.each_file(|id, length| {
            let start = next;
            next = next.saturating_add(length);
            each(Attachment {
                id,
                length,
                at: (next <= end).then_some(start),
            })
        })?;
        Ok(true)
    }
}

/// One of the attachments the body lists.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// None if what's written isn't an attachment's id. It can't be opened.
    pub id: Option<AttachmentId>,
    pub length: u64,
    /// Where it starts in this file, if all of it is here; otherwise it's
    /// missing.
    pub at: Option<u64>,
}

/// What's before a file's body, checked: steps 1 to 5.
struct Head {
    /// How long the file is.
    length: u64,
    signed: Vec<u8>,
    mac: [u8; MAC],
    header: Header,
    /// Where the body starts.
    body_at: u64,
}

/// Reads a vault's file from its start through its header, steps 1 to 5:
/// what's checked before the body is.
fn read_head<S: Read + Seek>(source: &mut S) -> Result<Head> {
    // How long it really is, which every length in it is checked
    // against before anything is read or taken for it.
    let length = source.seek(SeekFrom::End(0))?;
    source.seek(SeekFrom::Start(0))?;

    // 1. The signature.
    let mut signature = [0u8; SIGNATURE.len()];
    if length < signature.len() as u64 {
        return Err(FileError::NotAVault);
    }
    source.read_exact(&mut signature)?;
    if signature != SIGNATURE {
        return Err(FileError::NotAVault);
    }
    if length < START as u64 {
        return Err(FileError::NotWhole);
    }

    // 2. The version, which is unsigned, as the next length is.
    let mut number = [0u8; 4];
    source.read_exact(&mut number)?;
    let version = number;
    match u32::from_be_bytes(version) {
        VERSION => {}
        0 => return Err(FileError::NotAVault),
        _ => return Err(FileError::NewerApp),
    }

    // 3. The header's length, then whether the file has all of it, the
    // checksum, and the MAC.
    source.read_exact(&mut number)?;
    let header_length = match u32::from_be_bytes(number) {
        0 => return Err(FileError::Damaged),
        length if length > MOST_HEADER => return Err(FileError::TooLarge),
        length => length as usize,
    };
    // At most 4,096 and the 80 around it, so none of this can wrap.
    let signed_length = START + header_length;
    let body_at = (signed_length + CHECKSUM + MAC) as u64;
    if length < body_at {
        return Err(FileError::NotWhole);
    }

    // 4. The checksum.
    let mut signed = vec![0u8; signed_length];
    signed[..8].copy_from_slice(&signature);
    signed[8..12].copy_from_slice(&version);
    signed[12..START].copy_from_slice(&number);
    source.read_exact(&mut signed[START..])?;
    let mut checksum = [0u8; CHECKSUM];
    source.read_exact(&mut checksum)?;
    let mut mac = [0u8; MAC];
    source.read_exact(&mut mac)?;
    if Sha256::digest(&signed)[..] != checksum {
        return Err(FileError::Damaged);
    }

    // 5. The header.
    let header = Header::parse(&signed[START..])?;
    Ok(Head {
        length,
        signed,
        mac,
        header,
        body_at,
    })
}

/// A vault's file's header, read and checked as `Checked::read` reads it,
/// steps 1 to 5, without reading its body (`read_header`).
pub(super) struct HeaderOnly {
    /// Until the file is opened, only the file's word.
    pub(super) header: Header,
    signed: Vec<u8>,
    pub(super) mac: [u8; MAC],
}

impl HeaderOnly {
    /// Whether its MAC is right under this user key, in constant time, as
    /// `Checked::is_made_with` says it.
    pub(super) fn is_made_with(&self, user_key: &SymmetricKey) -> bool {
        header_mac(user_key, &self.signed)
            .verify_slice(&self.mac)
            .is_ok()
    }
}

/// A vault's file's header, without its body: what a previous copy's `key`
/// is, say, or whether `vault` is still the file a process last opened or
/// saved.
pub(super) fn read_header<S: Read + Seek>(mut source: S) -> Result<HeaderOnly> {
    read_head(&mut source).map(|head| HeaderOnly {
        header: head.header,
        signed: head.signed,
        mac: head.mac,
    })
}

impl<S: Read + Seek> Checked<S> {
    /// Reads a vault's file from its start, up to where its master password
    /// is needed.
    pub fn read(mut source: S) -> Result<Checked<S>> {
        // 1 to 5.
        let Head {
            length,
            signed,
            mac,
            header,
            body_at,
        } = read_head(&mut source)?;

        // 6. The file's length: at least to the body's end, and no more
        // than its attachments allow. Ending partway through those is fine.
        let body_end = body_at
            .checked_add(header.body_length)
            .ok_or(FileError::TooLarge)?;
        let most = body_end
            .checked_add(header.files_length)
            .ok_or(FileError::TooLarge)?;
        if length < body_end {
            return Err(FileError::NotWhole);
        }
        if length > most {
            return Err(FileError::Damaged);
        }

        // 7. The body's hash, in pieces, before the password is asked for.
        let mut hash = Sha256::new();
        let mut body = source.by_ref().take(header.body_length);
        let mut piece = vec![0u8; PIECE];
        let mut left = header.body_length;
        while left > 0 {
            let read = match body.read(&mut piece) {
                Ok(0) => return Err(FileError::NotWhole),
                Ok(read) => read,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            hash.update(&piece[..read]);
            // Never more than is left: that's all `take` gives.
            left = left.saturating_sub(read as u64);
        }
        if hash.finalize()[..] != header.body_sha256 {
            return Err(FileError::Damaged);
        }
        Ok(Checked {
            source,
            length,
            signed,
            mac,
            header,
            body: (body_at, body_end),
        })
    }

    /// What the header says. Until the vault is open, that's only the
    /// file's word for it.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// The header's MAC, as the file has it: what a save compares with the
    /// last one this process opened or saved.
    pub(super) fn mac(&self) -> [u8; MAC] {
        self.mac
    }

    /// Whether the header's MAC is right under this user key, in constant
    /// time: the header is, byte for byte, one made with it. A MAC that's
    /// the same as one this process saved says nothing until then: a
    /// header changed around it, with its checksum put right, keeps it.
    pub(super) fn is_made_with(&self, user_key: &SymmetricKey) -> bool {
        header_mac(user_key, &self.signed)
            .verify_slice(&self.mac)
            .is_ok()
    }

    /// Opens it with its master password, as typed. It can be tried again
    /// after a wrong one.
    pub fn open(&mut self, password: &MasterPassword) -> Result<Opened> {
        // 7, the rest: the password (in NFC already), the KDF, and the user
        // key. A key of another length isn't wrong here: it opened, so
        // whoever made it has the password, and step 8 refuses it.
        let stretched = stretched(password, &self.header.salt, self.header.settings)?;
        let user_key =
            self.header
                .key
                .decrypt(&stretched)
                .map_err(|_| FileError::WrongPassword {
                    unknown_character: password.unknown_character(),
                })?;
        let user_key = SymmetricKey::from_bytes(&user_key).map_err(|_| FileError::Changed)?;
        self.open_with_key(&user_key)
    }

    /// Opens it with its user key, which a PIN or biometrics gives. It's
    /// checked just as after the master password.
    pub fn open_with_key(&mut self, user_key: &SymmetricKey) -> Result<Opened> {
        // 8. The header's MAC, in constant time, of the bytes the header
        // was read from.
        header_mac(user_key, &self.signed)
            .verify_slice(&self.mac)
            .map_err(|_| FileError::Changed)?;

        // 9. The body, read now and hashed again, so what's decrypted is
        // what was checked; then its own MAC; then its JSON. Its length is
        // within its limit, and the file was that long.
        let (body_at, _) = self.body;
        let length = usize::try_from(self.header.body_length).map_err(|_| FileError::NoMemory)?;
        let mut body = Vec::new();
        body.try_reserve_exact(length)
            .map_err(|_| FileError::NoMemory)?;
        self.source.seek(SeekFrom::Start(body_at))?;
        // Within what was reserved, so it never moves.
        body.resize(length, 0);
        self.source.read_exact(&mut body)?;
        if Sha256::digest(&body)[..] != self.header.body_sha256 {
            return Err(FileError::Damaged);
        }
        let plain = decrypt_file(body, &body_key(user_key)).map_err(|_| FileError::Damaged)?;
        let body = Body::opened(plain)?;
        // Anything wrong with the list leaves the items, which still open.
        let listed = body.files_length() == Ok(self.header.files_length);
        Ok(Opened {
            vault: Unlocked::of(&self.header, user_key),
            body,
            files: listed.then_some((self.body.1, self.length)),
        })
    }

    /// One attachment's encrypted file, read from this one as it's needed,
    /// and never more than its own bytes. None if it's missing.
    pub fn attachment(&mut self, attachment: &Attachment) -> Result<Option<Take<&mut S>>> {
        let Some(at) = attachment.at else {
            return Ok(None);
        };
        self.source.seek(SeekFrom::Start(at))?;
        Ok(Some(self.source.by_ref().take(attachment.length)))
    }

    /// The vault's own part of the file, without any attachments: all that's
    /// in the app's `vault`. Read as it's needed.
    pub(super) fn vault(&mut self) -> Result<Take<&mut S>> {
        self.source.seek(SeekFrom::Start(0))?;
        Ok(self.source.by_ref().take(self.body.1))
    }
}
