//! The network walk (DESIGN.md in the meta repo, "Nothing on the network",
//! steps 4 and 5): every call the app can make across the bridge (ffi.rs),
//! made on a local vault, with the recorder refusing every lookup and
//! connection: nothing may be written down. It reads the bridge's
//! functions from ffi.rs and the Android app's JNI ones from android.rs, and
//! fails on any it neither makes nor lists here, with why: as not about a
//! vault, or as built only for a phone or another computer. Each call that
//! refuses a local vault must say so (`local: true`), and each that works
//! on one is checked for what it answers. Then the same calls on an account
//! signed in to a stand-in server, recording: there, requests are written
//! down, so an empty record from the local vault means something.
//!
//! Only with the ffi and test-hooks features; every test here holds a
//! recorder while it uses the bridge, as both are the whole program's.
#![cfg(all(
    feature = "ffi",
    feature = "test-hooks",
    not(any(target_os = "android", target_os = "ios"))
))]

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{c_char, CStr, CString};
use std::path::PathBuf;

use passbundle_core::ffi::*;
use passbundle_core::net::recorder::{Mode, Recorder};
use serde_json::{json, Value};

#[path = "support/stand_in.rs"]
mod stand_in;
use stand_in::core_vectors;

/// A local vault's master password, typed composed and decomposed.
const COMPOSED: &str = "Zr4#p\u{e9}Lq8-vWm2!xKt9s\u{f1}b";
const DECOMPOSED: &str = "Zr4#pe\u{301}Lq8-vWm2!xKt9sn\u{303}b";
/// The one it's given later.
const NEW_PASSWORD: &str = "Hx7$kTq2-Rn5!wBz8mc";

/// The RFC 6238 test key, as an authenticator app's link.
const TOTP: &str = "otpauth://totp/Example:ana@example.test?secret=GEZDGNBVGY3TQOJQGEZDGNBVGY3TQOJQ&issuer=Example";

fn c(text: &str) -> CString {
    CString::new(text).unwrap()
}

/// What a call answered, as JSON (or as text where it isn't), freed with
/// `pb_free`.
fn answer(ptr: *mut c_char) -> Value {
    if ptr.is_null() {
        return Value::Null;
    }
    // SAFETY: the core returned it, NUL-terminated, and it's freed once.
    let text = unsafe { CStr::from_ptr(ptr) }
        .to_string_lossy()
        .into_owned();
    unsafe { pb_free(ptr) };
    serde_json::from_str(&text).unwrap_or(Value::String(text))
}

/// A folder of the test's own, under the system's temporary folder.
fn folder(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pb-core-walk-{name}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// What the walk made each call on, and what each answered, by a name: the
/// function's, and after a space what was different about that call.
#[derive(Default)]
struct Walked {
    answers: BTreeMap<String, Value>,
}

impl Walked {
    fn put(&mut self, name: &str, answer: Value) {
        assert!(
            self.answers.insert(name.to_owned(), answer).is_none(),
            "{name} twice"
        );
    }

    fn get(&self, name: &str) -> &Value {
        self.answers.get(name).unwrap_or_else(|| panic!("{name}"))
    }

    /// The functions it made.
    fn functions(&self) -> BTreeSet<String> {
        self.answers
            .keys()
            .map(|name| name.split(' ').next().unwrap().to_owned())
            .collect()
    }
}

/// What a vault's calls take.
struct On {
    id: String,
    /// An item, one that asks for the master password, and a folder.
    item: String,
    asks: String,
    folder: String,
    dir: PathBuf,
}

/// Every call that takes a vault's id, made on `on`: the walk's middle,
/// the same for a local vault and an account. Nothing here copies to the
/// clipboard, saves to Downloads, or reads a browser.
fn every_call_on(on: &On, walked: &mut Walked) {
    let id = c(&on.id);
    let item = c(&on.item);
    let asks = c(&on.asks);
    let folder = c(&on.folder);
    let none = c("");
    let gone = c("no-such-item");
    let file = |name: &str| c(on.dir.join(name).to_str().unwrap());
    std::fs::write(
        on.dir.join("import.json"),
        r#"{"encrypted":false,"folders":[],"items":[]}"#,
    )
    .unwrap();
    std::fs::write(on.dir.join("attach.txt"), "a file").unwrap();
    unsafe {
        let id = id.as_ptr();
        let mut put = |name: &str, ptr: *mut c_char| walked.put(name, answer(ptr));

        // What it is, and when it locks.
        put("pb_state", pb_state(id));
        put("pb_preferences", pb_preferences(id));
        put("pb_lock_policy", pb_lock_policy(id));
        let prefs = c(r#"{"lockAfterMinutes": 30, "lockOnSleep": true}"#);
        put("pb_set_preferences", pb_set_preferences(id, prefs.as_ptr()));
        put("pb_used", pb_used(id));

        // Its items and folders.
        put("pb_places", pb_places(id));
        put("pb_templates", pb_templates(id));
        put(
            "pb_template_from_item",
            pb_template_from_item(id, item.as_ptr()),
        );
        put("pb_restricted_kinds", pb_restricted_kinds(id));
        put("pb_list", pb_list(id, none.as_ptr()));
        put("pb_item", pb_item(id, item.as_ptr()));
        put("pb_item asks", pb_item(id, asks.as_ptr()));
        let draft = c(&json!({ "name": "Walked", "password": "pw-walked", "uris": ["https://walk.example.test"] }).to_string());
        put("pb_save", pb_save(id, none.as_ptr(), draft.as_ptr()));
        let renamed = c("Walked folder");
        put(
            "pb_rename_folder",
            pb_rename_folder(id, folder.as_ptr(), renamed.as_ptr()),
        );
        let made = c("Made in the walk");
        put("pb_create_folder", pb_create_folder(id, made.as_ptr()));
        put(
            "pb_change_password_page",
            pb_change_password_page(id, item.as_ptr()),
        );
        let host = c("walk.example.test");
        put("pb_icon", pb_icon(id, host.as_ptr()));

        // Secrets and codes.
        let password = c("password");
        put("pb_reveal", pb_reveal(id, item.as_ptr(), password.as_ptr()));
        put(
            "pb_reveal asks",
            pb_reveal(id, asks.as_ptr(), password.as_ptr()),
        );
        put("pb_copy", pb_copy(id, gone.as_ptr(), password.as_ptr()));
        put("pb_totp", pb_totp(id, item.as_ptr()));
        let zero = c("0");
        put(
            "pb_field_code",
            pb_field_code(id, item.as_ptr(), zero.as_ptr()),
        );
        let typed = c(COMPOSED);
        put(
            "pb_confirm_master_password",
            pb_confirm_master_password(id, asks.as_ptr(), typed.as_ptr()),
        );
        put("pb_copy_typed", pb_copy_typed(id, none.as_ptr()));
        let selected = c("selected");
        put("pb_keep_typed", pb_keep_typed(id, selected.as_ptr()));

        // The generator.
        let options = c(r#"{"length": 24}"#);
        put("pb_generate", pb_generate(id, options.as_ptr()));
        let shown = c("shown-by-the-generator");
        put("pb_keep_generated", pb_keep_generated(id, shown.as_ptr()));
        put("pb_generator_history", pb_generator_history(id));
        put("pb_generator_options", pb_generator_options(id));
        put("pb_generator_policy", pb_generator_policy(id));
        put("pb_clear_generator_history", pb_clear_generator_history(id));

        // Health and reminders.
        put("pb_health", pb_health(id));
        let delivered = c("[]");
        put("pb_reminders", pb_reminders(id, delivered.as_ptr()));
        put("pb_reminder_plan", pb_reminder_plan());

        // The trash, Archive, favorites, and several items.
        let yes = c("true");
        put(
            "pb_set_favorite",
            pb_set_favorite(id, item.as_ptr(), yes.as_ptr()),
        );
        put(
            "pb_set_archived",
            pb_set_archived(id, item.as_ptr(), yes.as_ptr()),
        );
        put("pb_archived", pb_archived(id, none.as_ptr()));
        let both = c(&json!([on.item, on.asks]).to_string());
        let unarchive = c(r#"{"do": "archive", "archived": false}"#);
        put(
            "pb_bulk_plan",
            pb_bulk_plan(id, both.as_ptr(), unarchive.as_ptr()),
        );
        put(
            "pb_bulk",
            pb_bulk(id, both.as_ptr(), unarchive.as_ptr(), none.as_ptr()),
        );
        put(
            "pb_bulk with a password",
            pb_bulk(id, both.as_ptr(), unarchive.as_ptr(), typed.as_ptr()),
        );
        put("pb_trash", pb_trash(id, item.as_ptr()));
        put("pb_trashed", pb_trashed(id, none.as_ptr()));
        let restore = c(r#"{"do": "restore"}"#);
        let one = c(&json!([on.item]).to_string());
        put(
            "pb_bulk restore",
            pb_bulk(id, one.as_ptr(), restore.as_ptr(), none.as_ptr()),
        );
        put("pb_delete_folder", pb_delete_folder(id, folder.as_ptr()));

        // Export.
        put("pb_export_info", pb_export_info(id));
        put("pb_confirm_export", pb_confirm_export(id, typed.as_ptr()));
        let json_format = c("json");
        let exported = file("export.json");
        put(
            "pb_export",
            pb_export(id, json_format.as_ptr(), exported.as_ptr(), none.as_ptr()),
        );

        // An account's: a server, the account's keys, organizations, Send,
        // version history, sign-in requests, and push.
        put("pb_sync", pb_sync(id));
        put("pb_sync_settings", pb_sync_settings(id));
        put("pb_password_hint", pb_password_hint(id));
        put(
            "pb_recovery_at_unlock",
            pb_recovery_at_unlock(id, none.as_ptr()),
        );
        put("pb_dismiss_two_step_nudge", pb_dismiss_two_step_nudge(id));
        put("pb_plans", pb_plans(id));
        put("pb_own_health_seen_by", pb_own_health_seen_by(id));
        let org = c(stand_in::ORG);
        put(
            "pb_create_collection",
            pb_create_collection(id, org.as_ptr(), made.as_ptr()),
        );
        put("pb_history", pb_history(id, item.as_ptr()));
        let version = c("version-1");
        put(
            "pb_item_version",
            pb_item_version(id, item.as_ptr(), version.as_ptr(), none.as_ptr()),
        );
        put(
            "pb_restore_version",
            pb_restore_version(id, item.as_ptr(), version.as_ptr()),
        );
        put(
            "pb_delete_history",
            pb_delete_history(id, item.as_ptr(), version.as_ptr()),
        );
        put("pb_sends", pb_sends(id));
        let send = c("send-1");
        put("pb_send", pb_send(id, send.as_ptr()));
        let send_draft = c(r#"{"name": "A Send", "text": "words"}"#);
        put(
            "pb_save_send",
            pb_save_send(id, none.as_ptr(), send_draft.as_ptr(), none.as_ptr()),
        );
        let missing = file("no-such-file.txt");
        let named = c("file.txt");
        put(
            "pb_send_file",
            pb_send_file(
                id,
                send_draft.as_ptr(),
                missing.as_ptr(),
                named.as_ptr(),
                none.as_ptr(),
            ),
        );
        put(
            "pb_remove_send_password",
            pb_remove_send_password(id, send.as_ptr()),
        );
        put("pb_delete_send", pb_delete_send(id, send.as_ptr()));
        put("pb_push_settings", pb_push_settings(id));
        let endpoint = c("https://push.example.test/endpoint");
        put(
            "pb_push_register",
            pb_push_register(id, endpoint.as_ptr(), none.as_ptr(), none.as_ptr()),
        );
        put("pb_push_unregister", pb_push_unregister(id));
        put("pb_waiting_sign_ins", pb_waiting_sign_ins(id));
        put("pb_sign_in_requests", pb_sign_in_requests(id));
        let request = c("request-1");
        let no = c("false");
        put(
            "pb_answer_new_device_check",
            pb_answer_new_device_check(id, request.as_ptr(), none.as_ptr(), no.as_ptr()),
        );
        put(
            "pb_answer_sign_in_request",
            pb_answer_sign_in_request(id, request.as_ptr(), none.as_ptr(), no.as_ptr()),
        );
        put(
            "pb_confirm_with_master_password",
            pb_confirm_with_master_password(id, typed.as_ptr()),
        );
        put(
            "pb_confirm_approval_with_biometric",
            pb_confirm_approval_with_biometric(id),
        );
        put("pb_approvals", pb_approvals(id));
        put("pb_set_approvals", pb_set_approvals(id, yes.as_ptr()));
        let hash = c("AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
        let site = c("walk.example.test");
        put(
            "pb_passkey_assert",
            pb_passkey_assert(
                id,
                item.as_ptr(),
                site.as_ptr(),
                hash.as_ptr(),
                yes.as_ptr(),
            ),
        );

        // The master password as text.
        put("pb_unlock", pb_unlock(id, typed.as_ptr()));

        // Later pieces': the account menu, the PIN and biometrics, import,
        // and attachments.
        put("pb_switch", pb_switch(id));
        let label = c(r#"{"name": "Walk"}"#);
        put(
            "pb_set_account_label",
            pb_set_account_label(id, label.as_ptr()),
        );
        put("pb_pin_status", pb_pin_status(id));
        let pin = c("4826");
        put("pb_pin_set", pb_pin_set(id, typed.as_ptr(), pin.as_ptr()));
        put("pb_pin_unlock", pb_pin_unlock(id, pin.as_ptr()));
        put("pb_pin_remove", pb_pin_remove(id));
        put("pb_biometric_status", pb_biometric_status(id));
        put("pb_biometric_enroll", pb_biometric_enroll(id));
        put("pb_biometric_unlock", pb_biometric_unlock(id));
        put("pb_biometric_remove", pb_biometric_remove(id));
        let to_import = file("import.json");
        put(
            "pb_import_read",
            pb_import_read(id, json_format.as_ptr(), to_import.as_ptr(), none.as_ptr()),
        );
        let personal = c("personal");
        put("pb_import_save", pb_import_save(id, personal.as_ptr()));
        put("pb_import_cancel", pb_import_cancel(id));
        put("pb_browser_profiles", pb_browser_profiles(id));
        put("pb_browser_import_offer", pb_browser_import_offer(id));
        let profiles = c(r#"{"profiles": []}"#);
        put(
            "pb_browser_import",
            pb_browser_import(id, profiles.as_ptr()),
        );
        let empty = c("[]");
        put(
            "pb_browser_turn_off",
            pb_browser_turn_off(id, empty.as_ptr()),
        );
        let attachment = c("file-1");
        put(
            "pb_save_attachment",
            pb_save_attachment(id, gone.as_ptr(), attachment.as_ptr()),
        );
        let into = c(on.dir.to_str().unwrap());
        put(
            "pb_save_attachment_in",
            pb_save_attachment_in(id, item.as_ptr(), attachment.as_ptr(), into.as_ptr()),
        );
        let attach = file("attach.txt");
        put(
            "pb_attach_file",
            pb_attach_file(id, item.as_ptr(), attach.as_ptr(), named.as_ptr()),
        );
        put(
            "pb_delete_attachment",
            pb_delete_attachment(id, item.as_ptr(), attachment.as_ptr()),
        );

        // The Mac's own: Touch ID's key goes to the app's Swift.
        #[cfg(target_os = "macos")]
        {
            let mut len = 0;
            let key = pb_user_key(id, &mut len);
            let given = !key.is_null();
            pb_free_secret(key, len);
            walked.put("pb_user_key", json!({ "given": given }));
            let wrong = [7u8; 64];
            let why = pb_unlock_with_key(id, wrong.as_ptr(), wrong.len());
            walked.put("pb_unlock_with_key", answer(why));
            let why = pb_confirm_approval_with_key(id, wrong.as_ptr(), wrong.len());
            walked.put("pb_confirm_approval_with_key", answer(why));
        }
        let mut put = |name: &str, ptr: *mut c_char| walked.put(name, answer(ptr));

        // Across every account.
        put("pb_accounts", pb_accounts());
        put("pb_list_all", pb_list_all(none.as_ptr()));
        let passkey = c(&json!({
            "rpId": "walk.example.test",
            "userHandle": "dXNlcg",
            "userName": "ana",
            "account": on.id,
        })
        .to_string());
        put("pb_passkeys", pb_passkeys(site.as_ptr()));
        put("pb_passkey_logins", pb_passkey_logins(passkey.as_ptr()));
        put("pb_passkey_create", pb_passkey_create(passkey.as_ptr()));
    }
}

/// The calls that aren't about a vault, and why: the walk doesn't make
/// them.
const NOT_ABOUT_A_VAULT: [(&str, &str); 57] = [
    ("pb_sign_in", "signing in to an account"),
    ("pb_sign_up", "making an account"),
    ("pb_finish_sign_in", "signing in: two-step login"),
    ("pb_sign_in_with_device", "signing in with another device"),
    ("pb_device_sign_in_status", "signing in with another device"),
    ("pb_new_device_status", "signing in: the new-device check"),
    ("pb_new_device_email", "signing in: the new-device check"),
    ("pb_new_device_code", "signing in: the new-device check"),
    ("pb_send_email_code", "signing in: two-step login's email"),
    ("pb_duo_start", "signing in: Duo"),
    ("pb_duo_finish", "signing in: Duo"),
    ("pb_security_key_sign_in", "signing in: a security key"),
    (
        "pb_security_key_sign_in_with_pin",
        "signing in: a security key",
    ),
    ("pb_security_key_cancel", "signing in: a security key"),
    ("pb_sso_identifier", "signing in: single sign-on"),
    ("pb_sso_start", "signing in: single sign-on"),
    ("pb_sso_wait", "signing in: single sign-on"),
    ("pb_sso_cancel", "signing in: single sign-on"),
    ("pb_sso_finish", "signing in: single sign-on"),
    ("pb_sso_unlock", "signing in: single sign-on"),
    ("pb_cancel_sign_in", "signing in: giving it up"),
    (
        "pb_hand_over_link",
        "signing in: a link a second copy of the app got",
    ),
    (
        "pb_handed_over_link",
        "signing in: a link a second copy of the app got",
    ),
    ("pb_check_server", "a server, before signing in"),
    ("pb_password_hint_at", "a server, before signing in"),
    ("pb_servers", "where to sign in"),
    ("pb_update_status", "updating the app"),
    ("pb_update_check", "updating the app"),
    ("pb_update_install", "updating the app"),
    ("pb_update_progress", "updating the app"),
    ("pb_update_auto", "updating the app"),
    ("pb_update_started", "updating the app"),
    ("pb_start_agent", "the desktop agent"),
    ("pb_use_agent_home", "the desktop agent, for tests"),
    ("pb_appearance", "the device's own choice"),
    ("pb_set_appearance", "the device's own choice"),
    ("pb_screenshots", "the device's own choice"),
    ("pb_set_screenshots", "the device's own choice"),
    (
        "pb_password_strength",
        "what's typed, before there's a vault",
    ),
    ("pb_version", "the core itself"),
    (
        "pb_free",
        "the core itself: frees what a call answered (every call here)",
    ),
    (
        "pb_free_secret",
        "the core itself: frees what pb_secret or pb_user_key answered",
    ),
    (
        "pb_set_device_seal",
        "the core itself: the Mac's and iPhone's Swift, at start",
    ),
    (
        "pb_set_remove_biometric",
        "the core itself: the Mac's and iPhone's Swift, at start",
    ),
    ("pb_upload_progress", "a file on its way, whoever's"),
    ("pb_upload_go", "a file on its way, whoever's"),
    ("pb_upload_cancel", "a file on its way, whoever's"),
    ("pb_attach_limit", "a file's largest size"),
    ("pb_send_file_limit", "a file's largest size"),
    ("pb_test_device_seal", "a test hook"),
    ("pb_test_device_seal_round_trip", "a test hook"),
    ("pb_test_icons", "a test hook"),
    ("pb_test_expiration", "a test hook"),
    ("pb_test_fields", "a test hook"),
    ("pb_test_own_health_seen_by", "a test hook"),
    ("pb_test_browsers", "a test hook"),
    ("pb_test_browsers_read", "a test hook"),
];

/// Built only for a phone, or another computer: what each does with a
/// local vault's id. Android's emulator tests and the iPhone's take them
/// with pieces 9 and 11.
fn built_elsewhere() -> Vec<(String, &'static str)> {
    const IPHONE: &str = "the iPhone's only, and nothing on the iPhone opens a local vault until piece 11: on a local vault's id it finds no account (`on_phone`), and across accounts leaves local vaults out";
    const ANDROID: &str = "Android's only (android.rs): on a local vault's id it finds no account (`on_phone`) or refuses (`on_account`), and across accounts leaves local vaults out until piece 9";
    let mut elsewhere: Vec<(String, &str)> = [
        "pb_secret",
        "pb_autofill_open",
        "pb_autofill_close",
        "pb_fillable",
        "pb_fill_secret",
        "pb_suggestions",
        "pb_passkey_suggestions",
    ]
    .iter()
    .map(|name| ((*name).to_owned(), IPHONE))
    .collect();
    if !cfg!(target_os = "macos") {
        for name in [
            "pb_user_key",
            "pb_unlock_with_key",
            "pb_confirm_approval_with_key",
        ] {
            elsewhere.push((
                name.to_owned(),
                "the Mac's and the iPhone's only: refuses a local vault's id (piece 8)",
            ));
        }
    }
    for name in jni_functions() {
        elsewhere.push((format!("android::{name}"), ANDROID));
    }
    elsewhere
}

/// The bridge's functions, read from ffi.rs.
fn bridge_functions() -> BTreeSet<String> {
    let code = include_str!("../src/ffi.rs").replace("\r\n", "\n");
    code.lines()
        .filter_map(|line| {
            let (_, rest) = line.split_once("extern \"C\" fn pb_")?;
            let name: String = rest
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            Some(format!("pb_{name}"))
        })
        .collect()
}

/// The Android app's JNI functions, read from android.rs.
fn jni_functions() -> Vec<String> {
    let code = include_str!("../src/android.rs").replace("\r\n", "\n");
    let mut names = Vec::new();
    let mut after = false;
    for line in code.lines() {
        if line.starts_with("#[jni_mangle(") {
            after = true;
        } else if after {
            if let Some(rest) = line.strip_prefix("pub fn ") {
                names.push(rest.split(['<', '(']).next().unwrap().to_owned());
                after = false;
            }
        }
    }
    names
}

fn bytes(text: &str) -> (*const u8, usize) {
    (text.as_ptr(), text.len())
}

/// Whether an answer is a local vault's refusal, with these words.
fn refused(answer: &Value, words: &str) -> bool {
    answer["ok"] == false && answer["local"] == true && answer["error"] == words
}

const ACCOUNT: &str = "A vault on this device doesn't do that: it has no account.";
const AS_TEXT: &str =
    "A vault on this device takes its master password through its own calls, as bytes.";
const NOT_YET: &str = "PassBundle can't do that with a vault on this device yet.";

/// The vectors' vault (tests/vectors/local-vault-v1.json), put in the
/// app's folder before it opens, with its id here and its master password.
fn vectors_vault(app: &std::path::Path) -> (String, Vec<u8>) {
    use base64::{engine::general_purpose::STANDARD, Engine};
    let v: Value = serde_json::from_str(include_str!("vectors/local-vault-v1.json")).unwrap();
    let id = "0123456789abcdef0123456789abcdef";
    let folder = app.join("local").join(id);
    std::fs::create_dir_all(&folder).unwrap();
    let file = STANDARD
        .decode(v["vault"]["file"].as_str().unwrap())
        .unwrap();
    std::fs::write(folder.join("vault"), file).unwrap();
    let password = STANDARD
        .decode(v["vault"]["passwordBytes"].as_str().unwrap())
        .unwrap();
    (id.to_owned(), password)
}

#[test]
fn every_call_on_a_local_vault_sends_nothing_and_each_refusal_says_so() {
    let network = Recorder::start(Mode::Refuse);
    let dir = folder("local");
    let app = c(dir.to_str().unwrap());
    let mut walked = Walked::default();
    let (id, item, asks, folder_id);
    let (vectors_id, vectors_password) = vectors_vault(&dir);
    unsafe {
        walked.put("pb_open", answer(pb_open(app.as_ptr(), true)));
        // A vault already on this device is found as the app opens, locked.
        // Its SSH key shows, with no Edit, and no Edit in web vault.
        let found = c(&vectors_id);
        assert_eq!(answer(pb_state(found.as_ptr()))["state"], "locked");
        let opened = answer(pb_local_open(
            found.as_ptr(),
            vectors_password.as_ptr(),
            vectors_password.len(),
        ));
        assert_eq!(opened["ok"], true, "{opened}");
        let none = c("");
        let listed = answer(pb_list(found.as_ptr(), none.as_ptr()));
        let ssh = listed
            .as_array()
            .unwrap()
            .iter()
            .find(|i| i["kind"] == "sshKey")
            .unwrap()["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let ssh = c(&ssh);
        let shown = answer(pb_item(found.as_ptr(), ssh.as_ptr()));
        assert_eq!(shown["kind"], "sshKey");
        assert_eq!(
            (shown["editable"].clone(), shown["editInWebVault"].clone()),
            (json!(false), json!(false)),
            "{shown}"
        );
        assert_eq!(answer(pb_lock(found.as_ptr()))["state"], "locked");
        // Made, locked, and opened, the password typed one way, then the other.
        let name = c("Walk");
        let (password, len) = bytes(COMPOSED);
        let made = answer(pb_local_make(name.as_ptr(), password, len));
        walked.put("pb_local_make", made.clone());
        assert_eq!(made["ok"], true, "{made}");
        id = made["id"].as_str().unwrap().to_owned();
        let vault = c(&id);
        assert_eq!(answer(pb_state(vault.as_ptr()))["state"], "unlocked");
        walked.put("pb_lock", answer(pb_lock(vault.as_ptr())));
        assert_eq!(walked.get("pb_lock")["state"], "locked");
        assert_eq!(walked.get("pb_lock")["local"], true);
        let (wrong, wrong_len) = bytes("not it at all");
        let tried = answer(pb_local_open(vault.as_ptr(), wrong, wrong_len));
        assert_eq!(
            (tried["ok"].clone(), tried["tries"].clone()),
            (json!(false), json!(1))
        );
        let (password, len) = bytes(DECOMPOSED);
        walked.put(
            "pb_local_open",
            answer(pb_local_open(vault.as_ptr(), password, len)),
        );
        assert_eq!(walked.get("pb_local_open")["ok"], true);

        // A login with a code, one that asks for the master password, and a folder.
        let none = c("");
        let login = c(&json!({
            "name": "Mail", "username": "ana@example.test", "password": "pw-mail",
            "totp": TOTP, "uris": ["https://mail.example.test"],
            "fields": [{ "name": "Code", "value": "123456", "type": 0 }],
        })
        .to_string());
        let saved = answer(pb_save(vault.as_ptr(), none.as_ptr(), login.as_ptr()));
        item = saved["id"].as_str().unwrap().to_owned();
        let asking = c(r#"{"name": "Asks", "password": "pw-asks", "reprompt": true}"#);
        let saved = answer(pb_save(vault.as_ptr(), none.as_ptr(), asking.as_ptr()));
        asks = saved["id"].as_str().unwrap().to_owned();
        let work = c("Work");
        folder_id = answer(pb_create_folder(vault.as_ptr(), work.as_ptr()))["id"]
            .as_str()
            .unwrap()
            .to_owned();
    }
    let on = On {
        id: id.clone(),
        item: item.clone(),
        asks: asks.clone(),
        folder: folder_id,
        dir: dir.clone(),
    };
    // A website's icon a test gives the core in place of a server's: a
    // local vault still shows none.
    unsafe {
        let icons = c(r#"{"walk.example.test": "aWNvbg=="}"#);
        answer(pb_test_icons(icons.as_ptr()));
    }
    every_call_on(&on, &mut walked);
    unsafe {
        let icons = c("{}");
        answer(pb_test_icons(icons.as_ptr()));
    }
    unsafe {
        let vault = c(&id);
        let asks_c = c(&asks);
        let (password, len) = bytes(COMPOSED);
        walked.put(
            "pb_local_confirm_master_password",
            answer(pb_local_confirm_master_password(
                vault.as_ptr(),
                asks_c.as_ptr(),
                password,
                len,
            )),
        );
        walked.put(
            "pb_local_confirm_export",
            answer(pb_local_confirm_export(vault.as_ptr(), password, len)),
        );
        let (json_format, none) = (c("json"), c(""));
        let exported = c(dir.join("confirmed.json").to_str().unwrap());
        walked.put(
            "pb_export after pb_local_confirm_export",
            answer(pb_export(
                vault.as_ptr(),
                json_format.as_ptr(),
                exported.as_ptr(),
                none.as_ptr(),
            )),
        );
        let both = c(&json!([item, asks]).to_string());
        let archive = c(r#"{"do": "archive", "archived": true}"#);
        let (password, len) = bytes(DECOMPOSED);
        walked.put(
            "pb_local_bulk",
            answer(pb_local_bulk(
                vault.as_ptr(),
                both.as_ptr(),
                archive.as_ptr(),
                password,
                len,
            )),
        );
        // Backups (piece 5): saved with no master password, never over a
        // file that's there, one for a phone's picker, when the last one
        // was, the reminder, and "Not now".
        let backup = c(dir.join("Walk.pbvault").to_str().unwrap());
        walked.put(
            "pb_local_backup_status",
            answer(pb_local_backup_status(vault.as_ptr())),
        );
        walked.put(
            "pb_local_backup",
            answer(pb_local_backup(vault.as_ptr(), backup.as_ptr(), false)),
        );
        walked.put(
            "pb_local_backup again",
            answer(pb_local_backup(vault.as_ptr(), backup.as_ptr(), false)),
        );
        let handed = c(dir.join("handed.pbvault").to_str().unwrap());
        walked.put(
            "pb_local_backup to hand on",
            answer(pb_local_backup(vault.as_ptr(), handed.as_ptr(), true)),
        );
        walked.put(
            "pb_local_backup_handed_on",
            answer(pb_local_backup_handed_on(vault.as_ptr())),
        );
        walked.put(
            "pb_local_backup_not_now",
            answer(pb_local_backup_not_now(vault.as_ptr())),
        );
        walked.put(
            "pb_local_backup_status after",
            answer(pb_local_backup_status(vault.as_ptr())),
        );
        // Restoring it: whole, opened with its master password, refused
        // beside the vault here, and put in its place.
        walked.put(
            "pb_local_restore_check",
            answer(pb_local_restore_check(backup.as_ptr())),
        );
        let (wrong, wrong_len) = bytes("not it at all");
        walked.put(
            "pb_local_restore_open wrong",
            answer(pb_local_restore_open(backup.as_ptr(), wrong, wrong_len)),
        );
        let (restoring, restoring_len) = bytes(COMPOSED);
        walked.put(
            "pb_local_restore_open",
            answer(pb_local_restore_open(
                backup.as_ptr(),
                restoring,
                restoring_len,
            )),
        );
        walked.put(
            "pb_local_restore beside",
            answer(pb_local_restore(none.as_ptr())),
        );
        walked.put(
            "pb_local_restore in place",
            answer(pb_local_restore(vault.as_ptr())),
        );
        walked.put(
            "pb_local_restore_open again",
            answer(pb_local_restore_open(
                backup.as_ptr(),
                restoring,
                restoring_len,
            )),
        );
        walked.put("pb_local_restore_cancel", answer(pb_local_restore_cancel()));
        // Never signed out of: it's still here, open.
        walked.put("pb_sign_out", answer(pb_sign_out(vault.as_ptr())));
        assert_eq!(answer(pb_state(vault.as_ptr()))["state"], "unlocked");
        let (new, new_len) = bytes(NEW_PASSWORD);
        walked.put(
            "pb_local_new_password",
            answer(pb_local_new_password(
                vault.as_ptr(),
                password,
                len,
                new,
                new_len,
            )),
        );
        // Locking by itself: the computer going to sleep locks it.
        walked.put("pb_tick", answer(pb_tick()));
        // Still unlocked, unless this computer's screen is locked: the
        // tick says so either way, local vaults counted.
        let state = answer(pb_state(vault.as_ptr()));
        assert_eq!(
            walked.get("pb_tick")["unlocked"],
            state["state"] == "unlocked",
            "{state}"
        );
        walked.put("pb_left", answer(pb_left()));
        walked.put("pb_sleeping", answer(pb_sleeping()));
        // Locked by the tick (if this computer was left alone long enough)
        // or by going to sleep.
        assert_eq!(answer(pb_state(vault.as_ptr()))["state"], "locked");
        // Opened again with its new password, locked again, and deleted.
        assert_eq!(
            answer(pb_local_open(vault.as_ptr(), new, new_len))["ok"],
            true
        );
        assert_eq!(answer(pb_lock(vault.as_ptr()))["state"], "locked");
        let (wrong, wrong_len) = bytes(COMPOSED);
        assert_eq!(
            answer(pb_local_delete(vault.as_ptr(), wrong, wrong_len))["ok"],
            false
        );
        walked.put(
            "pb_local_delete",
            answer(pb_local_delete(vault.as_ptr(), new, new_len)),
        );
        // Its backup, with the vault gone: one this device has never seen,
        // restored as a vault of its own.
        walked.put(
            "pb_local_restore_open never seen",
            answer(pb_local_restore_open(
                backup.as_ptr(),
                restoring,
                restoring_len,
            )),
        );
        walked.put(
            "pb_local_restore as its own",
            answer(pb_local_restore(none.as_ptr())),
        );
    }

    // Nothing was looked up or connected to, by any call.
    assert_eq!(network.contacts(), []);
    drop(network);

    // What works on a local vault.
    let w = &walked;
    let get = |name: &str| w.get(name);
    for name in [
        "pb_set_preferences",
        "pb_save",
        "pb_rename_folder",
        "pb_create_folder",
        "pb_change_password_page",
        "pb_icon",
        "pb_keep_typed",
        "pb_generate",
        "pb_keep_generated",
        "pb_generator_history",
        "pb_clear_generator_history",
        "pb_health",
        "pb_reminders",
        "pb_reminder_plan",
        "pb_set_favorite",
        "pb_set_archived",
        "pb_bulk_plan",
        "pb_bulk",
        "pb_trash",
        "pb_bulk restore",
        "pb_delete_folder",
        "pb_export_info",
        "pb_export after pb_local_confirm_export",
        "pb_local_confirm_master_password",
        "pb_local_confirm_export",
        "pb_local_bulk",
        "pb_local_new_password",
        "pb_local_delete",
        "pb_local_backup_status",
        "pb_local_backup",
        "pb_local_backup to hand on",
        "pb_local_backup_handed_on",
        "pb_local_backup_not_now",
        "pb_local_restore_check",
        "pb_local_restore_open",
        "pb_local_restore in place",
        "pb_local_restore_open again",
        "pb_local_restore_cancel",
        "pb_local_restore_open never seen",
        "pb_local_restore as its own",
    ] {
        assert_eq!(get(name)["ok"], true, "{name}: {}", get(name));
    }
    // Backups: none yet, then one; never over a file that's there; one for a
    // phone's picker counted once the picker kept it.
    assert_eq!(get("pb_local_backup_status")["lastBackup"], Value::Null);
    assert_eq!(get("pb_local_backup_status")["remind"], false);
    assert_eq!(get("pb_local_backup")["recorded"], true);
    assert_eq!(get("pb_local_backup")["attachmentsLeftOut"], 0);
    assert!(dir.join("Walk.pbvault").is_file());
    assert_eq!(get("pb_local_backup again")["ok"], false);
    assert_eq!(get("pb_local_backup again")["local"], true);
    assert_eq!(
        get("pb_local_backup again")["error"],
        "There's already a file with that name there, so the backup wasn't saved. Choose another name."
    );
    assert_eq!(get("pb_local_backup to hand on")["recorded"], false);
    assert_eq!(get("pb_local_backup_handed_on")["recorded"], true);
    assert!(get("pb_local_backup_status after")["lastBackup"].is_u64());
    assert_eq!(get("pb_local_backup_status after")["remind"], false);
    // Restoring: a wrong password counted; the vault here beside it, with
    // nothing between them; no "Keep both"; "Replace"; and with it gone, one
    // never seen here, with the design's words, restored as its own.
    let wrong = get("pb_local_restore_open wrong");
    assert_eq!(
        (wrong["ok"].clone(), wrong["tries"].clone()),
        (json!(false), json!(1))
    );
    let shown = get("pb_local_restore_open");
    assert_eq!(shown["name"], "Walk");
    assert_eq!(shown["items"], 3);
    assert_eq!(shown["neverSeen"], false);
    assert_eq!(shown["warning"], Value::Null);
    assert_eq!(shown["here"]["id"], json!(id));
    assert_eq!(shown["here"]["items"], 3);
    assert_eq!(shown["here"]["savesApart"], 0);
    assert_eq!(shown["here"]["mayReplace"], true);
    let beside = get("pb_local_restore beside");
    assert_eq!(
        (beside["ok"].clone(), beside["local"].clone()),
        (json!(false), json!(true))
    );
    assert_eq!(get("pb_local_restore in place")["id"], json!(id));
    let never = get("pb_local_restore_open never seen");
    assert_eq!(never["neverSeen"], true);
    assert_eq!(
        never["warning"],
        "Only open a vault you made. PassBundle will offer its logins on the sites they name."
    );
    assert_eq!(never["here"], Value::Null);
    let own = get("pb_local_restore as its own")["id"].as_str().unwrap();
    assert!(own.len() == 32 && own != id);
    assert_eq!(get("pb_state")["state"], "unlocked");
    assert_eq!(get("pb_state")["local"], true);
    assert_eq!(get("pb_preferences")["lockAfterMinutes"], 15);
    assert_eq!(get("pb_lock_policy")["signOut"], false);
    assert_eq!(get("pb_used")["ok"], true);
    assert_eq!(get("pb_places")["folders"][0]["name"], "Work");
    assert_eq!(get("pb_places")["organizations"], json!([]));
    assert_eq!(get("pb_places")["newItems"]["personal"], true);
    assert!(get("pb_templates").is_array());
    assert_eq!(get("pb_restricted_kinds"), &json!([]));
    let listed: Vec<&str> = get("pb_list")
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["name"].as_str().unwrap())
        .collect();
    assert_eq!(listed, ["Asks", "Mail"]);
    assert_eq!(get("pb_item")["username"], "ana@example.test");
    assert_eq!(get("pb_item")["hasTotp"], true);
    assert_eq!(get("pb_item")["editInWebVault"], false);
    assert_eq!(get("pb_item")["local"], true);
    assert_eq!(get("pb_item asks")["mayUse"], false);
    assert_eq!(
        get("pb_change_password_page")["url"],
        "https://mail.example.test"
    );
    assert_eq!(get("pb_icon")["icon"], Value::Null);
    assert_eq!(get("pb_reveal"), "pw-mail");
    assert_eq!(
        get("pb_reveal asks"),
        &Value::Null,
        "not before the password"
    );
    assert_eq!(get("pb_copy")["ok"], false, "an item that isn't there");
    assert_eq!(get("pb_totp")["code"].as_str().unwrap().len(), 6);
    assert_eq!(
        get("pb_field_code"),
        &Value::Null,
        "not a one-time code field"
    );
    assert_eq!(get("pb_copy_typed")["ok"], false, "nothing selected");
    assert_eq!(get("pb_generate")["password"].as_str().unwrap().len(), 24);
    assert_eq!(
        get("pb_generator_history")["history"][0]["value"],
        "shown-by-the-generator"
    );
    assert_eq!(get("pb_generator_options")["length"], 24);
    assert_eq!(get("pb_generator_policy")["kind"], Value::Null);
    assert!(get("pb_health")["items"].is_array());
    assert_eq!(get("pb_archived")[0]["name"], "Mail");
    assert_eq!(get("pb_bulk_plan")["go"], json!([item]));
    assert_eq!(get("pb_bulk_plan")["skipped"][0]["why"], "masterPassword");
    assert_eq!(get("pb_bulk")["done"], json!([item]));
    assert_eq!(get("pb_trashed")[0]["name"], "Mail");
    assert_eq!(get("pb_bulk restore")["done"], json!([item]));
    assert_eq!(get("pb_export_info")["items"], 3);
    assert_eq!(get("pb_export_info")["forbiddenBy"], Value::Null);
    // Exporting needs the master password as bytes first.
    assert_eq!(get("pb_export")["ok"], false);
    assert_eq!(
        get("pb_export")["error"],
        "Type your master password first, then export."
    );
    assert_eq!(get("pb_export after pb_local_confirm_export")["items"], 3);
    assert!(dir.join("confirmed.json").is_file());
    assert_eq!(get("pb_local_bulk")["done"], json!([item, asks]));
    assert_eq!(get("pb_local_new_password")["oldCopies"], 0);
    assert_eq!(get("pb_tick")["busy"], false);
    assert_eq!(get("pb_accounts")["accounts"], json!([]));
    assert_eq!(get("pb_list_all"), &json!([]));
    // Passkeys and All accounts are accounts' until pieces 7 and 9.
    assert_eq!(get("pb_passkeys")["signedOut"], true);

    // What refuses a local vault, with its reason.
    for (name, words) in [
        ("pb_sign_out", ACCOUNT),
        ("pb_sync", ACCOUNT),
        ("pb_sync_settings", ACCOUNT),
        ("pb_password_hint", ACCOUNT),
        ("pb_recovery_at_unlock", ACCOUNT),
        ("pb_dismiss_two_step_nudge", ACCOUNT),
        ("pb_plans", ACCOUNT),
        ("pb_own_health_seen_by", ACCOUNT),
        ("pb_create_collection", ACCOUNT),
        ("pb_history", ACCOUNT),
        ("pb_item_version", ACCOUNT),
        ("pb_restore_version", ACCOUNT),
        ("pb_delete_history", ACCOUNT),
        ("pb_sends", ACCOUNT),
        ("pb_send", ACCOUNT),
        ("pb_save_send", ACCOUNT),
        ("pb_send_file", ACCOUNT),
        ("pb_remove_send_password", ACCOUNT),
        ("pb_delete_send", ACCOUNT),
        ("pb_push_settings", ACCOUNT),
        ("pb_push_register", ACCOUNT),
        ("pb_push_unregister", ACCOUNT),
        ("pb_waiting_sign_ins", ACCOUNT),
        ("pb_sign_in_requests", ACCOUNT),
        ("pb_answer_new_device_check", ACCOUNT),
        ("pb_answer_sign_in_request", ACCOUNT),
        ("pb_confirm_with_master_password", ACCOUNT),
        ("pb_confirm_approval_with_biometric", ACCOUNT),
        ("pb_approvals", ACCOUNT),
        ("pb_set_approvals", ACCOUNT),
        ("pb_unlock", AS_TEXT),
        ("pb_confirm_master_password", AS_TEXT),
        ("pb_confirm_export", AS_TEXT),
        ("pb_bulk with a password", AS_TEXT),
        ("pb_switch", NOT_YET),
        ("pb_set_account_label", NOT_YET),
        ("pb_pin_status", NOT_YET),
        ("pb_pin_set", NOT_YET),
        ("pb_pin_unlock", NOT_YET),
        ("pb_pin_remove", NOT_YET),
        ("pb_biometric_status", NOT_YET),
        ("pb_biometric_enroll", NOT_YET),
        ("pb_biometric_unlock", NOT_YET),
        ("pb_biometric_remove", NOT_YET),
        ("pb_import_read", NOT_YET),
        ("pb_import_save", NOT_YET),
        ("pb_import_cancel", NOT_YET),
        ("pb_browser_profiles", NOT_YET),
        ("pb_browser_import_offer", NOT_YET),
        ("pb_browser_import", NOT_YET),
        ("pb_browser_turn_off", NOT_YET),
        ("pb_save_attachment", NOT_YET),
        ("pb_save_attachment_in", NOT_YET),
        ("pb_attach_file", NOT_YET),
        ("pb_delete_attachment", NOT_YET),
        ("pb_passkey_assert", NOT_YET),
        ("pb_passkey_create", NOT_YET),
    ] {
        assert!(refused(get(name), words), "{name}: {}", get(name));
    }
    #[cfg(target_os = "macos")]
    {
        assert_eq!(get("pb_user_key")["given"], false);
        assert_eq!(get("pb_unlock_with_key"), NOT_YET);
        assert_eq!(get("pb_confirm_approval_with_key"), NOT_YET);
    }

    // Every function is made here, or listed with why.
    let made = walked.functions();
    let mut listed: BTreeMap<String, &str> = NOT_ABOUT_A_VAULT
        .iter()
        .map(|(name, why)| ((*name).to_owned(), *why))
        .collect();
    for (name, why) in built_elsewhere() {
        assert!(
            listed.insert(name.clone(), why).is_none(),
            "{name} listed twice"
        );
    }
    for name in &made {
        assert!(
            !listed.contains_key(name) || name == "pb_open",
            "{name} is made and listed"
        );
    }
    let mut every: BTreeSet<String> = bridge_functions();
    every.extend(jni_functions().into_iter().map(|n| format!("android::{n}")));
    let covered: BTreeSet<String> = made.iter().cloned().chain(listed.keys().cloned()).collect();
    let missing: Vec<&String> = every.difference(&covered).collect();
    assert!(missing.is_empty(), "neither made nor listed: {missing:?}");
    let stale: Vec<&String> = covered.difference(&every).collect();
    assert!(
        stale.is_empty(),
        "made or listed, but not a function: {stale:?}"
    );
    assert!(every.len() > 180, "{} functions", every.len());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_same_calls_on_an_account_are_written_down() {
    let v = core_vectors();
    let email = v["account"]["salt"].as_str().unwrap().to_owned();
    let password = v["account"]["password"].as_str().unwrap().to_owned();
    let account = v["account"]["pbkdf2"].clone();
    let (url, log) =
        stand_in::stand_in_answering(vec![], &[], move |method, path| match (method, path) {
            ("POST", "/identity/accounts/prelogin") => Some((200, account["prelogin"].clone())),
            ("POST", "/identity/connect/token") => Some((
                200,
                json!({
                    "access_token": "a.b.c", "expires_in": 3600, "refresh_token": "next",
                    "token_type": "Bearer", "Key": account["protectedUserKey"],
                }),
            )),
            _ => None,
        });
    let network = Recorder::start(Mode::Record);
    let dir = folder("account");
    let app = c(dir.to_str().unwrap());
    let id;
    unsafe {
        answer(pb_open(app.as_ptr(), true));
        let (server, mail, typed) = (c(&url), c(&email), c(&password));
        let signed_in = answer(pb_sign_in(server.as_ptr(), mail.as_ptr(), typed.as_ptr()));
        assert_eq!(signed_in["step"], "done", "{signed_in}");
        id = signed_in["account"].as_str().unwrap().to_owned();
    }
    let on = On {
        id: id.clone(),
        item: stand_in::MAIL.to_owned(),
        asks: stand_in::GATE.to_owned(),
        folder: "no-such-folder".to_owned(),
        dir: dir.clone(),
    };
    let mut walked = Walked::default();
    every_call_on(&on, &mut walked);
    unsafe {
        let account = c(&id);
        walked.put("pb_sign_out", answer(pb_sign_out(account.as_ptr())));
    }
    let contacts = network.contacts();
    drop(network);
    // Requests, each to the stand-in on this computer, and none refused as
    // a local vault's.
    assert!(contacts.len() > 10, "{contacts:?}");
    let port = url.rsplit(':').next().unwrap().parse::<u16>().unwrap();
    assert!(contacts.iter().all(|c| c.port == port), "{contacts:?}");
    let asked: Vec<String> = log.lock().unwrap().iter().map(|(a, _)| a.clone()).collect();
    for wanted in ["GET /api/sync", "POST /api/ciphers", "PUT /api/ciphers/"] {
        assert!(
            asked.iter().any(|a| a.starts_with(wanted)),
            "{wanted}: {asked:?}"
        );
    }
    for (name, answer) in &walked.answers {
        assert_ne!(answer["local"], true, "{name}: {answer}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
