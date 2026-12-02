//! The master key, the login hash, and the stretched key, from the master
//! password and the server's prelogin answer (docs/core.md, "Keys from the
//! master password"). KDF settings are checked against bounds first.
//!
//! Every Argon2id in the core is `argon2id`, here: an account's, a PIN's
//! (pin.rs), a password-protected export's (export.rs), and a local
//! vault's (local/keys.rs). Its memory is reserved first by a call that can
//! fail, and wiped before it's freed (local/memory.rs; DESIGN.md in the meta
//! repo, "Argon2id's memory").

use argon2::{Algorithm, Argon2, Block, Params, Version};
use base64::{engine::general_purpose::STANDARD, Engine};
use hkdf::Hkdf;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use crate::crypto::SymmetricKey;
use crate::error::{Error, Result};
use crate::local::memory::Memory;

/// The server's answer to `POST /identity/accounts/prelogin`.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Prelogin {
    pub kdf: u8,
    pub kdf_iterations: u32,
    pub kdf_memory: Option<u32>,
    pub kdf_parallelism: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kdf {
    Pbkdf2 {
        iterations: u32,
    },
    Argon2id {
        iterations: u32,
        memory_mib: u32,
        parallelism: u32,
    },
}

impl Prelogin {
    /// What a server's prelogin would say for these settings: for signing in
    /// right after making an account, with the settings it was made with.
    pub fn of(kdf: &Kdf) -> Prelogin {
        match *kdf {
            Kdf::Pbkdf2 { iterations } => Prelogin {
                kdf: 0,
                kdf_iterations: iterations,
                kdf_memory: None,
                kdf_parallelism: None,
            },
            Kdf::Argon2id {
                iterations,
                memory_mib,
                parallelism,
            } => Prelogin {
                kdf: 1,
                kdf_iterations: iterations,
                kdf_memory: Some(memory_mib),
                kdf_parallelism: Some(parallelism),
            },
        }
    }
}

impl Kdf {
    /// Checks the settings against docs/core.md's bounds: a hacked server could
    /// otherwise ask for weak ones and capture an easy-to-crack login hash.
    pub fn from_prelogin(p: &Prelogin) -> Result<Kdf> {
        match p.kdf {
            0 => match p.kdf_iterations {
                i if i < 600_000 => Err(Error::WeakKdf("PBKDF2 needs at least 600,000 iterations")),
                i if i > 2_000_000 => {
                    Err(Error::WeakKdf("PBKDF2 allows at most 2,000,000 iterations"))
                }
                iterations => Ok(Kdf::Pbkdf2 { iterations }),
            },
            1 => {
                let memory_mib = p.kdf_memory.unwrap_or(0);
                let parallelism = p.kdf_parallelism.unwrap_or(0);
                let iterations = p.kdf_iterations;
                if !(16..=1024).contains(&memory_mib) {
                    Err(Error::WeakKdf("Argon2id needs 16 to 1,024 MiB of memory"))
                } else if !(2..=10).contains(&iterations) {
                    Err(Error::WeakKdf("Argon2id needs 2 to 10 iterations"))
                } else if !(1..=16).contains(&parallelism) {
                    Err(Error::WeakKdf("Argon2id needs a parallelism of 1 to 16"))
                } else {
                    Ok(Kdf::Argon2id {
                        iterations,
                        memory_mib,
                        parallelism,
                    })
                }
            }
            _ => Err(Error::NewerApp),
        }
    }
}

/// The email as the salt: trimmed and lowercased.
pub fn normalize_email(email: &str) -> String {
    email.trim().to_lowercase()
}

/// Argon2id's memory for these settings, all of it, reserved by a call that
/// can fail: `NoMemory` when this device doesn't have it free, where
/// argon2's own call would stop the app. Wiped before it's freed.
pub(crate) fn reserve(params: &Params) -> Result<Memory> {
    Memory::reserve(params.block_count()).map_err(|_| Error::NoMemory)
}

/// Argon2id, version 0x13, 32 bytes, in memory the caller reserved
/// (`reserve`, or a local vault's own): the core's only call to argon2. What
/// it's given is used as it is: the caller makes the salt.
pub(crate) fn argon2id(
    password: &[u8],
    salt: &[u8],
    params: Params,
    memory: &mut [Block],
) -> std::result::Result<Zeroizing<[u8; 32]>, argon2::Error> {
    let mut out = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into_with_memory(password, salt, &mut *out, memory)?;
    Ok(out)
}

/// The 32-byte master key. Never stored, never sent.
pub struct MasterKey(Zeroizing<[u8; 32]>);

impl MasterKey {
    pub fn derive(password: &str, email: &str, kdf: &Kdf) -> Result<MasterKey> {
        let salt = normalize_email(email);
        MasterKey::derive_salted(password, salt.as_bytes(), kdf)
    }

    /// The KDF's 32 bytes for a password and a salt as given: PBKDF2-SHA256
    /// over the salt, or Argon2id over the salt's SHA-256, as for the
    /// master key (whose salt is the email, trimmed and lowercased).
    /// Argon2id's memory is reserved first: `NoMemory` if this device
    /// doesn't have it, before the password is used.
    pub(crate) fn derive_salted(password: &str, salt: &[u8], kdf: &Kdf) -> Result<MasterKey> {
        let mut out = Zeroizing::new([0u8; 32]);
        match *kdf {
            Kdf::Pbkdf2 { iterations } => {
                pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut *out);
            }
            Kdf::Argon2id {
                iterations,
                memory_mib,
                parallelism,
            } => {
                let params = Params::new(memory_mib * 1024, iterations, parallelism, Some(32))
                    .map_err(|_| Error::WeakKdf("Argon2id settings it can't use"))?;
                let mut memory = reserve(&params)?;
                out = MasterKey::derive_salted_in(password, salt, params, memory.blocks())?.0;
            }
        }
        Ok(MasterKey(out))
    }

    /// `derive_salted`'s Argon2id, in memory the caller reserved: a local
    /// vault's own (local/keys.rs), or `derive_salted`'s.
    pub(crate) fn derive_salted_in(
        password: &str,
        salt: &[u8],
        params: Params,
        memory: &mut [Block],
    ) -> Result<MasterKey> {
        argon2id(password.as_bytes(), &Sha256::digest(salt), params, memory)
            .map(MasterKey)
            .map_err(|_| Error::WeakKdf("Argon2id settings it can't use"))
    }

    /// What signing in sends instead of the password: PBKDF2-SHA256 of the
    /// master key, salted with the password, one iteration, in base64.
    pub fn login_hash(&self, password: &str) -> String {
        let mut out = Zeroizing::new([0u8; 32]);
        pbkdf2::pbkdf2_hmac::<Sha256>(&*self.0, password.as_bytes(), 1, &mut *out);
        STANDARD.encode(*out)
    }

    /// HKDF-Expand-SHA256 with info "enc", then "mac": the key that opens the user key.
    pub fn stretch(&self) -> SymmetricKey {
        let hkdf = Hkdf::<Sha256>::from_prk(&*self.0).expect("a 32-byte PRK is long enough");
        let mut enc = [0u8; 32];
        let mut mac = [0u8; 32];
        hkdf.expand(b"enc", &mut enc)
            .expect("32 bytes is a valid length");
        hkdf.expand(b"mac", &mut mac)
            .expect("32 bytes is a valid length");
        let key = SymmetricKey::from_parts(enc, mac);
        zeroize::Zeroize::zeroize(&mut enc);
        zeroize::Zeroize::zeroize(&mut mac);
        key
    }

    #[cfg(test)]
    pub(crate) fn bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::memory;

    /// `derive_salted` as it was before it reserved its memory (as of
    /// passbundle-apps 129): argon2's own call, which takes the memory
    /// itself and frees it as it is.
    fn as_it_was(password: &str, salt: &[u8], kdf: &Kdf) -> Result<[u8; 32]> {
        let mut out = Zeroizing::new([0u8; 32]);
        match *kdf {
            Kdf::Pbkdf2 { iterations } => {
                pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut *out);
            }
            Kdf::Argon2id {
                iterations,
                memory_mib,
                parallelism,
            } => {
                let params = Params::new(memory_mib * 1024, iterations, parallelism, Some(32))
                    .map_err(|_| Error::WeakKdf("Argon2id settings it can't use"))?;
                Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
                    .hash_password_into(password.as_bytes(), &Sha256::digest(salt), &mut *out)
                    .map_err(|_| Error::WeakKdf("Argon2id settings it can't use"))?;
            }
        }
        Ok(*out)
    }

    /// SplitMix64: the same numbers every time, for the same seed.
    struct Numbers(u64);

    impl Numbers {
        fn next(&mut self) -> u64 {
            self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = self.0;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            z ^ (z >> 31)
        }

        fn below(&mut self, most: u64) -> u64 {
            self.next() % most
        }

        fn bytes(&mut self, length: usize) -> Vec<u8> {
            (0..length).map(|_| self.next() as u8).collect()
        }
    }

    const PASSWORDS: &[&str] = &[
        "",
        "a",
        "correct horse battery staple",
        "  spaces around  ",
        "p\u{e4}ssw\u{f6}rd \u{1f511}",
        "e\u{301}",
        "\0zero",
        "Ana.Lopez@Example.test",
    ];

    #[test]
    fn an_accounts_keys_are_the_same_as_before_for_any_password_salt_and_settings() {
        let mut numbers = Numbers(0x4152_474f);
        let long = "7".repeat(1000);
        // The bounds' corners, and between them, up to 64 MiB (more memory
        // takes too long here).
        let settings: &[(u32, u32, u32)] = &[
            (16, 2, 1),
            (16, 2, 16),
            (16, 10, 1),
            (16, 3, 3),
            (17, 2, 5),
            (19, 2, 1),
            (24, 4, 7),
            (32, 6, 4),
            (64, 3, 4),
            (64, 2, 16),
        ];
        let mut compared = 0;
        for (n, &(memory_mib, iterations, parallelism)) in settings.iter().enumerate() {
            let kdf = Kdf::Argon2id {
                iterations,
                memory_mib,
                parallelism,
            };
            // Two passwords and two salts for each, so every password and
            // every kind of salt comes up.
            for k in 0..2 {
                let password = match (n + k) % (PASSWORDS.len() + 1) {
                    i if i == PASSWORDS.len() => long.as_str(),
                    i => PASSWORDS[i],
                };
                let salt = match (2 * n + k) % 4 {
                    0 => b"ana@example.test".to_vec(),
                    1 => Vec::new(),
                    2 => numbers.bytes(16),
                    _ => {
                        let length = 1 + numbers.below(200) as usize;
                        numbers.bytes(length)
                    }
                };
                let new = MasterKey::derive_salted(password, &salt, &kdf).unwrap();
                assert_eq!(
                    new.bytes(),
                    &as_it_was(password, &salt, &kdf).unwrap(),
                    "{kdf:?}, {password:?}, {salt:?}"
                );
                // And a local vault's way, in memory it reserved itself.
                let params =
                    Params::new(memory_mib * 1024, iterations, parallelism, Some(32)).unwrap();
                let mut memory = reserve(&params).unwrap();
                let local =
                    MasterKey::derive_salted_in(password, &salt, params, memory.blocks()).unwrap();
                assert_eq!(local.bytes(), new.bytes());
                compared += 1;
            }
        }
        // PBKDF2 doesn't change, and still goes its own way.
        for password in PASSWORDS {
            let kdf = Kdf::Pbkdf2 { iterations: 5_000 };
            let new = MasterKey::derive_salted(password, b"ana@example.test", &kdf).unwrap();
            assert_eq!(
                new.bytes(),
                &as_it_was(password, b"ana@example.test", &kdf).unwrap()
            );
            compared += 1;
        }
        assert_eq!(compared, 2 * settings.len() + PASSWORDS.len());
    }

    /// The one Argon2id against argon2's own call, over far more settings
    /// than any account has: small memory, so each takes microseconds.
    #[test]
    fn the_one_argon2id_is_argon2s_own_over_many_settings() {
        let mut numbers = Numbers(0x4f4e_4521);
        for case in 0..400 {
            let parallelism = 1 + numbers.below(16) as u32;
            let memory_kib = 8 * parallelism + numbers.below(256) as u32;
            let iterations = 1 + numbers.below(10) as u32;
            let params = Params::new(memory_kib, iterations, parallelism, Some(32)).unwrap();
            let length = numbers.below(80) as usize;
            let password = numbers.bytes(length);
            let length = 8 + numbers.below(64) as usize;
            let salt = numbers.bytes(length);
            let mut theirs = [0u8; 32];
            Argon2::new(Algorithm::Argon2id, Version::V0x13, params.clone())
                .hash_password_into(&password, &salt, &mut theirs)
                .unwrap();
            let mut memory = reserve(&params).unwrap();
            let ours = argon2id(&password, &salt, params, memory.blocks()).unwrap();
            assert_eq!(*ours, theirs, "case {case}");
        }
    }

    #[test]
    fn without_the_memory_argon2id_says_so_before_the_password_is_used() {
        let argon2id = Kdf::Argon2id {
            iterations: 2,
            memory_mib: 16,
            parallelism: 1,
        };
        let pbkdf2 = Kdf::Pbkdf2 { iterations: 5_000 };
        memory::without(|| {
            for password in ["the right one", "a wrong one"] {
                assert_eq!(
                    MasterKey::derive(password, "ana@example.test", &argon2id).err(),
                    Some(Error::NoMemory)
                );
            }
            // PBKDF2 takes no memory to speak of: nothing to reserve.
            assert!(MasterKey::derive("the right one", "ana@example.test", &pbkdf2).is_ok());
            // Settings argon2 can't use are still refused first.
            let unusable = Kdf::Argon2id {
                iterations: 0,
                memory_mib: 16,
                parallelism: 1,
            };
            assert!(matches!(
                MasterKey::derive("x", "ana@example.test", &unusable).err(),
                Some(Error::WeakKdf(_))
            ));
        });
        // With the memory, it's there again.
        assert!(MasterKey::derive("the right one", "ana@example.test", &argon2id).is_ok());
    }
}
