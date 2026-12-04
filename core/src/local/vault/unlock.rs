//! A local vault's PIN and biometric keys, and "Checking it's remembered"
//! (the meta repo's DESIGN.md, "PIN and biometrics (piece 8)"; docs/core.md,
//! "PIN and biometrics for a local vault").
//!
//! The PIN is an account's (`crate::pin`, unchanged): its record made for
//! `local` where an account has its server, the vault's id where an account
//! has its id there, and this device's id for the vault (its folder's 32 hex
//! digits), sealed to the device for that id, and kept in the vault's folder
//! (`pin.json`) with the vault id it was made for. Biometric keys are kept
//! where an account's are, under the same id (accounts.rs). A key from
//! either that the vault's header doesn't take asks for the master password,
//! and nothing is removed until the master password has opened the vault
//! with another user key than theirs, so a changed file alone turns neither
//! off.

use std::time::SystemTime;

use rand::RngCore;
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

use super::{LocalError, LocalVault};
use crate::app::PinStatus;
use crate::crypto::SymmetricKey;
use crate::error::Error;
use crate::local::{Choice, FileError, Remembered};
use crate::pin::{self, For, Kept as KeptPin, Opened, Record, MAX_WRONG_TRIES};
use crate::secrets::SecretStore;

/// Where an account's PIN has its server's address (always `http://` or
/// `https://`), a local vault's has this.
pub const SERVER: &str = "local";

/// What a PIN unlock is called, in "Unlocking with a PIN doesn't open ...".
pub const A_PIN: &str = "a PIN";

/// Where the device can't seal a PIN: the account's words.
const CANT_SEAL: Error = Error::Refused("this device can't keep a PIN safely");

/// A key's SHA-256, to tell later whether it was the vault's user key
/// without keeping the key.
fn fingerprint(key: &SymmetricKey) -> Zeroizing<[u8; 32]> {
    Zeroizing::new(Sha256::digest(&*key.to_bytes()).into())
}

impl LocalVault {
    /// Its PIN's file, if it has one this version reads, made for a vault.
    fn kept_pin(&self) -> Option<KeptPin> {
        self.local
            .read_choice(&self.id, Choice::Pin)
            .and_then(|text| KeptPin::parse(&text))
            .filter(|kept| kept.vault_id().is_some())
    }

    /// Removes its PIN, if it has one. Turning it off in Settings, 5 wrong
    /// tries, a seal that no longer opens, and a new master password.
    pub fn remove_pin(&self) -> Result<(), LocalError> {
        self.local
            .remove_choice(&self.id, Choice::Pin)
            .map_err(LocalError::from)
    }

    /// Whether it can unlock with a PIN on this device: `Unsupported` where
    /// the device can't seal one (Linux, a Mac without a Secure Enclave),
    /// else on or off. No organization's policy reaches it.
    pub fn pin_status(&self, secrets: &dyn SecretStore) -> PinStatus {
        if !secrets.seals_to_device() {
            PinStatus::Unsupported
        } else if self.kept_pin().is_some() {
            PinStatus::On
        } else {
            PinStatus::Off
        }
    }

    /// Whether a PIN opened it, until it locks or opens another way.
    /// Biometrics can't be turned on then (`user_key_for_biometric`).
    pub fn opened_with_pin(&self) -> bool {
        self.opened_with_pin
    }

    /// Sets its PIN, while it's open: the master password first, in NFC,
    /// checked against the vault here whatever opened it; then the user
    /// key wrapped under a key from the PIN, as typed, for this vault and
    /// this device's id for it, sealed to the device, and kept with the vault
    /// id and the header's `key` it was made for, and a count of zero. One
    /// set before is replaced.
    pub fn set_pin(
        &mut self,
        secrets: &dyn SecretStore,
        typed: &[u8],
        pin: &str,
    ) -> Result<(), LocalError> {
        let mut salt = [0u8; 16];
        let mut iv = [0u8; 16];
        rand::thread_rng().fill_bytes(&mut salt);
        rand::thread_rng().fill_bytes(&mut iv);
        self.set_pin_with(secrets, typed, pin, salt, iv)
    }

    /// `set_pin`, with a given salt and IV: for the vectors.
    pub(crate) fn set_pin_with(
        &mut self,
        secrets: &dyn SecretStore,
        typed: &[u8],
        pin: &str,
        salt: [u8; 16],
        iv: [u8; 16],
    ) -> Result<(), LocalError> {
        self.unlocked()?;
        if !secrets.seals_to_device() {
            return Err(LocalError::Core(CANT_SEAL));
        }
        pin::check(pin).map_err(LocalError::Core)?;
        self.check_master_password(typed)?;
        let keys = self.unlocked()?.kept.vault();
        let whom = For {
            server: SERVER,
            user_id: keys.vault_id(),
            account: self.id.as_str(),
        };
        let record =
            Record::make_with(pin, keys.user_key(), &whom, salt, iv).map_err(LocalError::Core)?;
        let sealed = secrets
            .seal_to_device(self.id.as_str(), record.to_json().as_bytes())
            .ok_or(LocalError::Core(CANT_SEAL))?;
        let kept = KeptPin::for_vault(&keys.wrapped_key().to_string(), keys.vault_id(), &sealed);
        self.local
            .write_choice(&self.id, Choice::Pin, &kept.text())
            .map_err(LocalError::from)?;
        self.start_remembered_if_none();
        Ok(())
    }

    /// Opens it with its PIN, in the account's order (DESIGN.md in the meta
    /// repo, "PIN and biometrics (piece 8)"):
    ///
    /// 1. No PIN this version reads: `NoPin` (a file it can't read goes).
    /// 2. The vault's header, as its file says it: a `key` or vault id that
    ///    isn't the one the PIN was made for asks for the master password,
    ///    with nothing counted or removed.
    /// 3. The count, before anything is derived: at 5 the PIN goes. Then
    ///    something that can't be a PIN isn't a try.
    /// 4. The device opens the seal; one that doesn't removes the PIN.
    /// 5. Argon2id's memory, then the count written one higher before
    ///    Argon2id; a count that can't be written refuses the try.
    /// 6. A wrong PIN says how many tries are left, and the fifth removes
    ///    it. A right one writes the count back to zero, then opens the
    ///    vault with the key; a key the header doesn't take asks for the
    ///    master password, and the PIN stays.
    pub fn unlock_with_pin(
        &mut self,
        secrets: &dyn SecretStore,
        pin: &str,
    ) -> Result<(), LocalError> {
        if self.open.is_some() {
            return Ok(());
        }
        if !secrets.seals_to_device() {
            return Err(LocalError::Core(Error::NoPin));
        }
        // 1.
        let Some(mut kept) = self.kept_pin() else {
            let _ = self.remove_pin();
            return Err(LocalError::Core(Error::NoPin));
        };
        let vault_id = kept.vault_id().unwrap_or_default().to_owned();
        // 2. Not trusted yet: only compared.
        let mut whole = self.whole()?;
        let header = whole.header();
        if !kept.made_for(Some(&header.key.to_string())) || header.vault_id != vault_id {
            return Err(LocalError::UseMasterPassword { with: A_PIN });
        }
        // 3.
        if kept.wrong_tries >= MAX_WRONG_TRIES {
            let _ = self.remove_pin();
            return Err(LocalError::Core(Error::PinTurnedOff));
        }
        pin::check(pin).map_err(LocalError::Core)?;
        // 4.
        let record = kept
            .sealed()
            .and_then(|sealed| secrets.open_from_device(self.id.as_str(), &sealed))
            .and_then(|record| Record::from_json(&record).ok())
            .filter(|record| record.usable().is_ok());
        let Some(record) = record else {
            let _ = self.remove_pin();
            return Err(LocalError::Core(Error::NoPin));
        };
        // 5.
        let memory = record.memory().map_err(LocalError::Core)?;
        kept.wrong_tries += 1;
        self.local
            .write_choice(&self.id, Choice::Pin, &kept.text())
            .map_err(LocalError::from)?;
        // 6. With the vault id the PIN was made for.
        let whom = For {
            server: SERVER,
            user_id: &vault_id,
            account: self.id.as_str(),
        };
        let key = match record.open_in(pin, &whom, memory) {
            Ok(Opened::Key(key)) => key,
            Ok(Opened::WrongPin) if kept.wrong_tries >= MAX_WRONG_TRIES => {
                let _ = self.remove_pin();
                return Err(LocalError::Core(Error::PinTurnedOff));
            }
            Ok(Opened::WrongPin) => {
                return Err(LocalError::Core(Error::WrongPin {
                    left: MAX_WRONG_TRIES - kept.wrong_tries,
                }))
            }
            // A record no PIN opens.
            Err(_) => {
                let _ = self.remove_pin();
                return Err(LocalError::Core(Error::NoPin));
            }
        };
        // The right PIN: the count goes back first, so a file the key
        // doesn't open never counts toward removing it. If it can't be
        // written, it stays one higher, which only costs a try.
        kept.wrong_tries = 0;
        let _ = self.local.write_choice(&self.id, Choice::Pin, &kept.text());
        match whole.open_with_key(&key) {
            Ok((open, body)) => {
                self.opened(open, body);
                self.opened_with_pin = true;
                Ok(())
            }
            Err(FileError::Changed) => Err(LocalError::UseMasterPassword { with: A_PIN }),
            Err(why) => Err(why.into()),
        }
    }

    /// Its user key, for the device's biometric store to keep (the Mac's
    /// and Android's own code, by this device's id for the vault): None
    /// while it's locked, and in a session a PIN opened.
    /// Handing it over is turning biometrics on, so "Checking it's
    /// remembered" starts then if it has no dates yet.
    pub(crate) fn user_key_for_biometric(&self) -> Option<&SymmetricKey> {
        if self.opened_with_pin {
            return None;
        }
        let key = self.open.as_ref()?.kept.vault().user_key();
        self.start_remembered_if_none();
        Some(key)
    }

    /// Opens it with the key biometrics gave (`method`: "Windows Hello",
    /// "Touch ID", or "biometrics"), checked as after the master password.
    /// A key the header doesn't take asks for the master password, and its
    /// SHA-256 is kept in memory until the vault next opens, so the master
    /// password can tell whether it was an old one.
    pub fn unlock_with_biometric_key(
        &mut self,
        key: &SymmetricKey,
        method: &'static str,
    ) -> Result<(), LocalError> {
        if self.open.is_some() {
            return Ok(());
        }
        match self.whole()?.open_with_key(key) {
            Ok((open, body)) => {
                self.opened(open, body);
                Ok(())
            }
            Err(FileError::Changed) => {
                self.failed_key = Some(fingerprint(key));
                Err(LocalError::UseMasterPassword { with: method })
            }
            Err(why) => Err(why.into()),
        }
    }

    /// Whether the master password showed a biometric key to be out of
    /// date (`after_master_password`) or a new one was set: taken once, for
    /// `Accounts` to remove it where it's kept.
    pub fn take_stale_biometric(&mut self) -> bool {
        std::mem::take(&mut self.stale_biometric)
    }

    /// After the master password opened it, its header's MAC right under
    /// the user key it opened: a PIN made for another `key` or vault id
    /// goes, and one that wasn't has its count cleared; a biometric key
    /// that failed in this run and isn't this user key is out of date; and
    /// a check that's due is passed. `failed` is that key's hash, taken
    /// before opening let it go.
    pub(super) fn after_master_password(&mut self, failed: Option<Zeroizing<[u8; 32]>>) {
        let Some(open) = self.open.as_ref() else {
            return;
        };
        let keys = open.kept.vault();
        if let Some(failed) = failed {
            if *failed != *fingerprint(keys.user_key()) {
                self.stale_biometric = true;
            }
        }
        let header_key = keys.wrapped_key().to_string();
        let vault_id = keys.vault_id().to_owned();
        if let Some(mut kept) = self.kept_pin() {
            if !kept.made_for(Some(&header_key)) || kept.vault_id() != Some(vault_id.as_str()) {
                let _ = self.remove_pin();
            } else if kept.wrong_tries != 0 {
                kept.wrong_tries = 0;
                let _ = self.local.write_choice(&self.id, Choice::Pin, &kept.text());
            }
        }
        let _ = self.remembered_after_master_password(SystemTime::now());
    }

    /// After a new master password is in use: the PIN and the biometric key
    /// opened the old one, so both go, and the checks start again.
    pub(super) fn after_new_password(&mut self) {
        let _ = self.remove_pin();
        self.stale_biometric = true;
        let _ = self.start_remembered(SystemTime::now());
    }

    fn remembered(&self) -> Option<Remembered> {
        self.local
            .read_choice(&self.id, Choice::Remembered)
            .and_then(|text| Remembered::parse(&text))
    }

    fn keep_remembered(&self, remembered: Remembered) -> Result<(), LocalError> {
        self.local
            .write_choice(&self.id, Choice::Remembered, &remembered.text())
            .map_err(LocalError::from)
    }

    /// The checks start now: a vault made, or a new master password.
    pub(super) fn start_remembered(&self, now: SystemTime) -> Result<(), LocalError> {
        self.keep_remembered(Remembered::started(now))
    }

    /// A vault with no dates yet (restored as its own, or made before
    /// piece 8): they start as a PIN or biometrics is turned on, since the
    /// check matters only then.
    fn start_remembered_if_none(&self) {
        if self.remembered().is_none() {
            let _ = self.start_remembered(SystemTime::now());
        }
    }

    /// `after_master_password`'s part, at a given time (tests).
    pub(crate) fn remembered_after_master_password(
        &self,
        now: SystemTime,
    ) -> Result<(), LocalError> {
        match Remembered::after_master_password(self.remembered(), now) {
            Some(next) => self.keep_remembered(next),
            None => Ok(()),
        }
    }

    /// Whether "Checking it's remembered" asks for the master password now.
    /// The screens ask only where a PIN or biometrics is on.
    pub fn remembered_due(&self) -> bool {
        self.remembered_due_at(SystemTime::now())
    }

    pub fn remembered_due_at(&self, now: SystemTime) -> bool {
        self.remembered().is_some_and(|kept| kept.due(now))
    }

    /// "Not now": it asks again in a day.
    pub fn remembered_not_now(&self) -> Result<(), LocalError> {
        self.remembered_not_now_at(SystemTime::now())
    }

    pub fn remembered_not_now_at(&self, now: SystemTime) -> Result<(), LocalError> {
        match self.remembered() {
            Some(kept) => self.keep_remembered(kept.not_now(now)),
            None => Ok(()),
        }
    }
}
