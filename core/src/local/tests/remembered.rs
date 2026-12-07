//! "Checking it's remembered" (remembered.rs, vault/unlock.rs, piece 8):
//! its rules at each edge, and on a vault in a folder of the test's own,
//! where only a master password unlock passes it.

use std::fs;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::super::*;
use super::vault::{made, typed, NEW_COMPOSED};
use crate::secrets::MemorySecretStore;

const DAY: Duration = Duration::from_secs(24 * 60 * 60);
const MS_DAY: u64 = 24 * 60 * 60 * 1000;

fn at(ms: u64) -> SystemTime {
    UNIX_EPOCH + Duration::from_millis(ms)
}

/// Some day, a while after 1970.
const START: u64 = 1_800_000_000_000;

fn kept(from: u64, passed: u32, not_now: Option<u64>) -> Remembered {
    Remembered {
        from,
        passed,
        not_now,
    }
}

#[test]
fn due_3_days_after_then_30_days_after_the_first_is_passed_then_never() {
    let first = kept(START, 0, None);
    assert!(!first.due(at(START)));
    assert!(!first.due(at(START + 3 * MS_DAY - 1)));
    assert!(first.due(at(START + 3 * MS_DAY)));
    // Not due yet: a master password unlock changes nothing.
    assert_eq!(
        Remembered::after_master_password(Some(first), at(START + MS_DAY)),
        None
    );
    // Due: passed, and the next waits from then.
    let passed_at = START + 5 * MS_DAY;
    let second = Remembered::after_master_password(Some(first), at(passed_at)).unwrap();
    assert_eq!(second, kept(passed_at, 1, None));
    assert!(!second.due(at(passed_at + 30 * MS_DAY - 1)));
    assert!(second.due(at(passed_at + 30 * MS_DAY)));
    let done =
        Remembered::after_master_password(Some(second), at(passed_at + 31 * MS_DAY)).unwrap();
    assert_eq!(done.passed, 2);
    // Then none, however long.
    assert!(!done.due(at(passed_at + 10_000 * MS_DAY)));
    assert_eq!(
        Remembered::after_master_password(Some(done), at(passed_at + 10_000 * MS_DAY)),
        None
    );
    // With no file, the checks start then.
    assert_eq!(
        Remembered::after_master_password(None, at(START)),
        Some(kept(START, 0, None))
    );
}

#[test]
fn not_now_puts_it_off_a_day_and_a_clock_set_back_never_puts_it_off() {
    let due = kept(START, 0, None);
    let said = START + 4 * MS_DAY;
    let put_off = due.not_now(at(said));
    assert!(!put_off.due(at(said + MS_DAY - 1)));
    assert!(put_off.due(at(said + MS_DAY)));
    // "Not now" doesn't stop a master password unlock passing it.
    assert_eq!(
        Remembered::after_master_password(Some(put_off), at(said + 1)),
        Some(kept(said + 1, 1, None))
    );
    // A wait or a "Not now" dated later than now is no wait.
    assert!(kept(START + 100 * MS_DAY, 0, None).due(at(START)));
    assert!(kept(START, 0, Some(START + 100 * MS_DAY)).due(at(START + 3 * MS_DAY)));
}

#[test]
fn on_a_vault_only_a_master_password_unlock_passes_it() {
    let (sandbox, local, mut vault) = made();
    let id = vault.id().clone();
    let secrets = MemorySecretStore::default();
    let file = sandbox.vault_dir(&id).join("remembered.json");
    // Made: it counts from now.
    let started = Remembered::parse(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(started.passed, 0);
    let now = SystemTime::now();
    assert!(!vault.remembered_due_at(now));
    assert!(vault.remembered_due_at(now + 3 * DAY + DAY / 24));
    vault.set_pin(&secrets, &typed("composed"), "2580").unwrap();
    // Made 4 days ago, as far as the file goes.
    let four_days_ago = started.from - 4 * MS_DAY;
    fs::write(&file, kept(four_days_ago, 0, None).text()).unwrap();
    assert!(vault.remembered_due());
    // A PIN, and a biometric key, open it without passing it.
    vault.lock();
    vault.unlock_with_pin(&secrets, "2580").unwrap();
    assert!(vault.remembered_due());
    let key = vault.user_key().unwrap().clone();
    vault.lock();
    vault.unlock_with_biometric_key(&key, "biometrics").unwrap();
    assert!(vault.remembered_due());
    // Nor does the master password typed for anything else.
    vault.check_master_password(&typed("composed")).unwrap();
    assert!(vault.remembered_due());
    // "Not now": not again today.
    vault.remembered_not_now().unwrap();
    assert!(!vault.remembered_due());
    assert!(vault.remembered_due_at(SystemTime::now() + DAY));
    // The master password unlock passes it.
    vault.lock();
    vault.unlock(&typed("decomposed")).unwrap();
    assert!(!vault.remembered_due());
    let passed = Remembered::parse(&fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!((passed.passed, passed.not_now), (1, None));
    // Restarted: the file is what counts.
    let again = LocalVault::locked(&local, id.clone());
    assert!(!again.remembered_due());
    assert!(again.remembered_due_at(SystemTime::now() + 30 * DAY + DAY));
    // A vault from before, with no file: one from its next master password
    // unlock, and none due until then.
    fs::remove_file(&file).unwrap();
    assert!(!vault.remembered_due_at(SystemTime::now() + 1000 * DAY));
    vault.lock();
    vault.unlock(&typed("composed")).unwrap();
    assert_eq!(
        Remembered::parse(&fs::read_to_string(&file).unwrap())
            .unwrap()
            .passed,
        0
    );
    // With none, biometrics turned on starts it too: the user key handed
    // to the device's store.
    fs::remove_file(&file).unwrap();
    assert!(vault.user_key_for_biometric().is_some());
    assert_eq!(
        Remembered::parse(&fs::read_to_string(&file).unwrap())
            .unwrap()
            .passed,
        0
    );
    // A new master password starts it again.
    fs::write(&file, kept(four_days_ago, 1, None).text()).unwrap();
    vault
        .change_password(&typed("composed"), NEW_COMPOSED.as_bytes())
        .unwrap();
    assert_eq!(
        Remembered::parse(&fs::read_to_string(&file).unwrap())
            .unwrap()
            .passed,
        0
    );
}
