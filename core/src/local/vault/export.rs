//! Exporting a local vault (the meta repo's DESIGN.md, "A local vault in the
//! core (piece 4)", "The rest"; "What works and what doesn't"): the
//! account's three files (export.rs), after the master password itself, in
//! NFC, good for one export within `EXPORT_CONFIRMATION_LASTS`, as an
//! account's (app/transfer.rs). A password-protected one is under the
//! vault's own KDF settings: Argon2id, with its header's memory, passes, and
//! lanes, which the web vault opens. Its own password stays as typed, as
//! that format has it.

use std::path::Path;
use std::time::Instant;

use super::{LocalError, LocalVault};
use crate::app::{Exported, CONFIRM_FIRST, EXPORT_CONFIRMATION_LASTS};
use crate::error::Error;
use crate::export::{self, Format};
use crate::kdf::Kdf;

impl LocalVault {
    /// The master password, given to export: checked as opening checks it
    /// (`check_master_password`, in NFC), never a PIN or biometrics. Good
    /// for one export (`export_to`) within `EXPORT_CONFIRMATION_LASTS`.
    pub fn confirm_export(&mut self, typed: &[u8]) -> Result<(), LocalError> {
        if let Some(open) = self.open.as_mut() {
            open.export_confirmed = None;
        }
        self.check_master_password(typed)?;
        self.open
            .as_mut()
            .ok_or(LocalError::Locked)?
            .export_confirmed = Some(Instant::now());
        Ok(())
    }

    /// Makes the export and writes it at `path`, once the master password
    /// was given just now (`confirm_export`), which this uses up. A
    /// password-protected one is under `file_password`, with the vault's own
    /// KDF settings.
    pub fn export_to(
        &mut self,
        format: Format,
        path: &Path,
        file_password: Option<&str>,
    ) -> Result<Exported, LocalError> {
        let open = self.open.as_mut().ok_or(LocalError::Locked)?;
        let confirmed = open
            .export_confirmed
            .take()
            .is_some_and(|at| at.elapsed() < EXPORT_CONFIRMATION_LASTS);
        if !confirmed {
            return Err(LocalError::Core(CONFIRM_FIRST));
        }
        let vault = &open.vault;
        let made = match format {
            Format::Json => export::json(vault),
            Format::Csv => export::csv(vault),
            Format::PasswordProtected => (|| {
                let password = file_password
                    .filter(|p| !p.is_empty())
                    .ok_or(Error::Refused(
                        "a password-protected export needs a file password",
                    ))?;
                let settings = open.kept.vault().settings();
                let kdf = Kdf::Argon2id {
                    iterations: settings.iterations(),
                    memory_mib: settings.memory_mib(),
                    parallelism: settings.parallelism(),
                };
                let plain = export::json(vault)?;
                Ok(export::Made {
                    text: export::protect(&plain.text, password, &kdf)?,
                    items: plain.items,
                    left_out: plain.left_out,
                })
            })(),
        }
        .map_err(LocalError::Core)?;
        export::write(path, &made.text).map_err(LocalError::Core)?;
        Ok(Exported {
            items: made.items,
            left_out: made.left_out,
        })
    }
}
