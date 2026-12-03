//! The managed setting's rule, and where each computer's is read (DESIGN.md
//! in the meta repo, "The managed setting (piece 6)"): every case of the
//! rule, each form of its two words, Linux's file only while only root can
//! change it, macOS's managed preferences, Windows' key, and what a phone's
//! own code hands on.

use super::*;

const SERVER: &str = "https://vault.example.test";
const FINGERPRINT: &str = "gpfywOP9ms6QtlYF65DLr2GSIBBe-lYsna8wlVbDQYE";

fn policy(server: Option<&str>, fingerprint: Option<&str>, local: Option<&str>) -> Policy {
    Policy {
        server_url: server.map(str::to_owned),
        org_key_fingerprint: fingerprint.map(str::to_owned),
        local_vaults: local.map(str::to_owned),
    }
}

#[test]
fn managed_means_a_server_or_a_fingerprint_with_more_than_white_space() {
    assert!(!policy(None, None, None).is_managed());
    assert!(policy(Some(SERVER), None, None).is_managed());
    assert!(policy(None, Some(FINGERPRINT), None).is_managed());
    assert!(policy(Some(SERVER), Some(FINGERPRINT), None).is_managed());
    // One that isn't a server or a fingerprint the app takes still counts:
    // an administrator put it there.
    assert!(policy(Some("vault"), None, None).is_managed());
    assert!(policy(None, Some("not a fingerprint"), None).is_managed());
    // Nothing, or white space alone, isn't set.
    for blank in ["", " ", "\t\r\n", "\u{a0}"] {
        assert!(
            !policy(Some(blank), Some(blank), None).is_managed(),
            "{blank:?}"
        );
    }
    // And LocalVaults alone doesn't make a device managed.
    assert!(!policy(None, None, Some("on")).is_managed());
}

#[test]
fn the_rule_in_every_case() {
    use LocalVaults::*;
    let managed = [
        (Some(SERVER), None),
        (None, Some(FINGERPRINT)),
        (Some(SERVER), Some(FINGERPRINT)),
    ];
    for (server, fingerprint) in managed {
        for (said, wanted) in [
            (None, NotAllowed),
            (Some("on"), Allowed),
            (Some("off"), NotAllowed),
            (Some("yes"), NotAllowed),
            (Some(""), NotAllowed),
        ] {
            assert_eq!(
                policy(server, fingerprint, said).local_vaults(),
                wanted,
                "managed by {server:?} {fingerprint:?}, {said:?}"
            );
        }
    }
    for (said, wanted) in [
        (None, Allowed),
        (Some("on"), Allowed),
        (Some("off"), TurnedOff),
        (Some("no"), Allowed),
        (Some(""), Allowed),
    ] {
        assert_eq!(policy(None, None, said).local_vaults(), wanted, "{said:?}");
        // White space where the server would be isn't managing it.
        assert_eq!(
            policy(Some("  "), Some("\n"), said).local_vaults(),
            wanted,
            "{said:?}"
        );
    }
}

#[test]
fn on_and_off_ignore_white_space_at_either_end_and_case() {
    for on in [
        "on", "On", "ON", "oN", " on", "on ", "\ton\r\n", "on\n", "\u{a0}on",
    ] {
        assert_eq!(
            policy(Some(SERVER), None, Some(on)).local_vaults(),
            LocalVaults::Allowed,
            "{on:?}"
        );
    }
    for off in ["off", "Off", "OFF", "oFf", " off", "off\n", "\r\noff\t"] {
        assert_eq!(
            policy(None, None, Some(off)).local_vaults(),
            LocalVaults::TurnedOff,
            "{off:?}"
        );
    }
}

#[test]
fn anything_else_is_the_same_as_not_set() {
    for other in [
        "",
        " ",
        "o n",
        "onn",
        "o",
        "of",
        "offf",
        "of f",
        "yes",
        "no",
        "true",
        "false",
        "1",
        "0",
        "enabled",
        "allow",
        "on;",
        "\"on\"",
        "on off",
        "\u{200b}on",
        "ｏｎ",
        "ön",
    ] {
        assert_eq!(
            policy(Some(SERVER), None, Some(other)).local_vaults(),
            LocalVaults::NotAllowed,
            "managed, {other:?}"
        );
        assert_eq!(
            policy(None, None, Some(other)).local_vaults(),
            LocalVaults::Allowed,
            "not managed, {other:?}"
        );
    }
}

#[test]
fn why_not_as_the_bridge_says_it() {
    assert_eq!(LocalVaults::Allowed.why(), None);
    assert_eq!(LocalVaults::NotAllowed.why(), Some("managed"));
    assert_eq!(LocalVaults::TurnedOff.why(), Some("off"));
    assert_eq!(LocalVaults::NotRead.why(), Some("notRead"));
}

#[test]
fn a_phone_allows_nothing_until_its_own_code_hands_the_values_on_and_follows_each_change() {
    let handed = Handed::new();
    assert_eq!(handed.local_vaults(), LocalVaults::NotRead);
    // No MDM: nothing set.
    handed.hand_on(Policy::default());
    assert_eq!(handed.local_vaults(), LocalVaults::Allowed);
    // The MDM sets the server, then local_vaults, then takes local_vaults away.
    handed.hand_on(policy(Some(SERVER), None, None));
    assert_eq!(handed.local_vaults(), LocalVaults::NotAllowed);
    handed.hand_on(policy(Some(SERVER), None, Some("on")));
    assert_eq!(handed.local_vaults(), LocalVaults::Allowed);
    handed.hand_on(policy(Some(SERVER), Some(FINGERPRINT), None));
    assert_eq!(handed.local_vaults(), LocalVaults::NotAllowed);
    // Only off, on a phone nothing else manages.
    handed.hand_on(policy(None, None, Some("off")));
    assert_eq!(handed.local_vaults(), LocalVaults::TurnedOff);
}

#[test]
fn the_unit_tests_read_their_own_never_this_computers() {
    // Nothing given on this thread: nothing set, whatever this computer has.
    assert_eq!(local_vaults(), LocalVaults::Allowed);
    test_hooks::given_here(policy(Some(SERVER), None, None));
    assert_eq!(local_vaults(), LocalVaults::NotAllowed);
    // Another thread doesn't see this one's.
    assert_eq!(
        std::thread::spawn(local_vaults).join().unwrap(),
        LocalVaults::Allowed
    );
    test_hooks::given_here(Policy::default());
    assert_eq!(local_vaults(), LocalVaults::Allowed);
}

#[test]
fn reads_without_failing() {
    // CI's machines have no policy; a managed one would show here.
    eprintln!("the managed server: {:?}", server());
    eprintln!(
        "an organization key fingerprint set: {}",
        organization_key().is_some()
    );
    #[cfg(not(phone))]
    eprintln!("local vaults here: {:?}", os::policy().local_vaults());
}

/// A file of the test's own, under the system's temporary folder.
#[cfg(unix)]
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "pb-core-managed-{name}-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[cfg(unix)]
#[test]
fn linux_reads_its_policy_file_only_while_only_its_owner_can_change_it() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let dir = scratch("policy");
    let file = dir.join("policy.json");
    std::fs::write(
        &file,
        format!(r#"{{"ServerUrl": "{SERVER}", "LocalVaults": "on", "OrgKeyFingerprint": 7}}"#),
    )
    .unwrap();
    let mode = |mode: u32| {
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap();
    };
    // SAFETY: getuid has no preconditions and can't fail.
    let me = unsafe { libc::getuid() };
    let read = |path: &std::path::Path, owner: u32| {
        policy_file::read(path, owner).map(|values| {
            (
                policy_file::text(&values, "ServerUrl"),
                policy_file::text(&values, "LocalVaults"),
                policy_file::text(&values, "OrgKeyFingerprint"),
            )
        })
    };
    let whole = Some((Some(SERVER.to_owned()), Some("on".to_owned()), None));
    for readable in [0o644, 0o600, 0o640, 0o444] {
        mode(readable);
        // Read, with a value that isn't text left out.
        assert_eq!(read(&file, me), whole, "{readable:o}");
    }
    mode(0o644);
    // Owned by someone other than the owner it must have: this test's file
    // isn't root's, which the app asks for.
    assert_ne!(
        me, 0,
        "run as root, this can't show a file root doesn't own"
    );
    assert_eq!(read(&file, 0), None);
    assert_eq!(read(&file, me + 1), None);
    // Writable by its group, or by anyone else.
    for writable in [0o664, 0o646, 0o666, 0o624, 0o642] {
        mode(writable);
        assert_eq!(read(&file, me), None, "{writable:o}");
    }
    // A link is followed, and what it reaches is what's checked.
    let link = dir.join("link.json");
    symlink(&file, &link).unwrap();
    mode(0o644);
    assert_eq!(read(&link, me), whole);
    mode(0o664);
    assert_eq!(read(&link, me), None);
    // Nothing there, a folder, and a file that isn't JSON.
    assert_eq!(read(&dir.join("none.json"), me), None);
    assert_eq!(read(&dir, me), None);
    mode(0o644);
    std::fs::write(&file, "LocalVaults=on").unwrap();
    assert_eq!(read(&file, me), None);
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(target_os = "linux")]
#[test]
fn linux_reads_the_file_the_install_script_writes() {
    assert_eq!(os::path(), "/etc/passbundle/policy.json");
}

#[cfg(target_os = "macos")]
#[test]
fn macos_reads_the_agents_managed_preferences_and_only_their_strings() {
    let dir = scratch("plist");
    let file = dir.join("com.passbundle.agent.plist");
    let mut values = plist::Dictionary::new();
    values.insert("ServerUrl".into(), plist::Value::String(SERVER.into()));
    values.insert("LocalVaults".into(), plist::Value::String("On".into()));
    values.insert("OrgKeyFingerprint".into(), plist::Value::Boolean(true));
    plist::Value::Dictionary(values).to_file_xml(&file).unwrap();
    let read = preferences::read(&file).unwrap();
    assert_eq!(
        preferences::text(&read, "ServerUrl").as_deref(),
        Some(SERVER)
    );
    assert_eq!(
        preferences::text(&read, "LocalVaults").as_deref(),
        Some("On")
    );
    // A yes or no where a fingerprint goes is none, and so is one not there.
    assert_eq!(preferences::text(&read, "OrgKeyFingerprint"), None);
    assert_eq!(preferences::text(&read, "Other"), None);
    // `<true/>` for LocalVaults isn't `on`.
    let mut values = plist::Dictionary::new();
    values.insert("ServerUrl".into(), plist::Value::String(SERVER.into()));
    values.insert("LocalVaults".into(), plist::Value::Boolean(true));
    plist::Value::Dictionary(values).to_file_xml(&file).unwrap();
    let read = preferences::read(&file).unwrap();
    let as_read = Policy {
        server_url: preferences::text(&read, "ServerUrl"),
        org_key_fingerprint: preferences::text(&read, "OrgKeyFingerprint"),
        local_vaults: preferences::text(&read, "LocalVaults"),
    };
    assert_eq!(as_read.local_vaults(), LocalVaults::NotAllowed);
    // A plist that isn't a dictionary, and a file that isn't a plist.
    plist::Value::Array(vec![plist::Value::String("on".into())])
        .to_file_xml(&file)
        .unwrap();
    assert!(preferences::read(&file).is_none());
    std::fs::write(&file, "LocalVaults=on").unwrap();
    assert!(preferences::read(&file).is_none());
    // The device's managed preferences, which macOS writes as root from an
    // MDM's profile: never the person's own.
    assert_eq!(
        os::path(),
        "/Library/Managed Preferences/com.passbundle.agent.plist"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(windows)]
#[test]
fn windows_reads_the_machines_policy_key() {
    // Under HKEY_LOCAL_MACHINE (os::value), where only administrators and
    // SYSTEM write: the key the install script writes ServerUrl in.
    assert_eq!(os::key(), r"SOFTWARE\Policies\PassBundle\Agent");
}
