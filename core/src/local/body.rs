//! The file's body ("The file"): JSON, encrypted under the body key. What's
//! checked here is what the file's limits and its attachments need. Items,
//! folders, and the rest are kept just as they're written, what this version
//! doesn't know included; opening the items is `vault.rs`'s.

use std::fmt;

use zeroize::{Zeroize, Zeroizing};

use super::{
    is_encrypted_length, json, FileError, Result, MOST_BODY, MOST_FILES, MOST_ITEM, MOST_ITEMS,
};
use crate::crypto::encrypted_file_len;

/// A body's JSON, within version 1's limits. Overwritten when it's dropped.
pub struct Body(Zeroizing<String>);

impl fmt::Debug for Body {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Body(..)")
    }
}

impl Body {
    /// The body's JSON, to save, checked the way it's checked when it's
    /// opened, so what's saved opens.
    pub fn new(text: Zeroizing<String>) -> Result<Body> {
        // What it's encrypted as, which is what's limited.
        let encrypted = u64::try_from(text.len())
            .ok()
            .filter(|length| *length <= MOST_BODY)
            .map(encrypted_file_len);
        if encrypted.is_none_or(|length| length > MOST_BODY) {
            return Err(FileError::TooLarge);
        }
        let mut ciphers = None;
        let mut twice = false;
        let is_object = json::each_field(&text, |name, value| {
            if name == "ciphers" {
                twice |= ciphers.replace(value).is_some();
            }
            true
        });
        if !is_object {
            return Err(FileError::Damaged);
        }
        if json::nests_deeper(&text, json::MOST_NESTED) {
            return Err(FileError::TooLarge);
        }
        // Two would be two bodies to two readers, and only one would have
        // been checked.
        let ciphers = ciphers.filter(|_| !twice).ok_or(FileError::Damaged)?;
        let mut items = 0;
        let mut too_large = false;
        let is_list = json::each_element(ciphers, |item| {
            items += 1;
            too_large |= items > MOST_ITEMS || item.len() > MOST_ITEM;
            !too_large
        });
        if too_large {
            return Err(FileError::TooLarge);
        }
        if !is_list {
            return Err(FileError::Damaged);
        }
        Ok(Body(text))
    }

    /// A body as it was decrypted.
    pub(super) fn opened(mut plain: Zeroizing<Vec<u8>>) -> Result<Body> {
        // The same memory, so there's one copy to overwrite.
        match String::from_utf8(std::mem::take(&mut *plain)) {
            Ok(text) => Body::new(Zeroizing::new(text)),
            Err(error) => {
                error.into_bytes().zeroize();
                Err(FileError::Damaged)
            }
        }
    }

    /// The JSON, as it's written.
    pub fn text(&self) -> &str {
        &self.0
    }

    /// Gives each attachment the body lists, in order, as its id and its
    /// encrypted length, and answers those lengths added up. `Damaged` if
    /// the list can't be right: each length has to be written as a number
    /// may be, and be an encrypted file's. `TooLarge` if they add up to more
    /// than there may be. Some may have been given already. An error from
    /// `each` stops it.
    ///
    /// Nothing is kept for each one: how many there are is the file's to
    /// say, and a body has room for millions.
    pub(super) fn each_file(
        &self,
        mut each: impl FnMut(Option<AttachmentId>, u64) -> Result<()>,
    ) -> Result<u64> {
        let mut files = None;
        let once = json::each_field(self.text(), |name, value| {
            name != "files" || files.replace(value).is_none()
        });
        let files = files.filter(|_| once).ok_or(FileError::Damaged)?;
        let mut sum = 0u64;
        let mut stopped = FileError::Damaged;
        let right = json::each_element(files, |file| {
            let Some((id, length)) = listed(file) else {
                return false;
            };
            // Never wraps, however many there are and whatever they say.
            match sum.checked_add(length) {
                Some(more) if more <= MOST_FILES => sum = more,
                _ => {
                    stopped = FileError::TooLarge;
                    return false;
                }
            }
            each(id, length).map_err(|error| stopped = error).is_ok()
        });
        if right {
            Ok(sum)
        } else {
            Err(stopped)
        }
    }

    /// How long the attachments' encrypted files are in all: what the
    /// header's `filesLength` is. The whole list is checked.
    pub(super) fn files_length(&self) -> Result<u64> {
        self.each_file(|_, _| Ok(()))
    }
}

/// One of the attachments the body lists: its id, and its encrypted length.
/// None if its length can't be right, or it's given twice. An id that's
/// given twice, or isn't one the app makes, is no id, and it keeps its place
/// in the file.
fn listed(text: &str) -> Option<(Option<AttachmentId>, u64)> {
    let mut id = None;
    let mut ids = 0;
    let mut length = None;
    let right = json::each_field(text, |name, value| match name {
        "id" => {
            ids += 1;
            id = json::string(value).and_then(|id| AttachmentId::new(&id));
            true
        }
        "length" => length.replace(value).is_none(),
        _ => true,
    });
    let length = length
        .and_then(json::number)
        .filter(|length| is_encrypted_length(*length))?;
    right.then(|| (id.filter(|_| ids == 1), length))
}

/// An attachment's id, which is also its file's name: 32 lowercase hex
/// digits. There's no other way to have one, so nothing else from a file can
/// become part of a path.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct AttachmentId([u8; 32]);

impl AttachmentId {
    /// None if it isn't one.
    pub fn new(id: &str) -> Option<AttachmentId> {
        let digits: [u8; 32] = id.as_bytes().try_into().ok()?;
        digits
            .iter()
            .all(|digit| matches!(digit, b'0'..=b'9' | b'a'..=b'f'))
            .then_some(AttachmentId(digits))
    }

    pub fn as_str(&self) -> &str {
        std::str::from_utf8(&self.0).expect("hex digits")
    }
}

impl fmt::Debug for AttachmentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}
