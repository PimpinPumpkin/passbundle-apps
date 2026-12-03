//! A local vault's values and choices (vault/values.rs, vault/choices.rs):
//! codes, as with Premium; copying an item that asks for the master
//! password; the generator, with its choices in the vault's folder and its
//! history in memory; what's selected in a secret field; Health; reminders,
//! with what was shown in the vault's folder; locking by itself; and the
//! choice files, never written through a link or into a folder that isn't
//! there.

use std::fs;
use std::time::{Duration, Instant, SystemTime};

use zeroize::Zeroizing;

use super::super::*;
use super::vault::{login, made, typed};
use crate::autolock::{Preferences, Readings, Reason};
use crate::expiration::{Date, Remind};
use crate::generator;
use crate::vault::Expiration;

/// The RFC 6238 test key, as an authenticator app's link.
const TOTP: &str = "otpauth://totp/Example:ana@example.test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example";

#[test]
fn codes_show_as_with_premium_and_an_item_that_asks_for_the_master_password_gives_nothing_until_its_given(
) {
    let (_sandbox, _local, mut vault) = made();
    let mut draft = login("Codes", "pw-1");
    draft.totp = Some(Zeroizing::new(TOTP.to_owned()));
    let id = vault.save(None, &draft).unwrap();
    let opened = vault.vault().unwrap();
    let item = opened.item(&id).unwrap();
    assert!(opened.premium && opened.shows_code(item) && opened.has_code(item));
    let code = vault.value(&id, "totp").unwrap();
    assert_eq!(code.len(), 6);
    assert!(code.chars().all(|c| c.is_ascii_digit()));
    assert_eq!(vault.value(&id, "password").unwrap().as_str(), "pw-1");
    assert_eq!(vault.value(&id, "field:0").unwrap().as_str(), "12345");

    let mut asks = login("Asks", "pw-2");
    asks.reprompt = Some(true);
    let asks = vault.save(None, &asks).unwrap();
    assert_eq!(
        vault.value(&asks, "username").unwrap().as_str(),
        "ana@example.test"
    );
    for what in ["password", "totp", "field:0", "notes"] {
        assert_eq!(
            vault.value(&asks, what),
            Err(LocalError::Core(crate::Error::MasterPasswordFirst)),
            "{what}"
        );
    }
    let grant = vault.grant();
    assert!(matches!(
        vault.confirm_master_password(&asks, b"not it at all"),
        Err(LocalError::WrongPassword { .. })
    ));
    vault
        .confirm_master_password(&asks, &typed("decomposed"))
        .unwrap();
    assert_eq!(vault.value(&asks, "password").unwrap().as_str(), "pw-2");
    assert!(vault.grant() > grant);
    vault.lock();
    assert_eq!(vault.value(&id, "password"), Err(LocalError::Locked));
}

#[test]
fn the_generators_choices_are_the_vaults_own_and_its_history_and_last_value_go_when_it_locks() {
    let (sandbox, local, mut vault) = made();
    assert_eq!(vault.generator_options(), generator::Options::default());
    let options = generator::Options {
        length: 31,
        ..generator::Options::default()
    };
    let (made, kept) = vault.generate(&options).unwrap();
    assert_eq!(made.chars().count(), 31);
    assert_eq!(kept, options);
    let file = sandbox.vault_dir(vault.id()).join("generator.json");
    let written: generator::Options =
        serde_json::from_str(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(written, options);
    // Another handle on the same vault, locked, has them.
    assert_eq!(
        LocalVault::locked(&local, vault.id().clone()).generator_options(),
        options
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = fs::metadata(&file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
    }

    // Its last value, for Copy, and its history.
    assert_eq!(
        vault.value("", "generated").unwrap().as_str(),
        made.as_str()
    );
    vault.keep_generated("first-kept").unwrap();
    vault.keep_generated("second-kept").unwrap();
    vault.keep_generated("first-kept").unwrap();
    let history: Vec<&str> = vault
        .generator_history()
        .unwrap()
        .iter()
        .map(|(value, _)| value.as_str())
        .collect();
    assert_eq!(history, ["first-kept", "second-kept"]);
    assert_eq!(vault.value("", "generated").unwrap().as_str(), "first-kept");
    vault.clear_generator_history();
    assert!(vault.generator_history().unwrap().is_empty());
    vault.keep_generated("again").unwrap();
    vault.lock();
    assert_eq!(vault.generator_history(), Err(LocalError::Locked));
    assert_eq!(vault.keep_generated("x"), Err(LocalError::Locked));
    vault.unlock(&typed("composed")).unwrap();
    assert!(vault.generator_history().unwrap().is_empty());
    assert!(vault.value("", "generated").is_err());
    // Making one while locked keeps the choices, not the value.
    vault.lock();
    vault.generate(&generator::Options::default()).unwrap();
    vault.unlock(&typed("composed")).unwrap();
    assert!(vault.value("", "generated").is_err());
    assert_eq!(vault.generator_options(), generator::Options::default());
}

#[test]
fn whats_selected_in_a_secret_field_is_taken_once_and_forgotten_when_it_locks() {
    let (_sandbox, _local, mut vault) = made();
    assert!(vault.keep_typed("").is_err());
    vault.keep_typed("selected").unwrap();
    assert_eq!(vault.take_typed().unwrap().as_str(), "selected");
    assert!(vault.take_typed().is_err());
    vault.lock();
    // On the lock screen too, and gone when it locks.
    vault.keep_typed("on the lock screen").unwrap();
    vault.lock();
    assert!(vault.take_typed().is_err());
}

#[test]
fn health_and_reminders_are_worked_out_from_its_items_with_what_was_shown_kept_in_its_folder() {
    let (sandbox, local, mut vault) = made();
    let weak = vault.save(None, &login("Weak", "password")).unwrap();
    let mut reused = login("Reused", "Zr4#pLq8-vWm2!xKt9sb");
    reused.uris = vec!["http://plain.example.test".into()];
    let reused = vault.save(None, &reused).unwrap();
    vault
        .save(None, &login("Reused too", "Zr4#pLq8-vWm2!xKt9sb"))
        .unwrap();
    let report = crate::health::report(&crate::health::logins(vault.vault().unwrap()));
    let of = |id: &str| report.iter().find(|i| i.id == id).unwrap();
    assert!(of(&weak).weak);
    assert_eq!(of(&reused).reused, 1);
    assert!(of(&reused).unsecured);

    let today = Date::new(2026, 12, 2).unwrap();
    let mut expiring = login("Expiring", "pw");
    expiring.expiration = Some(Expiration {
        date: Date::new(2026, 12, 20),
        remind: Remind::default(),
    });
    vault.save(None, &expiring).unwrap();
    let found = vault.reminders_on(&[], today).unwrap();
    assert_eq!(found.due.soon, 1);
    assert_eq!(found.standing.soon, 1);
    let shown = sandbox.vault_dir(vault.id()).join("reminders.json");
    assert!(shown.is_file());
    // Said once: not again, here or in another handle.
    assert_eq!(vault.reminders_on(&[], today).unwrap().due.soon, 0);
    let mut other = LocalVault::locked(&local, vault.id().clone());
    other.unlock(&typed("decomposed")).unwrap();
    assert_eq!(other.reminders_on(&[], today).unwrap().due.soon, 0);
    // A computer keeps no schedule; a phone's is worked out on asking.
    assert!(!sandbox.vault_dir(vault.id()).join("schedule.json").exists());
    vault.schedule_reminders(today).unwrap();
    assert!(!vault.reminder_schedule().is_empty());
    vault.lock();
    assert!(
        !vault.reminder_schedule().is_empty(),
        "kept while it's locked"
    );
    assert_eq!(vault.reminders_on(&[], today), Err(LocalError::Locked));
}

#[test]
fn it_locks_by_itself_by_its_own_choices_kept_in_its_folder() {
    let (sandbox, local, mut vault) = made();
    assert_eq!(vault.preferences(), Preferences::default());
    let start = Instant::now();
    let wall = SystemTime::now();
    let quiet = Readings::default();
    // Used just now: not yet.
    assert_eq!(vault.tick_at(&quiet, start, wall), None);
    let chosen = Preferences {
        lock_after_minutes: Some(5),
        lock_on_sleep: false,
    };
    vault.set_preferences(chosen).unwrap();
    assert!(sandbox
        .vault_dir(vault.id())
        .join("preferences.json")
        .is_file());
    assert_eq!(
        LocalVault::locked(&local, vault.id().clone()).preferences(),
        chosen
    );
    assert!(!vault.sleeping(), "its own choice: not on sleep");
    assert!(!vault.left());
    assert!(vault.is_unlocked());
    let later = Duration::from_secs(6 * 60);
    assert_eq!(
        vault.tick_at(&quiet, start + later, wall + later),
        Some(Reason::Idle)
    );
    assert!(!vault.is_unlocked() && vault.vault().is_none());
    // Locked: nothing more to do.
    assert_eq!(vault.tick_at(&quiet, start + later, wall + later), None);
    // Opening it again starts its wait again: last used at the start, and
    // five minutes from then is less than five since it was opened.
    vault.used_at(start, wall);
    vault.unlock(&typed("decomposed")).unwrap();
    let five = Duration::from_secs(5 * 60);
    assert_eq!(vault.tick_at(&quiet, start + five, wall + five), None);
    vault.lock();
    // A choice it doesn't take is refused, and nothing is kept.
    assert!(vault
        .set_preferences(Preferences {
            lock_after_minutes: Some(crate::autolock::MAX_MINUTES + 1),
            lock_on_sleep: true
        })
        .is_err());
    assert_eq!(vault.preferences(), chosen);
    vault
        .set_preferences(Preferences {
            lock_after_minutes: Some(15),
            lock_on_sleep: true,
        })
        .unwrap();
    vault.unlock(&typed("composed")).unwrap();
    assert!(vault.sleeping());
    assert!(!vault.is_unlocked());
}

#[test]
fn its_choice_files_are_never_written_through_a_link_or_into_a_folder_that_isnt_there() {
    let (sandbox, local, mut vault) = made();
    let dir = sandbox.vault_dir(vault.id());
    // A link where the generator's choices go: refused, and left as it is.
    #[cfg(unix)]
    {
        let target = sandbox.outside().join("elsewhere.json");
        fs::write(&target, "{\"length\": 40}").unwrap();
        std::os::unix::fs::symlink(&target, dir.join("generator.json")).unwrap();
        assert_eq!(vault.generator_options(), generator::Options::default());
        assert_eq!(
            vault.generate(&generator::Options::default()),
            Err(LocalError::NotOurs)
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), "{\"length\": 40}");
        assert!(fs::symlink_metadata(dir.join("generator.json"))
            .unwrap()
            .file_type()
            .is_symlink());
        fs::remove_file(dir.join("generator.json")).unwrap();
    }
    // One larger than a choice file is is read as the defaults.
    fs::write(
        dir.join("generator.json"),
        format!("{{\"length\": 40}}{}", " ".repeat(1024 * 1024)),
    )
    .unwrap();
    assert_eq!(vault.generator_options(), generator::Options::default());
    fs::write(dir.join("generator.json"), "{\"length\": 40}").unwrap();
    assert_eq!(vault.generator_options().length, 40);
    // A folder at a partial file's name: refused too.
    fs::create_dir(dir.join("preferences.json.partial")).unwrap();
    assert_eq!(
        vault.set_preferences(Preferences::default()),
        Err(LocalError::NotOurs)
    );
    fs::remove_dir(dir.join("preferences.json.partial")).unwrap();
    // A partial file a stopped write left is replaced.
    fs::write(dir.join("preferences.json.partial"), "left").unwrap();
    vault.set_preferences(Preferences::default()).unwrap();
    assert!(!dir.join("preferences.json.partial").exists());
    // Deleted, the vault's folder isn't made again by writing a choice.
    let id = vault.id().clone();
    vault.delete(&typed("composed")).unwrap();
    let mut gone = LocalVault::locked(&local, id);
    assert_eq!(
        gone.set_preferences(Preferences::default()),
        Err(LocalError::Missing)
    );
    assert!(!dir.exists());
    assert_eq!(local.list().unwrap(), []);
}
