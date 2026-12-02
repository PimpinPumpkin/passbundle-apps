//! The file's header ("The file"): one flat JSON object with exactly these
//! fields. Anyone with the file can read it, and change it, so each part is
//! checked as it's written before any of it is used.

use base64::{engine::general_purpose::STANDARD, Engine};

use super::keys::{Settings, ARGON2ID};
use super::{is_encrypted_length, json, FileError, Result, MOST_BODY, MOST_FILES};
use crate::crypto::EncString;

/// A wrapped user key's ciphertext: 64 bytes, padded to the next block.
const WRAPPED_KEY: usize = 80;

/// What a header says, all of it within what version 1 takes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Header {
    pub(super) vault_id: String,
    pub(super) saved: u64,
    pub(super) settings: Settings,
    pub(super) salt: [u8; 16],
    /// The user key under the stretched master key: always type 2.
    pub(super) key: EncString,
    pub(super) body_length: u64,
    pub(super) body_sha256: [u8; 32],
    pub(super) files_length: u64,
}

/// The header's fields as they're written, each there once.
#[derive(Default)]
struct Written<'a> {
    vault_id: Option<&'a str>,
    saved: Option<&'a str>,
    kdf: Option<&'a str>,
    kdf_iterations: Option<&'a str>,
    kdf_memory: Option<&'a str>,
    kdf_parallelism: Option<&'a str>,
    salt: Option<&'a str>,
    key: Option<&'a str>,
    body_length: Option<&'a str>,
    body_sha256: Option<&'a str>,
    files_length: Option<&'a str>,
}

impl<'a> Written<'a> {
    /// Where the field of this name goes, or None if version 1 has none.
    fn field(&mut self, name: &str) -> Option<&mut Option<&'a str>> {
        Some(match name {
            "vaultId" => &mut self.vault_id,
            "saved" => &mut self.saved,
            "kdf" => &mut self.kdf,
            "kdfIterations" => &mut self.kdf_iterations,
            "kdfMemory" => &mut self.kdf_memory,
            "kdfParallelism" => &mut self.kdf_parallelism,
            "salt" => &mut self.salt,
            "key" => &mut self.key,
            "bodyLength" => &mut self.body_length,
            "bodySha256" => &mut self.body_sha256,
            "filesLength" => &mut self.files_length,
            _ => return None,
        })
    }
}

impl Header {
    /// Step 5 of opening one: every field once and no others, then how each
    /// number is written, then the KDF's bounds, then the two lengths'
    /// limits, then the rest of each value's range and form.
    pub(super) fn parse(header: &[u8]) -> Result<Header> {
        let text = std::str::from_utf8(header).map_err(|_| FileError::Damaged)?;
        let mut written = Written::default();
        let mut unknown = false;
        let mut twice = false;
        // All of it is read, so a header that isn't JSON is damaged
        // whatever else it has, and a field it doesn't know comes before
        // one given twice.
        let is_object = json::each_field(text, |name, value| {
            match written.field(name) {
                Some(field) => twice |= field.replace(value).is_some(),
                None => unknown = true,
            }
            true
        });
        if !is_object {
            return Err(FileError::Damaged);
        }
        if unknown {
            return Err(FileError::NewerApp);
        }
        if twice {
            return Err(FileError::Damaged);
        }
        let missing = FileError::Damaged;
        let vault_id = written.vault_id.ok_or(missing)?;
        let salt = written.salt.ok_or(missing)?;
        let key = written.key.ok_or(missing)?;
        let body_sha256 = written.body_sha256.ok_or(missing)?;
        // Every number's form, before any number's range.
        let number = |text: Option<&str>| text.and_then(json::number).ok_or(FileError::Damaged);
        let saved = number(written.saved)?;
        let kdf = number(written.kdf)?;
        let iterations = number(written.kdf_iterations)?;
        let memory_mib = number(written.kdf_memory)?;
        let parallelism = number(written.kdf_parallelism)?;
        let body_length = number(written.body_length)?;
        let files_length = number(written.files_length)?;

        let settings = Settings::checked(kdf, iterations, memory_mib, parallelism)?;
        if body_length > MOST_BODY || files_length > MOST_FILES {
            return Err(FileError::TooLarge);
        }
        if saved == 0 || !is_encrypted_length(body_length) {
            return Err(FileError::Damaged);
        }
        Ok(Header {
            vault_id: json::string(vault_id)
                .filter(|id| is_vault_id(id))
                .ok_or(FileError::Damaged)?,
            saved,
            settings,
            salt: binary(salt)?,
            key: wrapped_key(key)?,
            body_length,
            body_sha256: binary(body_sha256)?,
            files_length,
        })
    }

    /// The header as it's written: its fields in the design's order.
    /// Nothing in it needs escaping.
    pub(super) fn text(&self) -> String {
        format!(
            concat!(
                r#"{{"vaultId":"{}","saved":{},"kdf":{},"kdfIterations":{},"#,
                r#""kdfMemory":{},"kdfParallelism":{},"salt":"{}","key":"{}","#,
                r#""bodyLength":{},"bodySha256":"{}","filesLength":{}}}"#
            ),
            self.vault_id,
            self.saved,
            ARGON2ID,
            self.settings.iterations(),
            self.settings.memory_mib(),
            self.settings.parallelism(),
            STANDARD.encode(self.salt),
            self.key,
            self.body_length,
            STANDARD.encode(self.body_sha256),
            self.files_length,
        )
    }

    /// The vault's id: the same for every copy of it. It's the file's own
    /// word for it until the header's MAC is checked, and never this
    /// device's id for the vault.
    pub fn vault_id(&self) -> &str {
        &self.vault_id
    }

    /// How many times the vault has been saved.
    pub fn saved(&self) -> u64 {
        self.saved
    }

    pub fn settings(&self) -> Settings {
        self.settings
    }

    /// The wrapped user key, as it's written.
    pub fn key(&self) -> String {
        self.key.to_string()
    }
}

/// A UUID, the one way it's written: lowercase, with its dashes.
fn is_vault_id(id: &str) -> bool {
    id.len() == 36
        && id.bytes().enumerate().all(|(at, byte)| match at {
            8 | 13 | 18 | 23 => byte == b'-',
            _ => matches!(byte, b'0'..=b'9' | b'a'..=b'f'),
        })
}

/// A JSON string of exactly `N` bytes in base64, padded, with nothing
/// between or after them (the base64 crate refuses any other way to write
/// the same bytes).
fn binary<const N: usize>(text: &str) -> Result<[u8; N]> {
    json::string(text)
        .and_then(|text| STANDARD.decode(text).ok())
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or(FileError::Damaged)
}

/// A JSON string that's a type 2 string, as long as one that holds a 64-byte
/// key.
fn wrapped_key(text: &str) -> Result<EncString> {
    json::string(text)
        .and_then(|text| EncString::parse(&text).ok())
        .filter(|key| matches!(key, EncString::Aes { data, .. } if data.len() == WRAPPED_KEY))
        .ok_or(FileError::Damaged)
}
