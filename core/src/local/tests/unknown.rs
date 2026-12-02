//! What this version doesn't know in a vault, kept byte for byte through
//! every kind of change (items.rs, `merged`; edit.rs): the vectors' later
//! version (`laterPart`, `laterFlag`, `login.laterValue`, and an item of
//! kind 99), and an item with parts a later version added in every place
//! one could go: the item, its login, and the entries of its lists.

use serde_json::Value;
use zeroize::Zeroizing;

use super::super::*;
use super::merging::item_text_of;
use super::vault::{made, typed, vectors_vault, NEW_COMPOSED};
use super::{text, vectors};
use crate::crypto::{EncString, SymmetricKey};
use crate::vault::ItemDraft;

/// `text` with each type 2 string in it opened, every other byte as it was:
/// what's compared once a new master password has encrypted them again.
fn opened(text: &str, key: &SymmetricKey) -> String {
    let room = Zeroizing::new(String::new());
    let replaced: std::result::Result<_, ()> =
        super::super::json::replace_strings(text, room, |says| {
            if !super::super::change::is_type_2(says) {
                return Ok(None);
            }
            let plain = EncString::parse(says).unwrap().decrypt_string(key).unwrap();
            Ok(Some(format!("opened:{}", plain.as_str())))
        });
    replaced.unwrap().to_string()
}

/// What's in `text` between `start` and the end of the JSON value that
/// follows it, as written: a member's own bytes.
fn member<'a>(text: &'a str, name: &str) -> &'a str {
    let start = text
        .find(&format!("\"{name}\":"))
        .unwrap_or_else(|| panic!("{name} in {text}"));
    let value = &text[start + name.len() + 3..];
    let mut stream =
        serde_json::Deserializer::from_str(value).into_iter::<&serde_json::value::RawValue>();
    let raw = stream.next().unwrap().unwrap();
    &text[start..start + name.len() + 3 + raw.get().len()]
}

#[test]
fn the_later_versions_parts_are_kept_through_each_kind_of_change() {
    let later = &vectors()["laterVersion"];
    let edited = text(&later["edited"]);
    let unknown = text(&later["unknownKind"]);
    let (sandbox, local, mut vault) = vectors_vault("laterVersion");
    let body = vault.body_text().unwrap().to_owned();
    let item = item_text_of(&vault, edited);
    let kept_parts = [
        member(&body, "laterPart").to_owned(),
        member(&item, "laterFlag").to_owned(),
        member(&item, "laterValue").to_owned(),
        member(&item, "attachments").to_owned(),
    ];
    let other = item_text_of(&vault, unknown);
    let still = |vault: &LocalVault, what: &str| {
        let body = vault.body_text().unwrap();
        let item = item_text_of(vault, edited);
        assert_eq!(member(body, "laterPart"), kept_parts[0], "{what}");
        for part in &kept_parts[1..] {
            assert!(item.contains(part.as_str()), "{what}: {part} in {item}");
        }
        assert_eq!(item_text_of(vault, unknown), other, "{what}");
    };
    // An edit: a new password.
    let draft = |vault: &LocalVault| ItemDraft::of(vault.vault().unwrap().item(edited).unwrap());
    let mut edit = draft(&vault);
    edit.password = Some(Zeroizing::new("a new one".into()));
    vault.save(Some(edited), &edit).unwrap();
    still(&vault, "an edit");
    assert_eq!(
        vault
            .vault()
            .unwrap()
            .item(edited)
            .unwrap()
            .password
            .as_deref()
            .map(|p| p.as_str()),
        Some("a new one")
    );
    // An edit that changes nothing, a favorite, a folder, a folder's new
    // name, and the folder deleted.
    vault.save(Some(edited), &draft(&vault)).unwrap();
    still(&vault, "no change");
    let mut favorite = draft(&vault);
    favorite.favorite = true;
    vault.save(Some(edited), &favorite).unwrap();
    still(&vault, "a favorite");
    let folder = vault.create_folder("Work").unwrap();
    let mut moved = draft(&vault);
    moved.folder_id = Some(folder.clone());
    vault.save(Some(edited), &moved).unwrap();
    still(&vault, "into a folder");
    vault.rename_folder(&folder, "Office").unwrap();
    still(&vault, "the folder renamed");
    vault.delete_folder(&folder).unwrap();
    still(&vault, "the folder deleted");
    assert_eq!(vault.vault().unwrap().item(edited).unwrap().folder_id, None);
    // A change merged with another handle's: the other's item is new.
    let key = vault.user_key().unwrap().clone();
    let mut other_handle = LocalVault::locked(&local, vault.id().clone());
    other_handle.unlock_with_key(&key).unwrap();
    other_handle
        .save(None, &super::vault::login("Elsewhere", "pw"))
        .unwrap();
    let mut again = draft(&vault);
    again.password = Some(Zeroizing::new("merged".into()));
    vault.save(Some(edited), &again).unwrap();
    still(&vault, "merged");
    // A new master password: every byte the same once each type 2 string
    // is opened, the body's own parts and the later kind's item included.
    let before = vault.body_text().unwrap().to_owned();
    vault
        .change_password(&typed_saves(), NEW_COMPOSED.as_bytes())
        .unwrap();
    let new_key = vault.user_key().unwrap().clone();
    assert_eq!(
        opened(vault.body_text().unwrap(), &new_key),
        opened(&before, &key)
    );
    assert_ne!(vault.body_text().unwrap(), before);
    // Opened again from the disk.
    vault.lock();
    vault.unlock(NEW_COMPOSED.as_bytes()).unwrap();
    assert_eq!(
        opened(vault.body_text().unwrap(), &new_key),
        opened(&before, &key)
    );
    drop(sandbox);
}

/// `saves`' master password, which the later version's file is under.
fn typed_saves() -> Vec<u8> {
    super::b64(&vectors()["saves"]["passwordBytes"])
}

/// An item with parts a later version added everywhere: the item, its
/// login, and each list's entries; a number and a string written as only a
/// writer of its own would (`1.50`, `é`), which a reader that writes
/// what it read again would change.
fn rich_item(key: &SymmetricKey) -> String {
    let e = |text: &str| Value::from(key.encrypt_str(text).to_string()).to_string();
    let checksum = |uri: &str| e(&crate::vault::uri_checksum(uri));
    format!(
        concat!(
            r#"{{"id":"rich","organizationId":null,"folderId":null,"type":1,"key":null,"favorite":false,"reprompt":0,"#,
            r#""creationDate":"2026-11-20T09:00:00.000Z","revisionDate":"2026-11-20T09:00:00.000Z","deletedDate":null,"#,
            r#""archivedDate":null,"collectionIds":[],"name":{name},"notes":null,"#,
            r#""fields":[{{"name":{f1},"value":{v1},"type":0,"linkedId":null,"laterField":"x1"}},"#,
            r#"{{"name":{f2},"value":{v2},"type":1,"linkedId":null,"laterField":"x2"}}],"#,
            r#""passwordHistory":[{{"password":{old},"lastUsedDate":"2026-11-01T00:00:00.000Z","laterHistory":7}}],"#,
            r#""login":{{"username":{user},"password":{pw},"totp":null,"#,
            r#""uris":[{{"uri":{u1},"uriChecksum":{c1},"match":null,"laterUri":[1]}},"#,
            r#"{{"uri":{u2},"uriChecksum":{c2},"match":null,"laterUri":[2]}}],"#,
            r#""fido2Credentials":[{{"credentialId":{cred},"laterPasskey":true}}],"passwordRevisionDate":null,"#,
            r#""autofillOnPageLoad":null,"laterLogin":{{"deep":["kept",1.50]}}}},"#,
            r#""laterTop":"kept é escaped"}}"#
        ),
        name = e("Rich"),
        f1 = e("Kept field"),
        v1 = e("v1"),
        f2 = e("Changed field"),
        v2 = e("v2"),
        old = e("old-pw"),
        user = e("ana"),
        pw = e("pw-1"),
        u1 = e("https://a.example.test"),
        c1 = checksum("https://a.example.test"),
        u2 = e("https://b.example.test"),
        c2 = checksum("https://b.example.test"),
        cred = e("not-a-real-credential"),
    )
}

#[test]
fn parts_a_later_version_added_anywhere_in_an_item_are_kept_and_only_what_changed_is_written_again()
{
    let (_sandbox, _local, mut vault) = made();
    let key = vault.user_key().unwrap().clone();
    let rich = rich_item(&key);
    vault
        .commit_for_tests(&edit::Change::of(edit::Step {
            list: edit::List::Items,
            id: "rich".into(),
            was: None,
            now: Some(rich.clone()),
        }))
        .unwrap();
    let item = vault.vault().unwrap().item("rich").unwrap();
    assert_eq!(item.fields.len(), 2);
    let parts = |text: &str| -> Vec<String> {
        ["laterTop", "laterLogin", "fido2Credentials"]
            .iter()
            .map(|name| member(text, name).to_owned())
            .collect()
    };
    let top = parts(&rich);
    let entry = |list: &str, at: usize| -> String {
        let mut elements = Vec::new();
        super::super::json::each_element(member(&rich, list).split_once(':').unwrap().1, |e| {
            elements.push(e.to_owned());
            true
        });
        elements[at].clone()
    };
    let kept_field = entry("fields", 0);
    let kept_history = entry("passwordHistory", 0);
    let kept_uri = entry("uris", 0);

    // A new password, the second field changed, the second website gone.
    let mut draft = ItemDraft::of(item);
    draft.password = Some(Zeroizing::new("pw-2".into()));
    draft.fields[1].value = Zeroizing::new("v2 changed".into());
    draft.uris.truncate(1);
    vault.save(Some("rich"), &draft).unwrap();
    let now = item_text_of(&vault, "rich");
    assert_eq!(parts(&now), top);
    for kept in [&kept_field, &kept_history, &kept_uri] {
        assert!(now.contains(kept.as_str()), "{kept} in {now}");
    }
    // What the person changed is written as this version writes it, and
    // the old password and the old hidden value went into the history.
    assert!(!now.contains(r#""laterField":"x2""#) && !now.contains(r#""laterUri":[2]"#));
    let opened_item = vault.vault().unwrap().item("rich").unwrap();
    assert_eq!(opened_item.fields[1].value.as_str(), "v2 changed");
    assert_eq!(opened_item.uris, ["https://a.example.test"]);
    assert_eq!(opened_item.kept.password_history.len(), 3);
    // Each member it didn't change, every byte: name, username, the
    // creation date, and the rest.
    for name in ["name", "username", "creationDate", "collectionIds", "key"] {
        assert_eq!(member(&now, name), member(&rich, name), "{name}");
    }
    // A favorite: only it and the date change.
    let mut favorite = ItemDraft::of(vault.vault().unwrap().item("rich").unwrap());
    favorite.favorite = true;
    let before = now.clone();
    vault.save(Some("rich"), &favorite).unwrap();
    let after = item_text_of(&vault, "rich");
    assert_eq!(
        after
            .replace(member(&after, "revisionDate"), "")
            .replace(r#""favorite":true"#, r#""favorite":false"#),
        before.replace(member(&before, "revisionDate"), "")
    );
    // A new master password: every byte the same once opened.
    let body = vault.body_text().unwrap().to_owned();
    vault
        .change_password(&typed("composed"), NEW_COMPOSED.as_bytes())
        .unwrap();
    let new_key = vault.user_key().unwrap().clone();
    assert_eq!(
        opened(vault.body_text().unwrap(), &new_key),
        opened(&body, &key)
    );
}
