//! A new master password ("The master password", "Changing it"): a new salt,
//! a new user key, and every value encrypted again under it where it is.
//! Someone with an old copy and the old password can't open a later one.

use zeroize::Zeroizing;

use super::keys::{Os, Random};
use super::write::Unlocked;
use super::{json, Body, FileError, NewMasterPassword, Result};
use crate::crypto::{EncString, SymmetricKey};

impl Unlocked {
    /// The vault under a new master password: its new keys, and `body` with
    /// each value, the attachments' keys included, encrypted again with a
    /// new IV. The rest of the body is as it was, byte for byte, what this
    /// version doesn't know included. Saving the two together is the
    /// change; until then the vault is as it was. A value that doesn't open
    /// stops it, and so does a vault that can't be saved again.
    pub fn change_password(
        &self,
        body: &Body,
        password: &NewMasterPassword,
    ) -> Result<(Unlocked, Body)> {
        self.change_password_from(body, password, &mut Os)
    }

    pub(super) fn change_password_from(
        &self,
        body: &Body,
        password: &NewMasterPassword,
        random: &mut impl Random,
    ) -> Result<(Unlocked, Body)> {
        self.next_save()?;
        let new = Unlocked::keyed(
            self.vault_id().to_owned(),
            self.saved(),
            self.settings().for_new_password(),
            password,
            random,
        )?;
        let text = encrypted_again(body.text(), self.user_key(), new.user_key(), random)?;
        Ok((new, Body::new(text)?))
    }
}

/// `text` with every type 2 string opened with `old` and encrypted with
/// `new`, wherever it is, so it needs to know nothing about what it's in.
fn encrypted_again(
    text: &str,
    old: &SymmetricKey,
    new: &SymmetricKey,
    random: &mut impl Random,
) -> Result<Zeroizing<String>> {
    // Encrypted again, a string is as long as it was, so this is enough.
    let mut room = Zeroizing::new(String::new());
    room.try_reserve_exact(text.len())
        .map_err(|_| FileError::NoMemory)?;
    json::replace_strings(text, room, |says| {
        if !is_type_2(says) {
            return Ok(None);
        }
        let plain = EncString::parse(says)
            .and_then(|value| value.decrypt(old))
            .map_err(|_| FileError::ValueDoesntOpen)?;
        Ok(Some(new.encrypt_with_iv(&plain, random.iv()).to_string()))
    })
}

/// Whether a string is a type 2 string, or was one and is damaged, which
/// stops the change: its key won't be there afterward. Anything else is left
/// as it is, such as a later version's "2.0", which has no parts.
pub(super) fn is_type_2(says: &str) -> bool {
    says.starts_with("2.") && says.contains('|')
}
