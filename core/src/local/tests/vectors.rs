//! Everything in the vectors: each key and file read and made, and each
//! file refused for its own reason.

use std::collections::BTreeSet;
use std::io::{Cursor, Read};

use argon2::Params;
use zeroize::Zeroizing;

use super::super::keys::{body_key, header_key, stretched};
use super::*;
use crate::crypto::{decrypt_file, EncString};
use crate::kdf::{Kdf, MasterKey};

/// Each vault in the vectors, and its saves.
fn vaults() -> [(&'static Value, Vec<&'static Value>); 4] {
    let v = vectors();
    [
        (&v["vault"], vec![&v["vault"]]),
        (
            &v["saves"],
            vec![&v["saves"]["save3"], &v["saves"]["save4"]],
        ),
        (&v["newPassword"], vec![&v["newPassword"]["save5"]]),
        (&v["password"], vec![&v["password"]["save1"]]),
    ]
}

fn settings(v: &Value) -> Settings {
    let number = |name: &str| v[name].as_u64().unwrap();
    Settings::checked(
        number("kdf"),
        number("kdfIterations"),
        number("kdfMemory"),
        number("kdfParallelism"),
    )
    .unwrap()
}

fn new_password(v: &Value) -> NewMasterPassword {
    NewMasterPassword::for_setting(text(v).as_bytes()).unwrap()
}

/// Every type 2 string in a JSON text, as it's written, in order.
fn type_2_strings(json: &str) -> Vec<EncString> {
    let mut strings = Vec::new();
    json::replace_strings(json, Zeroizing::default(), |says| {
        if let Ok(value @ EncString::Aes { .. }) = EncString::parse(says) {
            strings.push(value);
        }
        Ok::<_, ()>(None)
    })
    .unwrap();
    strings
}

fn ivs(json: &str) -> Vec<[u8; 16]> {
    let iv = |value| match value {
        EncString::Aes { iv, .. } => iv,
        EncString::Rsa { .. } => panic!("not type 2"),
    };
    type_2_strings(json).into_iter().map(iv).collect()
}

/// What every type 2 string under `key` in an entry of the body opens to, by
/// where it is in it, as the vectors give it.
fn opened_strings(
    entry: &Value,
    at: &str,
    key: &SymmetricKey,
    found: &mut serde_json::Map<String, Value>,
) {
    let inside = |name: &str| match at {
        "" => name.to_owned(),
        _ => format!("{at}.{name}"),
    };
    match entry {
        Value::String(s) if s.starts_with("2.") && !at.ends_with(".key") => {
            let plain = EncString::parse(s).unwrap().decrypt_string(key).unwrap();
            assert!(found.insert(at.to_owned(), plain.as_str().into()).is_none());
        }
        Value::Object(fields) => {
            for (name, value) in fields {
                opened_strings(value, &inside(name), key, found);
            }
        }
        Value::Array(values) => {
            for (i, value) in values.iter().enumerate() {
                opened_strings(value, &inside(&i.to_string()), key, found);
            }
        }
        _ => {}
    }
}

/// Every value in a body opens to what the vectors say, with nothing more
/// in either.
fn opens_to(body: &Body, key: &SymmetricKey, opens: &Value) {
    let json: Value = serde_json::from_str(body.text()).unwrap();
    let mut all = serde_json::Map::new();
    let mut add = |id: &str, entry: &Value| {
        let mut found = serde_json::Map::new();
        opened_strings(entry, "", key, &mut found);
        all.insert(id.to_owned(), found.into());
    };
    add("vault", &serde_json::json!({ "name": json["name"] }));
    for list in ["folders", "ciphers"] {
        for entry in json[list].as_array().unwrap() {
            add(text(&entry["id"]), entry);
        }
    }
    assert_eq!(&Value::Object(all), opens);
}

#[test]
fn the_format_is_the_vectors() {
    let format = &vectors()["format"];
    assert_eq!(b64(&format["signature"]), SIGNATURE);
    assert_eq!(format["version"], VERSION);
    let limits = &format["limits"];
    assert_eq!(limits["number"], MOST_NUMBER);
    assert_eq!(limits["headerBytes"], MOST_HEADER);
    assert_eq!(limits["bodyBytes"], MOST_BODY);
    assert_eq!(limits["filesBytes"], MOST_FILES);
    assert_eq!(limits["items"], MOST_ITEMS as u64);
    assert_eq!(limits["itemBytes"], MOST_ITEM as u64);

    let written = settings(&format["kdfWritten"]);
    assert_eq!(written, Settings::WRITTEN);
    assert_eq!(
        (
            written.memory_mib(),
            written.iterations(),
            written.parallelism()
        ),
        (64, 6, 4)
    );
    let range = |r: std::ops::RangeInclusive<u64>| serde_json::json!([r.start(), r.end()]);
    let numbers = &format["headerNumbers"];
    assert_eq!(numbers["saved"], range(1..=MOST_NUMBER));
    assert_eq!(numbers["kdf"], range(keys::ARGON2ID..=keys::ARGON2ID));
    assert_eq!(numbers["kdfIterations"], range(Settings::ITERATIONS));
    assert_eq!(numbers["kdfMemory"], range(Settings::MEMORY_MIB));
    assert_eq!(numbers["kdfParallelism"], range(Settings::PARALLELISM));
    assert_eq!(numbers["filesLength"], range(0..=MOST_FILES));
    let body = range(LEAST_ENCRYPTED..=MOST_BODY - 15);
    assert_eq!(numbers["bodyLength"], body);
    assert!(is_encrypted_length(LEAST_ENCRYPTED) && is_encrypted_length(MOST_BODY - 15));
}

#[test]
fn every_key_is_the_vectors() {
    for (v, _) in vaults() {
        let password = MasterPassword::for_opening(text(&v["password"]).as_bytes()).unwrap();
        assert_eq!(password.nfc().as_bytes(), b64(&v["passwordBytes"]));
        let salt: [u8; 16] = array(&v["salt"]);
        assert_eq!(Sha256::digest(salt)[..], b64(&v["argon2Salt"]));
        let settings = settings(v);

        // The master key, from the function accounts use and from the one
        // that has its memory reserved.
        let kdf = Kdf::Argon2id {
            iterations: settings.iterations(),
            memory_mib: settings.memory_mib(),
            parallelism: settings.parallelism(),
        };
        let master = MasterKey::derive_salted(password.nfc(), &salt, &kdf).unwrap();
        assert_eq!(master.bytes()[..], b64(&v["masterKey"]));
        let params = Params::new(
            settings.memory_mib() * 1024,
            settings.iterations(),
            settings.parallelism(),
            Some(32),
        )
        .unwrap();
        let mut memory = memory::Memory::reserve(params.block_count()).unwrap();
        let reserved =
            MasterKey::derive_salted_in(password.nfc(), &salt, params, memory.blocks()).unwrap();
        assert_eq!(reserved.bytes(), master.bytes());

        let stretched = stretched(&password, &salt, settings).unwrap();
        assert_eq!(stretched, key(&v["stretchedKey"]));
        let user_key = key(&v["userKey"]);
        let wrapped = stretched.encrypt_with_iv(&user_key.to_bytes(), array(&v["keyIv"]));
        assert_eq!(wrapped.to_string(), text(&v["key"]));
        assert_eq!(wrapped.decrypt_key(&stretched).unwrap(), user_key);
        assert_eq!(header_key(&user_key)[..], b64(&v["headerKey"]));
        assert_eq!(body_key(&user_key), key(&v["bodyKey"]));
    }
}

#[test]
fn every_file_is_read() {
    for (v, saves) in vaults() {
        for save in saves {
            let file = b64(&save["file"]);
            let user_key = key(&v["userKey"]);
            let mut checked = read(&file).unwrap();
            let header = checked.header().clone();
            assert_eq!(header.text(), text(&save["header"]));
            assert_eq!(header.vault_id(), text(&v["vaultId"]));
            assert_eq!(header.saved(), save["saved"].as_u64().unwrap());
            assert_eq!(header.settings(), settings(v));
            assert_eq!(header.key(), text(&v["key"]));

            let password = text(&v["password"]).as_bytes();
            let with_password = checked
                .open(&MasterPassword::for_opening(password).unwrap())
                .unwrap();
            let with_key = checked.open_with_key(&user_key).unwrap();
            for opened in [with_password, with_key] {
                assert_eq!(opened.body.text(), text(&save["bodyText"]));
                assert_eq!(opened.vault.user_key(), &user_key);
                assert_eq!(opened.vault.vault_id(), header.vault_id());
                assert_eq!(opened.vault.saved(), header.saved());
                assert_eq!(opened.vault.settings(), header.settings());
                opens_to(&opened.body, &user_key, &save["opens"]);
            }
        }
    }
}

#[test]
fn every_file_is_made_byte_for_byte() {
    for (v, saves) in vaults() {
        for save in saves {
            let saved = save["saved"].as_u64().unwrap();
            let mut random = Fixed {
                vault_id: None,
                salt: Some(array(&v["salt"])),
                user_key: Some(key(&v["userKey"])),
                ivs: [array(&v["keyIv"]), array(&save["bodyIv"])].into(),
            };
            let vault = Unlocked::keyed(
                text(&v["vaultId"]).to_owned(),
                saved - 1,
                settings(v),
                &new_password(&v["password"]),
                &mut random,
            )
            .unwrap();
            let body = body(text(&save["bodyText"])).unwrap();
            let made = vault.save_from(&body, &mut random).unwrap();
            let file = bytes(&made.file);
            assert_eq!(made.vault.saved(), saved);
            assert_eq!(file, b64(&save["file"]));
            let header = START + text(&save["header"]).len();
            let checksum = header + CHECKSUM;
            assert_eq!(&file[START..header], text(&save["header"]).as_bytes());
            assert_eq!(file[header..checksum], b64(&save["checksum"]));
            assert_eq!(
                file[checksum..checksum + MAC],
                b64(&save["headerMac"]),
                "the header's MAC"
            );
        }
    }
}

#[test]
fn a_new_vault_gets_the_settings_version_1_writes() {
    let v = &vectors()["vault"];
    let mut random = Fixed {
        vault_id: Some(text(&v["vaultId"]).to_owned()),
        salt: Some(array(&v["salt"])),
        user_key: Some(key(&v["userKey"])),
        ivs: [array(&v["keyIv"]), array(&v["bodyIv"])].into(),
    };
    let vault = Unlocked::create_from(&new_password(&v["password"]), &mut random).unwrap();
    assert_eq!(vault.saved(), 0);
    let body = body(text(&v["bodyText"])).unwrap();
    let made = vault.save_from(&body, &mut random).unwrap();
    // The vectors' vault was saved 12 times, and this is its first.
    let header = text(&v["header"]).replace("\"saved\":12,", "\"saved\":1,");
    assert_eq!(
        bytes(&made.file),
        file_of(
            header.as_bytes(),
            &b64(&v["file"])[START + text(&v["header"]).len() + CHECKSUM + MAC..],
            &key(&v["userKey"])
        )
    );
}

#[test]
fn a_new_master_password_is_the_vectors_byte_for_byte() {
    let v = &vectors()["newPassword"];
    let save = &v["save5"];
    let saves = &vectors()["saves"];
    let old = open(
        &b64(&saves["save4"]["file"]),
        text(&saves["password"]).as_bytes(),
    )
    .unwrap();

    // The wrapped key's IV, each value's in order, then the body's.
    let mut fixed = vec![array(&v["keyIv"])];
    fixed.extend(ivs(text(&save["bodyText"])));
    fixed.push(array(&save["bodyIv"]));
    let mut random = Fixed {
        vault_id: None,
        salt: Some(array(&v["salt"])),
        user_key: Some(key(&v["userKey"])),
        ivs: fixed.into(),
    };
    let (vault, body) = old
        .vault
        .change_password_from(&old.body, &new_password(&v["password"]), &mut random)
        .unwrap();
    assert_eq!(body.text(), text(&save["bodyText"]));
    assert_eq!(vault.settings(), settings(v));
    assert_eq!(vault.vault_id(), old.vault.vault_id());
    assert_eq!(vault.saved(), 4, "changing it isn't a save");
    let made = vault.save_from(&body, &mut random).unwrap();
    assert_eq!(bytes(&made.file), b64(&save["file"]));

    // The old key opens none of it.
    for value in type_2_strings(body.text()) {
        assert!(value.decrypt(old.vault.user_key()).is_err());
        assert!(value.decrypt(vault.user_key()).is_ok());
    }
    assert_eq!(
        open_with_key(&b64(&save["file"]), old.vault.user_key()).unwrap_err(),
        FileError::Changed
    );
    opens_to(&body, vault.user_key(), &saves["save4"]["opens"]);
}

#[test]
fn a_new_master_password_wraps_each_attachments_key_again() {
    let v = &vectors()["vault"];
    let old = open_with_key(&b64(&v["file"]), &key(&v["userKey"])).unwrap();
    let new = new_password(&vectors()["newPassword"]["password"]);
    let (vault, body) = old.vault.change_password(&old.body, &new).unwrap();
    opens_to(&body, vault.user_key(), &v["opens"]);
    let json: Value = serde_json::from_str(body.text()).unwrap();
    let listed = json["ciphers"][0]["attachments"].as_array().unwrap();
    for (entry, wanted) in listed.iter().zip(v["attachments"].as_array().unwrap()) {
        let wrapped = EncString::parse(text(&entry["key"])).unwrap();
        assert_eq!(
            wrapped.decrypt_key(vault.user_key()).unwrap(),
            key(&wanted["key"])
        );
        assert!(wrapped.decrypt(old.vault.user_key()).is_err());
    }
    // Nothing but its values changed, and every IV is new.
    let blank = |text: &str| {
        json::replace_strings(text, Zeroizing::default(), |says| {
            Ok::<_, ()>(says.starts_with("2.").then(String::new))
        })
        .unwrap()
    };
    assert_eq!(*blank(body.text()), *blank(old.body.text()));
    let mut all = ivs(old.body.text());
    all.extend(ivs(body.text()));
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());

    // And it's saved, and opens, with the new password only.
    let file = bytes(&vault.save(&body).unwrap().file);
    let opened = open(&file, new.password().nfc().as_bytes()).unwrap();
    assert_eq!(opened.body.text(), body.text());
    assert_eq!(opened.vault.saved(), 13);
    assert_eq!(
        open(&file, text(&v["password"]).as_bytes()).unwrap_err(),
        WRONG_PASSWORD
    );
}

/// Reads all of an attachment in pieces of a few bytes.
fn read_attachment(checked: &mut Checked<Cursor<&[u8]>>, at: &Attachment) -> Option<Vec<u8>> {
    let mut source = checked.attachment(at).unwrap()?;
    let mut all = Vec::new();
    let mut piece = [0u8; 7];
    loop {
        match source.read(&mut piece).unwrap() {
            0 => return Some(all),
            read => all.extend_from_slice(&piece[..read]),
        }
    }
}

#[test]
fn a_backup_is_read_made_and_still_opens_when_its_cut_off() {
    let v = &vectors()["vault"];
    let user_key = key(&v["userKey"]);
    let wanted = v["attachments"].as_array().unwrap();
    let backup = b64(&v["backup"]);

    let mut checked = read(&backup).unwrap();
    let opened = checked.open_with_key(&user_key).unwrap();
    assert_eq!(opened.body.text(), text(&v["bodyText"]));
    let files = placed(&opened).unwrap();
    assert_eq!(files.len(), wanted.len());
    for (file, wanted) in files.iter().zip(wanted) {
        assert_eq!(file.id.unwrap().as_str(), text(&wanted["id"]));
        let encrypted = read_attachment(&mut checked, file).unwrap();
        assert_eq!(encrypted, b64(&wanted["encrypted"]));
        assert_eq!(
            *decrypt_file(encrypted, &key(&wanted["key"])).unwrap(),
            b64(&wanted["plain"])
        );
        let made = {
            let mut plain = &b64(&wanted["plain"])[..];
            let mut file = crate::crypto::FileToEncrypt::with_room(plain.len()).unwrap();
            while file.read_from(&mut plain, 64).unwrap() > 0 {}
            file.encrypt_with_iv(&key(&wanted["key"]), array(&wanted["iv"]))
        };
        assert_eq!(made, b64(&wanted["encrypted"]));
    }

    // Made from the app's own vault, which has no attachments in it, and
    // from a backup, whose own are left out.
    for vault in [b64(&v["file"]), backup.clone()] {
        let mut checked = read(&vault).unwrap();
        let opened = checked.open_with_key(&user_key).unwrap();
        let mut out = Vec::new();
        write_backup(&mut checked, &opened, &mut out, |id| {
            let file = wanted.iter().find(|w| text(&w["id"]) == id.as_str());
            Ok(Cursor::new(b64(&file.unwrap()["encrypted"])))
        })
        .unwrap();
        assert_eq!(out, backup);
    }

    // The app's own vault: every attachment is beside it, not in it.
    let vault = open_with_key(&b64(&v["file"]), &user_key).unwrap();
    let files = placed(&vault).unwrap();
    assert!(files.iter().all(|file| file.at.is_none()));

    // Cut off in its last attachment.
    let cut = vectors()["refused"]["backupCutAt"].as_u64().unwrap() as usize;
    let mut checked = read(&backup[..cut]).unwrap();
    let opened = checked.open_with_key(&user_key).unwrap();
    assert_eq!(opened.body.text(), text(&v["bodyText"]));
    let files = placed(&opened).unwrap();
    assert_eq!(
        read_attachment(&mut checked, &files[0]),
        Some(b64(&wanted[0]["encrypted"]))
    );
    assert_eq!(files[1].at, None);
    assert_eq!(read_attachment(&mut checked, &files[1]), None);

    // One attachment's file in place of another's.
    let swapped = &vectors()["refused"]["swappedAttachments"];
    let whose = wanted.iter().find(|w| w["id"] == swapped["id"]).unwrap();
    assert!(decrypt_file(b64(&swapped["encrypted"]), &key(&whose["key"])).is_err());
}

#[test]
fn a_password_typed_three_ways_opens_its_vault_and_others_dont() {
    let v = &vectors()["password"];
    let file = b64(&v["save1"]["file"]);
    let typed = v["typed"].as_array().unwrap();
    assert_eq!(typed.len(), 3);
    for form in typed {
        let name = text(&form["name"]);
        let utf8 = b64(&form["utf8"]);
        let points: Vec<String> = std::str::from_utf8(&utf8)
            .unwrap()
            .chars()
            .map(|c| format!("{:04x}", u32::from(c)))
            .collect();
        assert_eq!(points.join(" "), text(&form["codePoints"]), "{name}");
        let password = MasterPassword::for_opening(&utf8).unwrap();
        assert_eq!(password.nfc().as_bytes(), b64(&v["passwordBytes"]));
        assert!(open(&file, &utf8).is_ok(), "{name}");
        // Without NFC, as an account's is used.
        let settings = settings(v);
        let as_typed = MasterKey::derive_salted(
            std::str::from_utf8(&utf8).unwrap(),
            &b64(&v["salt"]),
            &Kdf::Argon2id {
                iterations: settings.iterations(),
                memory_mib: settings.memory_mib(),
                parallelism: settings.parallelism(),
            },
        )
        .unwrap();
        assert_eq!(as_typed.bytes()[..], b64(&form["masterKeyWithoutNfc"]));
        assert_eq!(
            as_typed.bytes()[..] == b64(&v["masterKey"]),
            form["sameWithoutNfc"].as_bool().unwrap(),
            "{name}"
        );
        // It may be set, typed any of these ways.
        assert!(NewMasterPassword::for_setting(&utf8).is_ok(), "{name}");
    }
    let others = v["others"].as_array().unwrap();
    assert_eq!(others.len(), 4);
    for other in others {
        assert_eq!(
            open(&file, &b64(&other["utf8"])).unwrap_err(),
            WRONG_PASSWORD,
            "{}",
            other["name"]
        );
    }
}

#[test]
fn every_file_that_must_be_refused_is_for_its_own_reason() {
    let refused = &vectors()["refused"];
    let password = text(&vectors()["saves"]["password"]);
    let user_key = key(&vectors()["saves"]["userKey"]);
    let cases = refused["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 38);
    let mut with_key = 0;
    for case in cases {
        let name = text(&case["name"]);
        let file = b64(&case["file"]);
        let password = case["password"].as_str().unwrap_or(password);
        let wanted = because(&case["because"]);
        assert_eq!(
            open(&file, password.as_bytes()).unwrap_err(),
            wanted,
            "{name}"
        );
        // Everything but these three needs no key, and is said before one
        // is asked for. (The body is under the wrong key, with its hash
        // right, so only opening it says so.)
        let after_the_key = matches!(wanted, FileError::WrongPassword { .. } | FileError::Changed)
            || name == "bodyUnderTheUserKey";
        assert_eq!(
            read(&file).err(),
            (!after_the_key).then_some(wanted),
            "{name}"
        );
        if let Some(because_key) = case.get("alsoWithUserKey") {
            assert_eq!(
                open_with_key(&file, &user_key).unwrap_err(),
                because(because_key),
                "{name}, with the user key"
            );
            with_key += 1;
        }
    }
    assert_eq!(with_key, 2);
}

#[test]
fn every_header_that_must_be_refused_is_for_its_own_reason() {
    let refused = &vectors()["refused"];
    let (user_key, header, body) = small();
    // The file these are in, with save 4's own header, is save 4.
    assert_eq!(
        file_of(header.as_bytes(), &body, &user_key),
        b64(&vectors()["saves"]["save4"]["file"])
    );
    let headers = refused["headers"].as_array().unwrap();
    assert_eq!(headers.len(), 91);
    let mut fields = BTreeSet::new();
    for case in headers {
        let what = format!("{} as {}", case["field"], case["number"]);
        let file = file_of(text(&case["header"]).as_bytes(), &body, &user_key);
        let wanted = because(&case["because"]);
        // Before any password: the same with one, and with the user key.
        assert_eq!(read(&file).err(), Some(wanted), "{what}");
        let password = text(&vectors()["saves"]["password"]).as_bytes();
        assert_eq!(open(&file, password).unwrap_err(), wanted, "{what}");
        assert_eq!(
            open_with_key(&file, &user_key).unwrap_err(),
            wanted,
            "{what}"
        );
        fields.insert(text(&case["field"]));
    }
    assert_eq!(fields.len(), 7);
}

#[test]
fn a_file_cut_short_is_refused_before_a_password() {
    let file = b64(&vectors()["saves"]["save4"]["file"]);
    let cuts = vectors()["refused"]["cutAt"].as_array().unwrap();
    assert_eq!(cuts.len(), 14);
    for cut in cuts {
        let at = cut.as_u64().unwrap() as usize;
        let wanted = if at < 8 {
            FileError::NotAVault
        } else {
            FileError::NotWhole
        };
        assert_eq!(read(&file[..at]).err(), Some(wanted), "cut to {at}");
    }
}

#[test]
fn the_largest_numbers_open_and_the_vault_cant_be_saved_again() {
    let v = &vectors()["largestNumbers"];
    let (user_key, _, small_body) = small();
    let file = b64(&v["file"]);
    let header = Header::parse(text(&v["header"]).as_bytes()).unwrap();
    assert_eq!(header.text(), text(&v["header"]));
    assert_eq!(
        file_of(header.text().as_bytes(), &small_body, &user_key),
        file
    );
    let mut made = write::head(&header.text(), &user_key).unwrap();
    made.extend_from_slice(&small_body);
    assert_eq!(made, file);

    let mut checked = read(&file).unwrap();
    let opened = checked.open_with_key(&user_key).unwrap();
    assert_eq!(opened.vault.saved(), v["saved"].as_u64().unwrap());
    assert_eq!(opened.vault.saved(), MOST_NUMBER);
    assert_eq!(opened.vault.settings(), settings(v));
    assert_eq!(header.files_length, v["filesLength"].as_u64().unwrap());
    // No list adds up to 2 GiB here, so there's no telling where any
    // attachment is, and the items still open.
    assert_eq!(placed(&opened), None);

    // No save, and no new password, which is a save. Said before either
    // makes anything: there's nothing random to make it with.
    let mut random = Fixed::default();
    assert_eq!(
        opened
            .vault
            .save_from(&opened.body, &mut random)
            .unwrap_err(),
        FileError::NoMoreSaves
    );
    let new = new_password(&vectors()["newPassword"]["password"]);
    assert_eq!(
        opened
            .vault
            .change_password_from(&opened.body, &new, &mut random)
            .unwrap_err(),
        FileError::NoMoreSaves
    );
    assert_eq!(opened.vault.saved(), MOST_NUMBER);

    // The save before it is the last.
    let mut header = header;
    header.saved = MOST_NUMBER - 1;
    header.files_length = 0;
    let last = Unlocked::of(&header, &user_key).save(&opened.body).unwrap();
    assert_eq!(last.vault.saved(), MOST_NUMBER);
    let file = bytes(&last.file);
    let mut checked = read(&file).unwrap();
    let opened = checked.open_with_key(&user_key).unwrap();
    assert_eq!(
        opened.vault.save(&opened.body).unwrap_err(),
        FileError::NoMoreSaves
    );
    // A backup of it isn't a save.
    let mut backup = Vec::new();
    write_backup(&mut checked, &opened, &mut backup, |_| Ok(std::io::empty())).unwrap();
    assert_eq!(backup, file);
}

#[test]
fn what_a_later_version_wrote_is_kept() {
    let v = &vectors()["laterVersion"];
    let saves = &vectors()["saves"];
    let file = b64(&v["file"]);
    let opened = open(&file, text(&saves["password"]).as_bytes()).unwrap();
    assert_eq!(opened.body.text(), text(&v["bodyText"]));
    opens_to(&opened.body, opened.vault.user_key(), &v["opens"]);
    let mut header = read(&file).unwrap().header().clone();
    assert_eq!(header.text(), text(&v["header"]));
    header.saved -= 1;
    let mut random = Fixed {
        vault_id: None,
        salt: None,
        user_key: None,
        ivs: [array(&v["bodyIv"])].into(),
    };
    let made = Unlocked::of(&header, opened.vault.user_key())
        .save_from(&opened.body, &mut random)
        .unwrap();
    assert_eq!(bytes(&made.file), file);

    // A new password keeps all of it, encrypting again what's in it too.
    let new = new_password(&vectors()["newPassword"]["password"]);
    let (vault, body) = opened.vault.change_password(&opened.body, &new).unwrap();
    opens_to(&body, vault.user_key(), &v["opens"]);
    let part = |text: &str| -> Value { serde_json::from_str(text).unwrap() };
    let (before, after) = (part(opened.body.text()), part(body.text()));
    assert_eq!(after["laterPart"], before["laterPart"]);
    assert!(!after["laterPart"].is_null());
    let item = |json: &Value, id: &Value| {
        let items = json["ciphers"].as_array().unwrap();
        items.iter().find(|i| &i["id"] == id).unwrap().clone()
    };
    assert_eq!(item(&after, &v["edited"])["laterFlag"], true);
    let unknown = item(&after, &v["unknownKind"]);
    assert_eq!(unknown["type"], 99);
    assert_eq!(unknown["later"], item(&before, &v["unknownKind"])["later"]);
    let attachment = &item(&after, &v["edited"])["attachments"][0];
    assert_eq!(attachment["id"], v["badAttachmentId"]);
    // Its id never becomes part of a path: it can't be one.
    assert_eq!(AttachmentId::new(text(&attachment["id"])), None);
}
