//! A local vault's master password: what was typed, as bytes, in Unicode
//! Normalization Form C, and nothing else changed. "é" can be one code point
//! or two, which look the same and would make different keys, and which one
//! someone types isn't their choice.
//!
//! `MasterPassword` is the only type the vault's key is derived from
//! (`keys::stretched`), and `take`, below, is the only thing that makes one:
//! its fields are private to this file, it has no other constructor, and it
//! can't be cloned, deserialized, or made from anything else. The two ways
//! in both go through `take`:
//!
//! - `MasterPassword::for_opening`, for anything that checks the password.
//! - `NewMasterPassword::for_setting`, for setting one. It's a type of its
//!   own, and the only one a vault is made with or changed to, so a password
//!   that was only ever typed to open a vault is never set.

use std::fmt::{self, Write};

use icu_normalizer::ComposingNormalizerBorrowed;
use icu_properties::{props::GeneralCategory, CodePointMapData};
use zeroize::Zeroizing;

use super::{FileError, Result};
use crate::health;

/// The fewest characters a new master password has: code points in NFC.
const FEWEST: usize = 12;

/// The least score a new master password has: "strong" (`health::word`).
const STRONG: u8 = 4;

/// The most NFC can make of text, in UTF-8: three times as long.
const MOST_LONGER: usize = 3;

/// A master password as it's used: in NFC, overwritten when it's dropped.
pub struct MasterPassword {
    nfc: Zeroizing<String>,
    /// It has a code point this app's Unicode has no character for.
    unknown_character: bool,
}

/// A master password that may be set: whole text, every character known, long
/// enough, and strong.
pub struct NewMasterPassword(MasterPassword);

/// Why a master password can't be set. Only the first of these that's true.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CantSet {
    /// It isn't whole text: not UTF-8, or U+0000 or U+FFFD is in it.
    NotText,
    /// It has a code point this app's Unicode has no character for (a
    /// noncharacter included). A later version could change its NFC.
    Unassigned,
    /// It has fewer than 12 code points in NFC.
    TooShort,
    /// It isn't strong, as Health says it.
    NotStrong,
    /// This device doesn't have the memory free.
    NoMemory,
}

impl MasterPassword {
    /// What was typed to open a vault, or for anything else that checks its
    /// master password. Text that isn't whole is a wrong password: nothing
    /// is cut or replaced to try it. Nothing else is refused, a character
    /// this app doesn't know included: it's normalized and tried.
    pub fn for_opening(typed: &[u8]) -> Result<MasterPassword> {
        take(typed).map_err(|why| match why {
            CantTake::NotText => FileError::WrongPassword {
                unknown_character: false,
            },
            CantTake::NoMemory => FileError::NoMemory,
        })
    }

    /// In NFC, for the KDF alone (`keys::stretched`).
    pub(super) fn nfc(&self) -> &str {
        &self.nfc
    }

    pub(super) fn unknown_character(&self) -> bool {
        self.unknown_character
    }

    /// How many characters it has: code points in NFC.
    fn characters(&self) -> usize {
        self.nfc.chars().count()
    }
}

impl NewMasterPassword {
    /// What was typed to set a master password. Checked for broken text,
    /// then unassigned characters, then length, then strength, and only the
    /// first problem is said.
    pub fn for_setting(typed: &[u8]) -> std::result::Result<NewMasterPassword, CantSet> {
        let password = take(typed).map_err(|why| match why {
            CantTake::NotText => CantSet::NotText,
            CantTake::NoMemory => CantSet::NoMemory,
        })?;
        if password.unknown_character {
            return Err(CantSet::Unassigned);
        }
        if password.characters() < FEWEST {
            return Err(CantSet::TooShort);
        }
        if health::strength(&password.nfc, &[]) < STRONG {
            return Err(CantSet::NotStrong);
        }
        Ok(NewMasterPassword(password))
    }

    /// The password itself, for the KDF.
    pub(super) fn password(&self) -> &MasterPassword {
        &self.0
    }

    /// Whether `again` is the same password, typed a second time: the same
    /// in NFC, so "é" typed either way is the same.
    pub fn is_typed_again(&self, again: &[u8]) -> bool {
        take(again).is_ok_and(|again| again.nfc == self.0.nfc)
    }
}

impl fmt::Debug for MasterPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("MasterPassword(..)")
    }
}

impl fmt::Debug for NewMasterPassword {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("NewMasterPassword(..)")
    }
}

/// Why what was typed can't be a master password at all.
enum CantTake {
    NotText,
    NoMemory,
}

/// The one function that makes a `MasterPassword`, from what was typed.
fn take(typed: &[u8]) -> std::result::Result<MasterPassword, CantTake> {
    let text = std::str::from_utf8(typed).map_err(|_| CantTake::NotText)?;
    if text.contains(['\0', '\u{fffd}']) {
        return Err(CantTake::NotText);
    }
    let mut room = Room::for_nfc_of(text).ok_or(CantTake::NoMemory)?;
    ComposingNormalizerBorrowed::new_nfc()
        .normalize_to(text, &mut room)
        .map_err(|_| CantTake::NoMemory)?;
    Ok(MasterPassword {
        nfc: room.0,
        unknown_character: text.chars().any(is_unassigned),
    })
}

/// Whether Unicode has no character here, as of the version of its data
/// PassBundle has. That includes noncharacters, which never get one, and not
/// private-use code points, which are assigned.
fn is_unassigned(c: char) -> bool {
    CodePointMapData::<GeneralCategory>::new().get(c) == GeneralCategory::Unassigned
}

/// Where the password is written as it's normalized. It has room from the
/// start for the most NFC can make, and refuses more rather than move to a
/// larger buffer, which would leave a copy in the old one.
struct Room(Zeroizing<String>);

impl Room {
    fn for_nfc_of(text: &str) -> Option<Room> {
        let mut room = Zeroizing::new(String::new());
        room.try_reserve_exact(text.len().checked_mul(MOST_LONGER)?)
            .ok()?;
        Some(Room(room))
    }
}

impl Write for Room {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > self.0.capacity() - self.0.len() {
            return Err(fmt::Error);
        }
        self.0.push_str(text);
        Ok(())
    }
}

#[cfg(test)]
mod tests;
