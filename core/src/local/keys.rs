//! A local vault's keys ("The keys"): an account's, from a random salt where
//! an account has its email, and two more from the user key. There's no
//! cipher, KDF, or kind of encrypted string here that accounts don't have.

use std::ops::RangeInclusive;

use argon2::Params;
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use rand::{rngs::OsRng, RngCore};
use sha2::Sha256;
use uuid::Uuid;
use zeroize::Zeroizing;

use super::memory::Memory;
use super::{FileError, MasterPassword, Result};
use crate::crypto::{new_iv, SymmetricKey};
use crate::kdf::MasterKey;

/// What each key is made from the user key with.
const HEADER_KEY: &[u8] = b"keykeeper local vault header v1";
const BODY_KEY: &[u8] = b"keykeeper local vault body v1";

/// `kdf` in the header: version 1 is Argon2id only.
pub(super) const ARGON2ID: u64 = 1;

/// Argon2id's settings, always within what version 1 opens: `checked` and
/// `WRITTEN` are the only ways to have one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    iterations: u32,
    memory_mib: u32,
    parallelism: u32,
}

impl Settings {
    /// What a new vault gets.
    pub const WRITTEN: Settings = Settings {
        iterations: 6,
        memory_mib: 64,
        parallelism: 4,
    };

    pub(super) const ITERATIONS: RangeInclusive<u64> = 3..=10;
    pub(super) const MEMORY_MIB: RangeInclusive<u64> = 64..=256;
    pub(super) const PARALLELISM: RangeInclusive<u64> = 4..=16;

    /// The header's four numbers, if version 1 uses them. They're compared
    /// as the 64-bit numbers they were read as, before any is made smaller.
    pub(super) fn checked(
        kdf: u64,
        iterations: u64,
        memory_mib: u64,
        parallelism: u64,
    ) -> Result<Settings> {
        let within = |range: RangeInclusive<u64>, number: u64| {
            u32::try_from(number)
                .ok()
                .filter(|_| range.contains(&number))
                .ok_or(FileError::RefusedSettings)
        };
        if kdf != ARGON2ID {
            return Err(FileError::RefusedSettings);
        }
        Ok(Settings {
            iterations: within(Self::ITERATIONS, iterations)?,
            memory_mib: within(Self::MEMORY_MIB, memory_mib)?,
            parallelism: within(Self::PARALLELISM, parallelism)?,
        })
    }

    /// The settings a new master password gets on a vault that has these:
    /// the app's own, or these if they're stronger, which is no less on any
    /// of the three and so never weaker than the app's. The caller has
    /// opened the vault, so its header's MAC is right.
    pub(super) fn for_new_password(self) -> Settings {
        let app = Settings::WRITTEN;
        if self.iterations >= app.iterations
            && self.memory_mib >= app.memory_mib
            && self.parallelism >= app.parallelism
        {
            self
        } else {
            app
        }
    }

    pub fn iterations(&self) -> u32 {
        self.iterations
    }

    pub fn memory_mib(&self) -> u32 {
        self.memory_mib
    }

    pub fn parallelism(&self) -> u32 {
        self.parallelism
    }

    /// Settings as given, whatever they are, to check that they're refused.
    #[cfg(test)]
    pub(super) fn unchecked(iterations: u32, memory_mib: u32, parallelism: u32) -> Settings {
        Settings {
            iterations,
            memory_mib,
            parallelism,
        }
    }
}

/// The stretched master key, which opens and wraps the user key: the KDF and
/// an account's own stretch. `MasterPassword` is the only password it takes.
/// `NoMemory` if this device can't find the memory for it.
pub(super) fn stretched(
    password: &MasterPassword,
    salt: &[u8; 16],
    settings: Settings,
) -> Result<SymmetricKey> {
    // Within the bounds, so this is at most 256 MiB in KiB.
    let params = Params::new(
        settings.memory_mib * 1024,
        settings.iterations,
        settings.parallelism,
        Some(32),
    )
    .map_err(|_| FileError::RefusedSettings)?;
    let mut memory = Memory::reserve(params.block_count())?;
    MasterKey::derive_salted_in(password.nfc(), salt, params, memory.blocks())
        .map(|key| key.stretch())
        .map_err(|_| FileError::RefusedSettings)
}

/// HKDF-Expand-SHA256 with all 64 bytes of the user key as the PRK: the step
/// that makes the Mac's key for its refresh token (secrets.rs), with this
/// module's info and length. (That function is secrets.rs's own, and fixed
/// to its info and to 64 bytes.)
fn expand(user_key: &SymmetricKey, info: &[u8], okm: &mut [u8]) {
    let prk = user_key.to_bytes();
    Hkdf::<Sha256>::from_prk(&prk)
        .expect("a 64-byte PRK is long enough")
        .expand(info, okm)
        .expect("up to 64 bytes is a valid HKDF-SHA256 length");
}

/// The key for the header's MAC, from the user key.
pub(super) fn header_key(user_key: &SymmetricKey) -> Zeroizing<[u8; 32]> {
    let mut key = Zeroizing::new([0u8; 32]);
    expand(user_key, HEADER_KEY, &mut *key);
    key
}

/// The key the body is encrypted with, from the user key.
pub(super) fn body_key(user_key: &SymmetricKey) -> SymmetricKey {
    let mut key = Zeroizing::new([0u8; 64]);
    expand(user_key, BODY_KEY, &mut *key);
    SymmetricKey::from_bytes(&*key).expect("64 bytes")
}

/// The MAC of what comes before the checksum. `verify_slice` compares it in
/// constant time, as for every MAC in the core.
pub(super) fn header_mac(user_key: &SymmetricKey, signed: &[u8]) -> Hmac<Sha256> {
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&*header_key(user_key))
        .expect("HMAC takes any key length");
    mac.update(signed);
    mac
}

/// Where a vault's random values come from. Outside tests there's only
/// `Os`, so only tests can give fixed ones (`tests::Fixed`).
pub(super) trait Random {
    fn vault_id(&mut self) -> String;
    fn salt(&mut self) -> [u8; 16];
    fn user_key(&mut self) -> SymmetricKey;
    fn iv(&mut self) -> [u8; 16];
}

/// The OS's own source, as for the core's other keys and IVs.
pub(super) struct Os;

impl Random for Os {
    fn vault_id(&mut self) -> String {
        Uuid::new_v4().to_string()
    }

    fn salt(&mut self) -> [u8; 16] {
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        salt
    }

    fn user_key(&mut self) -> SymmetricKey {
        SymmetricKey::generate()
    }

    fn iv(&mut self) -> [u8; 16] {
        new_iv()
    }
}
