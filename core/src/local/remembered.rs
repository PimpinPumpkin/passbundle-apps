//! "Checking it's remembered" (the meta repo's DESIGN.md, "The master
//! password" and "PIN and biometrics (piece 8)"): where a PIN or biometrics
//! is on, the app asks for the master password 3 days after the vault was
//! made here, and again 30 days after that check was passed, and then no
//! more for that master password. "Not now" puts it off a day. Its dates are
//! kept in the vault's folder (`remembered.json`, `Choice::Remembered`), in
//! milliseconds since 1970 (UTC). Only the rules are here; the vault reads
//! and writes the file (vault/unlock.rs).

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// The first check comes this long after the master password was set here.
pub const FIRST: Duration = Duration::from_secs(3 * 24 * 60 * 60);
/// The second, this long after the first was passed.
pub const SECOND: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// "Not now" puts it off this long.
pub const NOT_NOW: Duration = Duration::from_secs(24 * 60 * 60);
/// How many checks a master password gets.
pub const CHECKS: u32 = 2;

/// What `remembered.json` holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Remembered {
    /// When the wait for the next check began: the master password set
    /// here, or the last check passed.
    pub from: u64,
    /// How many checks this master password has passed.
    pub passed: u32,
    /// The last "Not now", if there was one since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_now: Option<u64>,
}

fn millis(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).map_or(0, |since| {
        u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
    })
}

/// Whether `wait` has gone by since `at`. A time later than now (a clock
/// set back) is no wait: it comes early, never late.
fn waited(at: u64, wait: Duration, now: u64) -> bool {
    at > now || now - at >= u64::try_from(wait.as_millis()).unwrap_or(u64::MAX)
}

impl Remembered {
    /// A master password just set here: making a vault, restoring one as
    /// its own, or a new master password.
    pub fn started(now: SystemTime) -> Remembered {
        Remembered {
            from: millis(now),
            passed: 0,
            not_now: None,
        }
    }

    /// Read from the file; None if it isn't one.
    pub fn parse(text: &str) -> Option<Remembered> {
        serde_json::from_str(text).ok()
    }

    pub fn text(&self) -> String {
        serde_json::to_string(self).expect("it's JSON")
    }

    /// Whether a check is due by its dates, "Not now" aside: what a master
    /// password unlock passes.
    fn due_by_dates(&self, now: u64) -> bool {
        match self.passed {
            0 => waited(self.from, FIRST, now),
            1 => waited(self.from, SECOND, now),
            _ => false,
        }
    }

    /// Whether the app asks now: due by its dates, and not put off by a
    /// "Not now" in the last day.
    pub fn due(&self, now: SystemTime) -> bool {
        let now = millis(now);
        self.due_by_dates(now) && self.not_now.is_none_or(|at| waited(at, NOT_NOW, now))
    }

    /// After a master password unlock: what to keep, if it changes. With no
    /// file, the checks start now. A check that's due is passed, whether or
    /// not "Not now" was said, and the next one waits from now.
    pub fn after_master_password(kept: Option<Remembered>, now: SystemTime) -> Option<Remembered> {
        let Some(kept) = kept else {
            return Some(Remembered::started(now));
        };
        let at = millis(now);
        if !kept.due_by_dates(at) {
            return None;
        }
        Some(Remembered {
            from: at,
            passed: (kept.passed + 1).min(CHECKS),
            not_now: None,
        })
    }

    /// "Not now": it asks again in a day.
    pub fn not_now(self, now: SystemTime) -> Remembered {
        Remembered {
            not_now: Some(millis(now)),
            ..self
        }
    }
}
