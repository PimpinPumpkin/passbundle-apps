//! Exporting a local vault (vault/export.rs): only after its master
//! password, typed composed or decomposed, once for each export; each of the
//! account's formats, opened by the apps' own import; and a password-protected
//! one under the vault's own KDF settings, which opens with its own password
//! as typed and nothing else.

use std::fs;

use serde_json::Value;
use zeroize::Zeroizing;

use super::super::keys::{Os, Settings};
use super::super::*;
use super::saving::Sandbox;
use super::vault::{login, typed, NEW_COMPOSED, NEW_DECOMPOSED};
use crate::app::CONFIRM_FIRST;
use crate::export::Format;
use crate::import::{self, Read};
use crate::vault::ItemDraft;

/// A vault under the vectors' password whose KDF settings are none of the
/// ones a new vault gets: 3 passes, 72 MiB, and 5 lanes.
fn made_with_other_settings() -> (Sandbox, Local, LocalVault) {
    let sandbox = Sandbox::new();
    let local = Local::in_app_folder(&sandbox.app());
    let settings = Settings::checked(1, 3, 72, 5).unwrap();
    assert_ne!(settings, Settings::WRITTEN);
    let password = NewMasterPassword::for_setting(&typed("composed")).unwrap();
    let keys = Unlocked::keyed(
        uuid::Uuid::new_v4().to_string(),
        0,
        settings,
        &password,
        &mut Os,
    )
    .unwrap();
    let body = Body::new(Zeroizing::new(
        r#"{"folders":[],"ciphers":[],"removed":[],"files":[]}"#.to_owned(),
    ))
    .unwrap();
    let kept = local.make(&keys, &body).unwrap();
    let mut vault = LocalVault::locked(&local, kept.id().clone());
    vault.unlock(&typed("decomposed")).unwrap();
    (sandbox, local, vault)
}

/// A vault with a login, a note, and one in the trash.
fn with_items() -> (Sandbox, LocalVault) {
    let (sandbox, _local, mut vault) = made_with_other_settings();
    vault.save(None, &login("Mail", "pw-mail")).unwrap();
    let note = ItemDraft {
        name: "Note".into(),
        note: true,
        notes: Some(Zeroizing::new("a note".into())),
        ..ItemDraft::default()
    };
    vault.save(None, &note).unwrap();
    let trashed = vault.save(None, &login("Trashed", "pw")).unwrap();
    vault.trash(&trashed).unwrap();
    (sandbox, vault)
}

fn read(vault: &LocalVault, format: import::Format, file: &[u8], password: Option<&str>) -> Read {
    import::read(format, file, password, vault.vault().unwrap()).unwrap()
}

fn names(read: Read) -> Vec<String> {
    let Read::Parsed(parsed) = read else {
        panic!("not read");
    };
    let mut names: Vec<String> = parsed.items.iter().map(|i| i.name.clone()).collect();
    names.sort();
    names
}

#[test]
fn an_export_takes_the_master_password_however_its_typed_once_for_each_export() {
    let (sandbox, mut vault) = with_items();
    let path = sandbox.root().join("export.json");
    assert_eq!(
        vault.export_to(Format::Json, &path, None),
        Err(LocalError::Core(CONFIRM_FIRST))
    );
    assert!(matches!(
        vault.confirm_export(b"not it at all"),
        Err(LocalError::WrongPassword { .. })
    ));
    assert_eq!(
        vault.export_to(Format::Json, &path, None),
        Err(LocalError::Core(CONFIRM_FIRST))
    );
    assert!(!path.exists());
    for form in ["composed", "decomposed", "mixed"] {
        vault.confirm_export(&typed(form)).unwrap();
        let made = vault.export_to(Format::Json, &path, None).unwrap();
        assert_eq!((made.items, made.left_out), (2, 0), "{form}");
        // Used up.
        assert_eq!(
            vault.export_to(Format::Json, &path, None),
            Err(LocalError::Core(CONFIRM_FIRST))
        );
    }
    // A wrong one after a right one forgets the right one.
    vault.confirm_export(&typed("composed")).unwrap();
    assert!(vault.confirm_export(b"not it at all").is_err());
    assert_eq!(
        vault.export_to(Format::Json, &path, None),
        Err(LocalError::Core(CONFIRM_FIRST))
    );
    // Locking forgets it.
    vault.confirm_export(&typed("composed")).unwrap();
    vault.lock();
    vault.unlock(&typed("composed")).unwrap();
    assert_eq!(
        vault.export_to(Format::Json, &path, None),
        Err(LocalError::Core(CONFIRM_FIRST))
    );
}

#[test]
fn each_format_opens_with_the_apps_own_import() {
    let (sandbox, mut vault) = with_items();
    let json = sandbox.root().join("export.json");
    vault.confirm_export(&typed("composed")).unwrap();
    vault.export_to(Format::Json, &json, None).unwrap();
    let file = fs::read(&json).unwrap();
    let doc: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(doc["encrypted"], false);
    assert_eq!(
        names(read(&vault, import::Format::Json, &file, None)),
        ["Mail", "Note"]
    );
    let Read::Parsed(parsed) = read(&vault, import::Format::Json, &file, None) else {
        unreachable!()
    };
    let mail = parsed.items.iter().find(|i| i.name == "Mail").unwrap();
    assert_eq!(mail.password.as_deref().unwrap().as_str(), "pw-mail");

    let csv = sandbox.root().join("export.csv");
    vault.confirm_export(&typed("decomposed")).unwrap();
    let made = vault.export_to(Format::Csv, &csv, None).unwrap();
    assert_eq!(made.items, 2);
    assert_eq!(
        names(read(
            &vault,
            import::Format::Csv,
            &fs::read(&csv).unwrap(),
            None
        )),
        ["Mail", "Note"]
    );
}

#[test]
fn a_password_protected_export_is_under_the_vaults_own_kdf_settings_and_its_own_password_as_typed()
{
    let (sandbox, mut vault) = with_items();
    let path = sandbox.root().join("protected.json");
    vault.confirm_export(&typed("composed")).unwrap();
    // It needs a file password: the confirmation stays used up.
    assert!(matches!(
        vault.export_to(Format::PasswordProtected, &path, None),
        Err(LocalError::Core(_))
    ));
    vault.confirm_export(&typed("mixed")).unwrap();
    vault
        .export_to(Format::PasswordProtected, &path, Some(NEW_COMPOSED))
        .unwrap();
    let file = fs::read(&path).unwrap();
    let doc: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(doc["encrypted"], true);
    assert_eq!(doc["passwordProtected"], true);
    // Argon2id, with the header's passes, memory, and lanes.
    assert_eq!(doc["kdfType"], 1);
    assert_eq!(doc["kdfIterations"], 3);
    assert_eq!(doc["kdfMemory"], 72);
    assert_eq!(doc["kdfParallelism"], 5);
    let text = String::from_utf8(file.clone()).unwrap();
    assert!(!text.contains("pw-mail") && !text.contains("Mail"));
    // Its own password, as typed, and nothing else: not the master
    // password, and not the same password typed decomposed.
    assert!(matches!(
        read(&vault, import::Format::Json, &file, None),
        Read::NeedsPassword
    ));
    let master = String::from_utf8(typed("composed")).unwrap();
    for wrong in [master.as_str(), NEW_DECOMPOSED, "", "Zr4#p"] {
        assert!(
            matches!(
                read(&vault, import::Format::Json, &file, Some(wrong)),
                Read::WrongPassword | Read::NeedsPassword
            ),
            "{wrong:?}"
        );
    }
    assert_eq!(
        names(read(
            &vault,
            import::Format::Json,
            &file,
            Some(NEW_COMPOSED)
        )),
        ["Mail", "Note"]
    );
}
