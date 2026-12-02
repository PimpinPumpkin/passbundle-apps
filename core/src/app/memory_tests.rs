//! A device without the memory for Argon2id (DESIGN.md in the meta repo,
//! "Argon2id's memory"), for each of the app's callers: each says so
//! (`Error::NoMemory`), never as a wrong password or PIN, and nothing else
//! happens. No try is counted, no PIN or session goes, nothing is kept,
//! and a sign-in sends nothing after its prelogin. The memory's failure is
//! the unit tests' hook (local/memory.rs, `without`), never in a release.
//! That the memory is wiped is core/tests/argon_memory.rs.

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

use super::*;
use crate::export::Format as ExportFormat;
use crate::import::Format as ImportFormat;
use crate::local::memory::without;
use crate::secrets::MemorySecretStore;

const SERVER: &str = "https://vault.example.test";
const PIN: &str = "2580";

fn email() -> String {
    vectors()["account"]["salt"].as_str().unwrap().into()
}

fn vectors() -> Value {
    serde_json::from_str(include_str!("../../tests/vectors/core-v1.json")).unwrap()
}

/// The vectors' account kept on this device with its Argon2id settings (64
/// MiB, 3 passes, 4 lanes), or its PBKDF2 ones, locked.
struct Sample {
    dir: std::path::PathBuf,
    password: String,
    /// The device's own store, shared by every start of the app.
    secrets: Arc<MemorySecretStore>,
}

impl Sample {
    fn new(argon2id: bool) -> Sample {
        let v = vectors();
        let dir =
            std::env::temp_dir().join(format!("pb-core-memory-{}", uuid::Uuid::new_v4().simple()));
        let store = Store::new(&dir);
        let kdf = if argon2id { "argon2id" } else { "pbkdf2" };
        let pre: Prelogin = serde_json::from_value(v["account"][kdf]["prelogin"].clone()).unwrap();
        store
            .save_settings(&Settings {
                server: SERVER.into(),
                email: email(),
                kdf: pre.kdf,
                kdf_iterations: pre.kdf_iterations,
                kdf_memory: pre.kdf_memory,
                kdf_parallelism: pre.kdf_parallelism,
                device_identifier: "d".into(),
            })
            .unwrap();
        let mut sync = v["sync"].clone();
        sync["profile"]["key"] = v["account"][kdf]["protectedUserKey"].clone();
        store.save_sync(&sync.to_string()).unwrap();
        // Signed in: a refresh token kept, as a sign-in leaves it.
        let secrets = Arc::new(MemorySecretStore::default());
        assert!(secrets.keep(SERVER, &email(), "kept-refresh-token"));
        Sample {
            dir,
            password: v["account"]["password"].as_str().unwrap().into(),
            secrets,
        }
    }

    fn refresh_token(&self) -> Option<String> {
        self.secrets
            .get(SERVER, &email())
            .map(|token| token.to_string())
    }

    fn started(&self) -> App {
        App::open(Store::new(&self.dir), Box::new(self.secrets.clone()))
    }

    fn unlocked(&self) -> App {
        let mut app = self.started();
        app.unlock(&self.password).unwrap();
        app
    }

    /// What's kept on this device: every file, byte for byte.
    fn kept(&self) -> Vec<(String, Vec<u8>)> {
        let mut files: Vec<_> = std::fs::read_dir(&self.dir)
            .unwrap()
            .map(|entry| {
                let entry = entry.unwrap();
                (
                    entry.file_name().to_string_lossy().into_owned(),
                    std::fs::read(entry.path()).unwrap_or_default(),
                )
            })
            .collect();
        files.sort();
        files
    }

    fn pin_file(&self) -> Option<Vec<u8>> {
        std::fs::read(self.dir.join(crate::pin::FILE)).ok()
    }

    fn tries(&self) -> u32 {
        crate::pin::Kept::read(&Store::new(&self.dir))
            .unwrap()
            .wrong_tries
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn unlocking_says_so_and_leaves_the_pins_count_and_the_session_alone() {
    let sample = Sample::new(true);
    let app = sample.unlocked();
    app.set_pin(&sample.password, PIN).unwrap();
    drop(app);
    // Two wrong PINs: only a master password unlock clears them.
    let mut app = sample.started();
    for _ in 0..2 {
        assert!(matches!(
            app.unlock_with_pin("0000"),
            Err(Error::WrongPin { .. })
        ));
    }
    let before = sample.kept();
    for password in [sample.password.as_str(), "not the password"] {
        assert_eq!(without(|| app.unlock(password)), Err(Error::NoMemory));
    }
    assert!(app.vault().is_none() && app.session.is_none());
    assert_eq!(sample.kept(), before);
    assert_eq!(sample.tries(), 2);
    assert_eq!(app.pin_status(), PinStatus::On);
    assert_eq!(
        sample.refresh_token().as_deref(),
        Some("kept-refresh-token")
    );
    assert!(app.settings.is_some());
    // With the memory, the same password opens it, and clears the count.
    app.unlock(&sample.password).unwrap();
    assert_eq!(sample.tries(), 0);
}

#[test]
fn a_pin_without_the_memory_is_no_try_and_stays() {
    let sample = Sample::new(false);
    let app = sample.unlocked();
    app.set_pin(&sample.password, PIN).unwrap();
    drop(app);
    let mut app = sample.started();
    // Up to the last try: one more wrong PIN would remove it.
    for left in (1..crate::pin::MAX_WRONG_TRIES).rev() {
        assert_eq!(app.unlock_with_pin("0000"), Err(Error::WrongPin { left }));
    }
    let before = sample.pin_file().unwrap();
    for pin in [PIN, "0000"] {
        for _ in 0..3 {
            assert_eq!(without(|| app.unlock_with_pin(pin)), Err(Error::NoMemory));
            assert_eq!(sample.pin_file().as_ref(), Some(&before), "{pin}");
        }
    }
    assert_eq!(sample.tries(), crate::pin::MAX_WRONG_TRIES - 1);
    assert_eq!(app.pin_status(), PinStatus::On);
    assert!(app.vault().is_none() && !app.opened_with_pin());
    assert_eq!(
        sample.refresh_token().as_deref(),
        Some("kept-refresh-token")
    );
    // The last try is still there, and the right PIN opens.
    app.unlock_with_pin(PIN).unwrap();
    assert!(app.opened_with_pin());
    assert_eq!(sample.tries(), 0);
}

#[test]
fn setting_a_pin_without_the_memory_keeps_the_one_there() {
    // PBKDF2: the master password checks out, then the PIN's own Argon2id
    // has no memory. Argon2id: the master password's check has none.
    for argon2id in [false, true] {
        let sample = Sample::new(argon2id);
        let app = sample.unlocked();
        app.set_pin(&sample.password, PIN).unwrap();
        let before = sample.pin_file().unwrap();
        assert_eq!(
            without(|| app.set_pin(&sample.password, "1111")),
            Err(Error::NoMemory)
        );
        assert_eq!(sample.pin_file(), Some(before));
        drop(app);
        let mut app = sample.started();
        assert_eq!(
            app.unlock_with_pin("1111"),
            Err(Error::WrongPin { left: 4 })
        );
        app.unlock_with_pin(PIN).unwrap();
    }
}

#[test]
fn the_master_passwords_checks_say_so_and_grant_nothing() {
    let sample = Sample::new(true);
    let mut app = sample.unlocked();
    let item = app.vault().unwrap().items[0].id.clone();
    let grant = app.grant;
    for password in [sample.password.as_str(), "not the password"] {
        // An item that asks for it again (and Android's autofill's).
        assert_eq!(
            without(|| app.confirm_master_password(&item, password)),
            Err(Error::NoMemory)
        );
        // A passkey's check that it's the person.
        assert_eq!(
            without(|| app.check_master_password(password)),
            Err(Error::NoMemory)
        );
        // Approving a sign-in.
        assert_eq!(
            without(|| app.confirm_with_master_password(password)),
            Err(Error::NoMemory)
        );
        // Exporting.
        assert_eq!(
            without(|| app.confirm_export(password)),
            Err(Error::NoMemory)
        );
    }
    assert!(app.reprompted.is_none() && app.grant == grant);
    assert!(app.confirmed.is_none() && app.export_confirmed.is_none());
    // Still unlocked: nothing was locked or signed out.
    assert!(app.vault().is_some() && app.settings.is_some());
    app.confirm_master_password(&item, &sample.password)
        .unwrap();
    assert_eq!(app.reprompted.as_deref(), Some(item.as_str()));
}

#[test]
fn a_password_protected_export_isnt_written_and_an_import_isnt_called_wrong() {
    let sample = Sample::new(true);
    let mut app = sample.unlocked();
    app.confirm_export(&sample.password).unwrap();
    let path = sample.dir.join("export.json");
    assert_eq!(
        without(|| app.export_to(
            ExportFormat::PasswordProtected,
            &path,
            Some("file password")
        )),
        Err(Error::NoMemory)
    );
    assert!(!path.exists());

    // The vectors' Argon2id file, with its password and a wrong one.
    let e: Value =
        serde_json::from_str(include_str!("../../tests/vectors/vault-export-v1.json")).unwrap();
    let file = sample.dir.join("import.json");
    std::fs::write(&file, e["argon2id"]["file"].as_str().unwrap()).unwrap();
    let password = e["password"].as_str().unwrap();
    for typed in [password, "not the file's"] {
        assert_eq!(
            without(|| app.read_import(ImportFormat::Json, &file, Some(typed))),
            Err(Error::NoMemory)
        );
        assert!(app.pending_import().is_none());
    }
    assert_eq!(
        app.read_import(ImportFormat::Json, &file, Some("not the file's")),
        Ok(ImportRead::WrongPassword)
    );
    assert_eq!(
        app.read_import(ImportFormat::Json, &file, Some(password)),
        Ok(ImportRead::Read)
    );
}

/// A stand-in for the server that answers the prelogin with the vectors'
/// Argon2id settings, and anything else with a refusal: what was asked.
fn prelogin_only() -> (String, Arc<Mutex<Vec<String>>>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let asked = Arc::new(Mutex::new(Vec::new()));
    let log = asked.clone();
    let prelogin = vectors()["account"]["argon2id"]["prelogin"].clone();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            let path = request.url().to_owned();
            log.lock().unwrap().push(path.clone());
            let (status, answer) = if path == "/identity/accounts/prelogin" {
                (200, prelogin.clone())
            } else {
                (400, json!({ "error": "invalid_grant" }))
            };
            let _ = request.respond(
                tiny_http::Response::from_string(answer.to_string())
                    .with_status_code(status)
                    .with_header(
                        tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap(),
                    ),
            );
        }
    });
    (url, asked)
}

#[test]
fn signing_in_sends_nothing_after_the_prelogin_and_keeps_nothing() {
    let (url, asked) = prelogin_only();
    let dir =
        std::env::temp_dir().join(format!("pb-core-memory-{}", uuid::Uuid::new_v4().simple()));
    let secrets = Arc::new(MemorySecretStore::default());
    let mut app = App::open(Store::new(&dir), Box::new(secrets.clone()));
    let password = vectors()["account"]["password"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        without(|| app.sign_in(&url, "Ana.Lopez@Example.test", &password)),
        Err(Error::NoMemory)
    );
    assert_eq!(*asked.lock().unwrap(), ["/identity/accounts/prelogin"]);
    assert!(app.settings.is_none() && app.pending.is_none() && app.session.is_none());
    assert!(app.store.settings().is_none());
    // With the memory, the token request goes (and this stand-in refuses it).
    assert!(app
        .sign_in(&url, "Ana.Lopez@Example.test", &password)
        .is_err());
    assert_eq!(
        *asked.lock().unwrap(),
        [
            "/identity/accounts/prelogin",
            "/identity/accounts/prelogin",
            "/identity/connect/token"
        ]
    );
    let _ = std::fs::remove_dir_all(dir);
}
