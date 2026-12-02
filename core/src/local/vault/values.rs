//! A local vault's values (the meta repo's DESIGN.md, "A local vault in the
//! core (piece 4)", "The rest"): an item's values for copying, its codes
//! (Premium's, choice 9), the generator, and what's selected in a secret
//! field, each as an account's (`App::value`, `App::copy`, `App::generate`,
//! `App::keep_typed`), with the code they share.

use zeroize::Zeroizing;

use super::{LocalError, LocalVault};
use crate::app::{copies_plain, item_value, keep_in_history, NOTHING_SELECTED};
use crate::clipboard;
use crate::error::Error;
use crate::generator;
use crate::local::Choice;

/// What `value` and `copy` take, with no id, for the generator's last value.
const GENERATED: &str = "generated";

impl LocalVault {
    /// One of an item's values, as `App::value` gives it: "username",
    /// "password", "totp" (the current code), "notes", "field:<index>",
    /// "fieldCode:<index>", or a card's or an identity's; with no id,
    /// "generated" is the generator's last value. Anything but the username
    /// only where the item's secrets may be used (`may_use`).
    pub fn value(&self, id: &str, what: &str) -> Result<Zeroizing<String>, LocalError> {
        let open = self.unlocked()?;
        if id.is_empty() && what == GENERATED {
            return open
                .generated
                .as_ref()
                .map(|g| Zeroizing::new(g.as_str().to_owned()))
                .ok_or(LocalError::Core(Error::Damaged("nothing to copy")));
        }
        let item = open.vault.item(id).ok_or(LocalError::NoSuchItem)?;
        item_value(&open.vault, item, what, self.may_use(item)).map_err(LocalError::Core)
    }

    /// Copies one of an item's values (`value`), as `App::copy` does: its
    /// username and plain details as text, anything else as a secret,
    /// cleared after 30 seconds.
    pub fn copy(&self, id: &str, what: &str) -> Result<(), LocalError> {
        let value = self.value(id, what)?;
        let plain = !id.is_empty()
            && self
                .unlocked()?
                .vault
                .item(id)
                .is_some_and(|item| copies_plain(item, what));
        let copied = if plain {
            clipboard::copy_text(&value)
        } else {
            clipboard::copy_secret(&value, clipboard::CLEAR_AFTER)
        };
        copied.map_err(LocalError::Core)
    }

    /// The generator's last choices for this vault (`Choice::Generator`);
    /// the defaults until the person makes one. No organization's policy.
    pub fn generator_options(&self) -> generator::Options {
        self.local
            .read_choice(&self.id, Choice::Generator)
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// A new password or passphrase, as `App::generate` makes it, from
    /// these choices, which become this vault's next ones. While it's
    /// unlocked, it's the generator's last value too.
    pub fn generate(
        &mut self,
        options: &generator::Options,
    ) -> Result<(Zeroizing<String>, generator::Options), LocalError> {
        let made = generator::generate(options).map_err(LocalError::Core)?;
        let text = serde_json::to_string_pretty(options).expect("options always serialize");
        self.local
            .write_choice(&self.id, Choice::Generator, &text)?;
        if let Some(open) = self.open.as_mut() {
            open.generated = Some(Zeroizing::new(made.as_str().to_owned()));
        }
        Ok((made, options.clone()))
    }

    /// Takes what the generator shows as its last value, and puts it in its
    /// history, as `App::keep_generated` does. Only while unlocked.
    pub fn keep_generated(&mut self, shown: &str) -> Result<(), LocalError> {
        let open = self.open.as_mut().ok_or(LocalError::Locked)?;
        open.generated = Some(Zeroizing::new(shown.to_owned()));
        keep_in_history(&mut open.generator_history, shown);
        Ok(())
    }

    /// The generator's history, newest first, with when: since the vault
    /// was opened, in memory only.
    pub fn generator_history(&self) -> Result<&[(Zeroizing<String>, u64)], LocalError> {
        Ok(&self.unlocked()?.generator_history)
    }

    /// Forgets the generator's history now.
    pub fn clear_generator_history(&mut self) {
        if let Some(open) = self.open.as_mut() {
            open.generator_history.clear();
        }
    }

    /// Keeps what the person selected in a secret field they showed, for a
    /// phone's own copying to take (`take_typed`), as `App::keep_typed`:
    /// locked too, and never in the generator's history.
    pub fn keep_typed(&mut self, selected: &str) -> Result<(), LocalError> {
        self.typed = None;
        if selected.is_empty() {
            return Err(LocalError::Core(Error::Refused(NOTHING_SELECTED)));
        }
        self.typed = Some(Zeroizing::new(selected.to_owned()));
        Ok(())
    }

    /// What `keep_typed` kept, once.
    pub fn take_typed(&mut self) -> Result<Zeroizing<String>, LocalError> {
        self.typed
            .take()
            .ok_or(LocalError::Core(Error::Refused(NOTHING_SELECTED)))
    }

    /// Copies what the person selected in a secret field they showed, as a
    /// secret, and wipes it, as `App::copy_typed`.
    pub fn copy_typed(&mut self, selected: &str) -> Result<(), LocalError> {
        self.keep_typed(selected)?;
        let typed = self.take_typed()?;
        clipboard::copy_secret(&typed, clipboard::CLEAR_AFTER).map_err(LocalError::Core)
    }
}
