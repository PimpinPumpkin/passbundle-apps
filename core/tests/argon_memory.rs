//! What's left in Argon2id's memory once it's freed, for every caller
//! (DESIGN.md in the meta repo, "Argon2id's memory"): nothing. An account's
//! master key (signing in, unlocking, the master password's checks, setting
//! a PIN, exporting), a PIN's key, and a password-protected export and
//! import, each through the app's own calls where it has one, on the
//! vectors' account with its Argon2id settings (64 MiB, 3 passes, 4 lanes).
//! A local vault's is in tests/local_vault.rs.
//!
//! It's a test of its own because it watches every allocation, as
//! tests/local_vault.rs does. What a device without the memory gets is in
//! the unit tests (src/app/memory_tests.rs and others), which have the hook
//! that makes reserving it fail.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::sync::Arc;

use passbundle_core::app::{App, ImportRead};
use passbundle_core::crypto::SymmetricKey;
use passbundle_core::export::{self, Format as ExportFormat};
use passbundle_core::import::Format as ImportFormat;
use passbundle_core::kdf::{Kdf, MasterKey};
use passbundle_core::pin::{For, Opened, Record};
use passbundle_core::secrets::{MemorySecretStore, SecretStore};
use passbundle_core::store::{Settings, Store};
use serde_json::{json, Value};

/// The system's allocator, looking at the KDF's memory as it's freed.
struct Watched;

#[global_allocator]
static ALLOCATOR: Watched = Watched;

thread_local! {
    /// How many times the KDF's memory was freed, how many of those
    /// weren't all zeros, and the largest of them.
    static FREED: Cell<usize> = const { Cell::new(0) };
    static NOT_WIPED: Cell<usize> = const { Cell::new(0) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
}

/// Argon2's blocks are the only thing here this large, on this boundary.
fn is_kdf_memory(layout: Layout) -> bool {
    layout.size() >= 1024 * 1024 && layout.align() == 64
}

// Each `Cell` is made without allocating and never dropped, so it's there
// for as long as its thread is.
unsafe impl GlobalAlloc for Watched {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        if is_kdf_memory(layout) {
            // Still allocated, and every block of it was written.
            let bytes = unsafe { std::slice::from_raw_parts(at, layout.size()) };
            let (_, words, _) = unsafe { bytes.align_to::<u64>() };
            FREED.set(FREED.get() + 1);
            LARGEST.set(LARGEST.get().max(layout.size()));
            if words.iter().any(|word| *word != 0) {
                NOT_WIPED.set(NOT_WIPED.get() + 1);
            }
        }
        unsafe { System.dealloc(at, layout) }
    }
}

/// How many times `run` freed the KDF's memory, and how many of those
/// weren't wiped.
fn freed<T>(run: impl FnOnce() -> T) -> (T, usize, usize) {
    FREED.set(0);
    NOT_WIPED.set(0);
    LARGEST.set(0);
    let result = run();
    (result, FREED.get(), NOT_WIPED.get())
}

/// `run`, which frees the KDF's memory `times` times, every byte of it
/// wiped, all 64 MiB of it at once.
fn wiped<T>(name: &str, times: usize, run: impl FnOnce() -> T) -> T {
    let (result, freed, not_wiped) = freed(run);
    assert_eq!((freed, not_wiped), (times, 0), "{name}");
    assert_eq!(LARGEST.get(), 64 * 1024 * 1024, "{name}");
    result
}

fn core() -> Value {
    serde_json::from_str(include_str!("vectors/core-v1.json")).unwrap()
}

fn exports() -> Value {
    serde_json::from_str(include_str!("vectors/vault-export-v1.json")).unwrap()
}

/// The vectors' Argon2id settings.
fn argon2id() -> Kdf {
    let pre = serde_json::from_value(core()["account"]["argon2id"]["prelogin"].clone()).unwrap();
    Kdf::from_prelogin(&pre).unwrap()
}

#[test]
fn the_check_finds_memory_left_as_it_was() {
    // Argon2's own call, which accounts and PINs used: all of it is left.
    let (_, freed_, not_wiped) = freed(|| {
        let params = argon2::Params::new(16 * 1024, 2, 1, Some(32)).unwrap();
        let mut out = [0u8; 32];
        argon2::Argon2::new(argon2::Algorithm::Argon2id, argon2::Version::V0x13, params)
            .hash_password_into(b"correct horse", &[7; 16], &mut out)
            .unwrap();
    });
    assert_eq!((freed_, not_wiped), (1, 1));
    // One word in 2 MiB is enough.
    let (_, freed_, not_wiped) = freed(|| {
        let mut blocks = vec![argon2::Block::default(); 2 * 1024];
        blocks[1_500].as_mut()[7] = 1;
        drop(std::hint::black_box(blocks));
    });
    assert_eq!((freed_, not_wiped), (1, 1));
}

#[test]
fn an_accounts_pins_and_exports_argon2id_is_wiped() {
    let v = core();
    let password = v["account"]["password"].as_str().unwrap();
    let email = v["account"]["emailAsTyped"].as_str().unwrap();
    let kdf = argon2id();
    let key = wiped("the master key", 1, || {
        MasterKey::derive(password, email, &kdf).unwrap()
    });
    assert_eq!(
        key.login_hash(password),
        v["account"]["argon2id"]["loginHash"].as_str().unwrap()
    );
    // PBKDF2 takes none.
    let pbkdf2 = Kdf::Pbkdf2 {
        iterations: 600_000,
    };
    let (_, times, _) = freed(|| MasterKey::derive(password, email, &pbkdf2).unwrap());
    assert_eq!(times, 0);

    let user_key = SymmetricKey::generate();
    let whom = For {
        server: "https://vault.example.test",
        user_id: "u",
        account: "a",
    };
    let record = wiped("making a PIN", 1, || {
        Record::make("2580", &user_key, &whom).unwrap()
    });
    let opened = wiped("the right PIN", 1, || record.open("2580", &whom).unwrap());
    assert!(matches!(opened, Opened::Key(key) if key == user_key));
    let opened = wiped("a wrong PIN", 1, || record.open("2581", &whom).unwrap());
    assert!(matches!(opened, Opened::WrongPin));

    let file = wiped("protecting an export", 1, || {
        export::protect("{\"encrypted\": false}", "file password", &kdf).unwrap()
    });
    let parsed: Value = serde_json::from_str(&file).unwrap();
    wiped("opening it", 1, || {
        export::open_protected(&parsed, "file password").unwrap()
    });
    let wrong = wiped("opening it with another password", 1, || {
        export::open_protected(&parsed, "not it")
    });
    assert_eq!(wrong, Err(export::Unopened::WrongPassword));
}

/// The vectors' account kept on this device with its Argon2id settings,
/// signed in to `server`, locked.
struct Sample {
    dir: std::path::PathBuf,
    password: String,
    secrets: Arc<MemorySecretStore>,
}

impl Sample {
    fn new(server: &str) -> Sample {
        let v = core();
        let dir = std::env::temp_dir().join(format!(
            "pb-core-argon-memory-{}",
            uuid::Uuid::new_v4().simple()
        ));
        let pre = &v["account"]["argon2id"]["prelogin"];
        let email = v["account"]["salt"].as_str().unwrap();
        let store = Store::new(&dir);
        store
            .save_settings(&Settings {
                server: server.into(),
                email: email.into(),
                kdf: 1,
                kdf_iterations: pre["kdfIterations"].as_u64().unwrap() as u32,
                kdf_memory: pre["kdfMemory"].as_u64().map(|n| n as u32),
                kdf_parallelism: pre["kdfParallelism"].as_u64().map(|n| n as u32),
                device_identifier: "d".into(),
            })
            .unwrap();
        store.save_sync(&argon2id_sync().to_string()).unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        assert!(secrets.keep(server, email, "kept-refresh-token"));
        Sample {
            dir,
            password: v["account"]["password"].as_str().unwrap().into(),
            secrets,
        }
    }

    fn started(&self) -> App {
        App::open(Store::new(&self.dir), Box::new(self.secrets.clone()))
    }
}

impl Drop for Sample {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The vectors' sync, for the account with its Argon2id settings.
fn argon2id_sync() -> Value {
    let v = core();
    let mut sync = v["sync"].clone();
    sync["profile"]["key"] = v["account"]["argon2id"]["protectedUserKey"].clone();
    sync
}

#[test]
fn every_call_of_the_apps_wipes_it() {
    let sample = Sample::new("https://vault.example.test");
    let password = sample.password.as_str();
    let mut app = sample.started();
    // Unlocking (as Android's autofill and the iPhone's AutoFill do).
    let wrong = wiped("unlocking with a wrong password", 1, || {
        app.unlock("not the password")
    });
    assert!(wrong.is_err());
    wiped("unlocking", 1, || app.unlock(password).unwrap());
    let item = app.vault().unwrap().items[0].id.clone();
    // An item, a passkey, and an approval asking for the master password.
    wiped("an item's master password", 1, || {
        app.confirm_master_password(&item, password).unwrap()
    });
    wiped("a passkey's check", 1, || {
        app.check_master_password(password).unwrap()
    });
    wiped("approving a sign-in", 1, || {
        app.confirm_with_master_password(password).unwrap()
    });
    // Setting a PIN: the master password, then the PIN.
    wiped("setting a PIN", 2, || {
        app.set_pin(password, "2580").unwrap()
    });
    // Exporting: the master password, then the file's own key.
    wiped("confirming an export", 1, || {
        app.confirm_export(password).unwrap()
    });
    let path = sample.dir.join("export.json");
    wiped("a password-protected export", 1, || {
        app.export_to(
            ExportFormat::PasswordProtected,
            &path,
            Some("file password"),
        )
        .unwrap()
    });
    // Importing the vectors' password-protected file.
    let e = exports();
    let file = sample.dir.join("import.json");
    std::fs::write(&file, e["argon2id"]["file"].as_str().unwrap()).unwrap();
    let read = wiped("importing with a wrong password", 1, || {
        app.read_import(ImportFormat::Json, &file, Some("not it"))
            .unwrap()
    });
    assert_eq!(read, ImportRead::WrongPassword);
    let read = wiped("importing", 1, || {
        app.read_import(
            ImportFormat::Json,
            &file,
            Some(e["password"].as_str().unwrap()),
        )
        .unwrap()
    });
    assert_eq!(read, ImportRead::Read);
    drop(app);

    // Unlocking with the PIN, wrong and right.
    let mut app = sample.started();
    let wrong = wiped("a wrong PIN", 1, || app.unlock_with_pin("0000"));
    assert!(wrong.is_err());
    wiped("the right PIN", 1, || app.unlock_with_pin("2580").unwrap());
}

/// A stand-in for the server: the vectors' Argon2id account, signing in.
fn stand_in() -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let url = format!("http://{}", server.server_addr().to_ip().unwrap());
    let v = core();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut body = String::new();
            let _ = request.as_reader().read_to_string(&mut body);
            let path = request.url().to_owned();
            let (status, answer) = if path == "/identity/accounts/prelogin" {
                (200, v["account"]["argon2id"]["prelogin"].clone())
            } else if path == "/identity/connect/token" {
                (
                    200,
                    json!({
                        "access_token": "a.b.c",
                        "expires_in": 3600,
                        "refresh_token": "the-refresh-token",
                        "token_type": "Bearer",
                        "Key": v["account"]["argon2id"]["protectedUserKey"],
                    }),
                )
            } else if path.starts_with("/api/sync") {
                (200, argon2id_sync())
            } else {
                (404, Value::Null)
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
    url
}

#[test]
fn signing_in_wipes_it() {
    let url = stand_in();
    let dir = std::env::temp_dir().join(format!(
        "pb-core-argon-memory-{}",
        uuid::Uuid::new_v4().simple()
    ));
    let mut app = App::open(
        Store::new(&dir),
        Box::new(Arc::new(MemorySecretStore::default())),
    );
    let v = core();
    let step = wiped("signing in", 1, || {
        app.sign_in(
            &url,
            v["account"]["emailAsTyped"].as_str().unwrap(),
            v["account"]["password"].as_str().unwrap(),
        )
    });
    assert!(step.is_ok(), "{step:?}");
    assert!(app.vault().is_some());
    let _ = std::fs::remove_dir_all(dir);
}
