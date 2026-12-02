//! What the vectors leave to these tests: the largest body, the limits on
//! what's in one, forms and orders the vectors don't have, files that change
//! as they're read, a device without the memory, and what's never written.

use std::cell::Cell;
use std::io::{self, Cursor, Read, Seek, SeekFrom};

use argon2::Params;
use zeroize::Zeroizing;

use super::super::keys::{body_key, stretched};
use super::*;
use crate::crypto::{encrypted_file_len, EncString};
use crate::kdf::{Kdf, MasterKey};

/// A body with these items, files, and anything else, all as JSON.
fn body_with(ciphers: &str, files: &str, more: &str) -> String {
    format!(
        r#"{{"name":null,"folders":[],"ciphers":{ciphers},"removed":[],"files":{files}{more}}}"#
    )
}

fn strong(text: &str) -> NewMasterPassword {
    NewMasterPassword::for_setting(text.as_bytes()).unwrap()
}

/// Save 4's keys, saved 4 times.
fn small_vault() -> Unlocked {
    let (user_key, header, _) = small();
    Unlocked::of(&Header::parse(header.as_bytes()).unwrap(), &user_key)
}

// Limits.

#[test]
fn the_largest_body_is_saved_and_opens_and_one_byte_more_isnt() {
    let (user_key, header, _) = small();
    // The largest whose encrypted length is at most 64 MiB, and one more.
    let largest = usize::try_from(MOST_BODY).unwrap() - 15 - 49 - 1;
    assert_eq!(encrypted_file_len(largest as u64), MOST_BODY - 15);
    let filled = |length: usize| {
        let frame = body_with("[]", "[]", r#","filler":"""#);
        let mut text = Zeroizing::new(String::with_capacity(length));
        text.push_str(&frame[..frame.len() - 2]);
        text.push_str(&"a".repeat(length - frame.len()));
        text.push_str("\"}");
        assert_eq!(text.len(), length);
        text
    };

    let body = Body::new(filled(largest)).unwrap();
    let saved = small_vault().save(&body).unwrap();
    let file = bytes(&saved.file);
    let mut checked = read(&file).unwrap();
    assert_eq!(checked.header().body_length, MOST_BODY - 15);
    let opened = checked.open_with_key(&user_key).unwrap();
    assert!(opened.body.text() == body.text(), "the same 64 MiB");
    drop((checked, opened));

    // One byte more is refused as it's saved...
    let more = filled(largest + 1);
    assert_eq!(encrypted_file_len(more.len() as u64), MOST_BODY + 1);
    let more = Body::new(more);
    assert_eq!(more.unwrap_err(), FileError::TooLarge);
    // ...and as it's opened, with all of it there: from the header alone,
    // which is under a right checksum and MAC.
    let mut header = Header::parse(header.as_bytes()).unwrap();
    let said = |header: &Header| {
        let mut source = Sparse {
            start: file_of(header.text().as_bytes(), &[], &user_key),
            length: 0,
            at: 0,
            read: Cell::new(0),
        };
        source.length = source.start.len() as u64 + header.body_length;
        let most = source.start.len() as u64;
        let refused = Checked::read(&mut source).err();
        assert!(source.read.get() <= most, "none of the body is read");
        refused
    };
    header.body_length = MOST_BODY + 1;
    assert_eq!(said(&header), Some(FileError::TooLarge));
    // 64 MiB itself isn't over the limit, and isn't whole blocks either.
    for length in [MOST_BODY, MOST_BODY - 14, MOST_BODY - 16, 64, 66, 49, 1, 0] {
        header.body_length = length;
        assert_eq!(said(&header), Some(FileError::Damaged), "{length}");
    }
}

/// A file that starts with `start` and is zeros to its end, which counts
/// what's read of it.
struct Sparse {
    start: Vec<u8>,
    length: u64,
    at: u64,
    read: Cell<u64>,
}

impl Read for &mut Sparse {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let left = usize::try_from(self.length.saturating_sub(self.at)).unwrap();
        let count = out.len().min(left);
        for byte in &mut out[..count] {
            *byte = usize::try_from(self.at)
                .ok()
                .and_then(|at| self.start.get(at))
                .copied()
                .unwrap_or(0);
            self.at += 1;
        }
        self.read.set(self.read.get() + count as u64);
        Ok(count)
    }
}

impl Seek for &mut Sparse {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        self.at = match to {
            SeekFrom::Start(at) => at,
            SeekFrom::End(0) => self.length,
            _ => panic!("the reader doesn't seek this way"),
        };
        Ok(self.at)
    }
}

#[test]
fn two_gib_of_attachments_are_placed_without_reading_them() {
    let (user_key, _, _) = small();
    let id = |number: usize| format!("{number:032x}");
    // Exactly 2 GiB. Each is 1 more than a multiple of 16, so that takes
    // 16 of them: 15 of the smallest, and the rest.
    let list = |large: u64| {
        let small = (0..15).map(|n| (n, LEAST_ENCRYPTED));
        let files: Vec<String> = small
            .chain([(15, large)])
            .map(|(n, length)| format!(r#"{{"id":"{}","length":{length}}}"#, id(n)))
            .collect();
        format!("[{}]", files.join(","))
    };
    let large = MOST_FILES - 15 * LEAST_ENCRYPTED;
    assert!(is_encrypted_length(large));
    let start = with_body_text(&body_with("[]", &list(large), ""), MOST_FILES);
    let vault = start.len() as u64;
    let mut source = Sparse {
        start,
        length: vault + MOST_FILES,
        at: 0,
        read: Cell::new(0),
    };
    let mut checked = Checked::read(&mut source).unwrap();
    let opened = checked.open_with_key(&user_key).unwrap();
    let mut wanted: Vec<Attachment> = (0..16)
        .map(|n| Attachment {
            id: AttachmentId::new(&id(n)),
            length: if n < 15 { LEAST_ENCRYPTED } else { large },
            at: Some(vault + n as u64 * LEAST_ENCRYPTED),
        })
        .collect();
    assert_eq!(placed(&opened), Some(wanted.clone()));
    let mut attachment = checked.attachment(&wanted[15]).unwrap().unwrap();
    assert_eq!(attachment.limit(), large);
    let mut piece = [1u8; 16];
    attachment.read_exact(&mut piece).unwrap();
    assert_eq!(piece, [0u8; 16]);
    drop(checked);
    // The vault was read twice (its body, then again to open it), and 16
    // bytes of an attachment.
    assert!(source.read.get() < vault * 2 + 64);

    // A byte short of the end: the last one is missing, and no other.
    source.length -= 1;
    wanted[15].at = None;
    let mut checked = Checked::read(&mut source).unwrap();
    let opened = checked.open_with_key(&user_key).unwrap();
    assert_eq!(placed(&opened), Some(wanted));
    // A byte past the end is damage.
    source.length += 2;
    assert_eq!(Checked::read(&mut source).err(), Some(FileError::Damaged));

    // All 2 GiB can be saved, and a block more can't.
    let most = body(&body_with("[]", &list(large), "")).unwrap();
    let file = bytes(&small_vault().save(&most).unwrap().file);
    assert_eq!(read(&file).unwrap().header().files_length, MOST_FILES);
    let over = body(&body_with("[]", &list(large + 16), "")).unwrap();
    assert_eq!(small_vault().save(&over).unwrap_err(), FileError::TooLarge);
    // Opening one that says so is no list: the header can't say the same.
    let file = with_body_text(over.text(), MOST_FILES);
    let opened = open_with_key(&file, &user_key).unwrap();
    assert_eq!(placed(&opened), None);
}

#[test]
fn items_have_their_limits() {
    let items = |count: usize| body_with(&format!("[{}]", vec!["{}"; count].join(",")), "[]", "");
    assert!(body(&items(0)).is_ok());
    assert!(body(&items(MOST_ITEMS)).is_ok());
    let over = items(MOST_ITEMS + 1);
    assert_eq!(body(&over).unwrap_err(), FileError::TooLarge);

    let item = |length: usize| {
        let item = format!(r#"{{"a":"{}"}}"#, "x".repeat(length - 8));
        assert_eq!(item.len(), length);
        body_with(&format!("[{{}},{item}]"), "[]", "")
    };
    assert!(body(&item(MOST_ITEM)).is_ok());
    let larger = item(MOST_ITEM + 1);
    assert_eq!(body(&larger).unwrap_err(), FileError::TooLarge);

    // They're the same when it's opened.
    let (user_key, _, _) = small();
    for (text, refused) in [
        (items(MOST_ITEMS), None),
        (over, Some(FileError::TooLarge)),
        (item(MOST_ITEM), None),
        (larger, Some(FileError::TooLarge)),
    ] {
        let opened = open_with_key(&with_body_text(&text, 0), &user_key);
        assert_eq!(opened.err(), refused);
    }
}

#[test]
fn json_nests_as_deep_as_serde_json_takes() {
    let nested = |depth: usize| {
        // The body is one, and so is what's in it.
        let inside = format!("{}{}", "[".repeat(depth - 1), "]".repeat(depth - 1));
        body_with("[]", "[]", &format!(r#","deep":{inside}"#))
    };
    let (user_key, _, _) = small();
    for (depth, taken) in [(127, true), (128, false), (129, false), (10_000, false)] {
        let text = nested(depth);
        assert_eq!(
            serde_json::from_str::<Value>(&text).is_ok(),
            taken,
            "serde_json, {depth} deep"
        );
        let refused = (!taken).then_some(FileError::TooLarge);
        assert_eq!(body(&text).err(), refused, "{depth} deep");
        let opened = open_with_key(&with_body_text(&text, 0), &user_key);
        assert_eq!(opened.err(), refused, "opening, {depth} deep");
    }
    // A string that ends in an escaped backslash ends there, so what's
    // after it still counts.
    for slashes in [r#""\\""#, r#""\\\\""#, r#""\\\"""#] {
        let inside = |depth: usize| format!("{}{}", "[".repeat(depth), "]".repeat(depth));
        let after = |depth| format!(r#","slashes":{slashes},"deep":{}"#, inside(depth));
        assert!(body(&body_with("[]", "[]", &after(126))).is_ok());
        let deeper = body(&body_with("[]", "[]", &after(127)));
        assert_eq!(deeper.unwrap_err(), FileError::TooLarge, "{slashes}");
    }
    // Brackets in strings don't nest, nor do ones beside each other.
    let flat = format!(
        r#","flat":["{}\"[[",{}0]"#,
        "[".repeat(200),
        "[],".repeat(200)
    );
    assert!(body(&body_with("[]", "[]", &flat)).is_ok());
}

#[test]
fn a_body_has_to_be_json_with_one_list_of_items() {
    let (user_key, _, _) = small();
    for text in [
        "",
        " ",
        "[]",
        "null",
        "{}",
        r#"{"ciphers":{}}"#,
        r#"{"ciphers":null}"#,
        r#"{"ciphers":[],"ciphers":[]}"#,
        r#"{"ciphers":[],"\u0063iphers":[]}"#,
        r#"{"ciphers":[]"#,
        r#"{"ciphers":[]}}"#,
        r#"{"ciphers":[]}{}"#,
        r#"{"ciphers":[],}"#,
        r#"{"ciphers":[01]}"#,
        r#"{"ciphers":["]}"#,
        "{\"ciphers\":[]}\0",
        "\u{feff}{\"ciphers\":[]}",
    ] {
        assert_eq!(body(text).unwrap_err(), FileError::Damaged, "{text}");
        let opened = open_with_key(&with_body_text(text, 0), &user_key);
        assert_eq!(opened.unwrap_err(), FileError::Damaged, "{text}");
    }
    assert!(body(" {\r\n\t\"ciphers\" : [ ] } \n").is_ok());
    let not_utf8 = Zeroizing::new(b"{\"ciphers\":[\"\xff\"]}".to_vec());
    assert_eq!(Body::opened(not_utf8).unwrap_err(), FileError::Damaged);
}

#[test]
fn a_list_of_files_that_cant_be_right_is_no_list_and_the_items_still_open() {
    let (user_key, _, _) = small();
    let id = "0123456789abcdef0123456789abcdef";
    let listed_in = |list: &str, files_length: u64| {
        let file = with_body_text(&body_with("[{}]", list, ""), files_length);
        let opened = open_with_key(&file, &user_key).unwrap();
        assert!(opened.body.text().contains(r#""ciphers":[{}]"#));
        placed(&opened)
    };
    let one = |length: &str| format!(r#"[{{"id":"{id}","length":{length}}}]"#);
    let listed = |id: Option<AttachmentId>, length: u64| {
        Some(vec![Attachment {
            id,
            length,
            at: None,
        }])
    };
    let right = AttachmentId::new(id);
    assert!(right.is_some());
    assert_eq!(listed_in("[]", 0), Some(vec![]));
    assert_eq!(listed_in(&one("65"), 65), listed(right, 65));
    assert_eq!(listed_in(&one(" 81 "), 81), listed(right, 81));

    // How each length is written, and what it may be.
    for length in [
        "65.0",
        "65e0",
        "6.5e1",
        "-65",
        "+65",
        "065",
        "\"65\"",
        "null",
        "0",
        "-0",
        "49",
        "64",
        "66",
        "80",
        "9007199254740992",
        "9007199254740991.4",
        "18446744073709551681",
    ] {
        // Two of them aren't JSON at all, so the body isn't either.
        let wanted = match length {
            "+65" | "065" => Err(FileError::Damaged),
            _ => Ok(None),
        };
        let file = with_body_text(&body_with("[{}]", &one(length), ""), 65);
        let opened = open_with_key(&file, &user_key).map(|opened| placed(&opened));
        assert_eq!(opened, wanted, "{length}");
    }
    // Where they add up to just what the header says, only what each may be
    // refuses them: at least 65, and whole blocks.
    for length in [0, 1, 17, 33, 49, 64, 66, 80, 82, 96] {
        assert!(!is_encrypted_length(length));
        let listed = listed_in(&one(&length.to_string()), length);
        assert_eq!(listed, None, "{length}");
    }
    for length in [65, 81, 97] {
        let found = listed_in(&one(&length.to_string()), length);
        assert_eq!(found, listed(right, length), "{length}");
    }
    // They must add up to the header's, and never wrap around to it.
    for wrong in [0, 64, 66, 81] {
        assert_eq!(listed_in(&one("65"), wrong), None, "{wrong}");
    }
    let two =
        |a: u64, b: u64| format!(r#"[{{"id":"{id}","length":{a}}},{{"id":"{id}","length":{b}}}]"#);
    assert_eq!(listed_in(&two(65, 65), 65), None);
    assert_eq!(listed_in(&two(MOST_NUMBER - 14, 81), 65), None);
    let most = MOST_NUMBER - 14;
    assert!(is_encrypted_length(most));
    // 2,048 of these are 30,720 short of 2^64, so with one more, of 30,785,
    // they'd wrap around to exactly 65.
    let last = 30_785;
    assert!(is_encrypted_length(last));
    let wrapped = (0..2_048).fold(last, |sum: u64, _| sum.wrapping_add(most));
    assert_eq!(wrapped, 65);
    let many = vec![format!(r#"{{"id":"{id}","length":{most}}}"#); 2_048].join(",");
    let many = format!(r#"[{many},{{"id":"{id}","length":{last}}}]"#);
    assert_eq!(listed_in(&many, 65), None);

    // Given twice, missing, or not what it should be.
    for list in [
        "{}".to_owned(),
        "null".to_owned(),
        "[null]".to_owned(),
        format!(r#"[{{"id":"{id}"}}]"#),
        format!(r#"[{{"id":"{id}","length":65,"length":65}}]"#),
        format!(r#"[{{"id":"{id}","length":65,"l\u0065ngth":65}}]"#),
        r#"[],"files":[]"#.to_owned(),
    ] {
        assert_eq!(listed_in(&list, 65), None, "{list}");
    }
    let file = with_body_text(r#"{"ciphers":[{}]}"#, 0);
    let opened = open_with_key(&file, &user_key).unwrap();
    assert_eq!(placed(&opened), None);

    // An id that isn't one keeps its place in the file, and is no id.
    for id in [
        r#""../../accounts""#,
        r#""0123456789ABCDEF0123456789ABCDEF""#,
        r#""0123456789abcdef0123456789abcde""#,
        r#""0123456789abcdef0123456789abcdef0""#,
        r#""0123456789abcdef0123456789abcde/""#,
        r#""""#,
        "null",
        "1",
        r#""0123456789abcdef0123456789abcdef","id":"0123456789abcdef0123456789abcdef""#,
    ] {
        let list = format!(r#"[{{"id":{id},"length":65,"later":1}}]"#);
        assert_eq!(listed_in(&list, 65), listed(None, 65), "{id}");
    }
    assert_eq!(listed_in(r#"[{"length":65}]"#, 65), listed(None, 65));
}

// The header.

#[test]
fn a_headers_fields_are_checked_as_written_and_in_order() {
    let refused = |header: &str| {
        let (user_key, _, body) = small();
        read(&file_of(header.as_bytes(), &body, &user_key)).err()
    };
    let changed = |old: &str, new: &str| read(&with_header(old, new)).err();
    let passes = r#""kdfIterations":3"#;

    // Names say what they say, escaped or not, so one given twice is too.
    let twice = format!(r#"{passes},"kdf\u0049terations":3"#);
    assert!(twice.contains(r"\u0049"), "it's escaped: {twice}");
    assert_eq!(changed(passes, &twice), Some(FileError::Damaged));
    let escaped = r#""kdf\u0049terations":3"#;
    assert_ne!(escaped, passes);
    assert_eq!(changed(passes, escaped), None);

    // A field it doesn't know, whatever's in it, is a newer app's. That
    // comes before one that's missing, given twice, or wrong.
    for unknown in [
        r#""keyFile":{"a":[{"b":"}"}]}"#,
        r#""":null"#,
        r#""KDF":1"#,
        r#""kdfiterations":3"#,
        r#""keyFile":1,"keyFile":1"#,
        r#""keyFile":1,"kdfIterations":3"#,
        r#""keyFile":1.5e-3,"saved":4.0"#,
    ] {
        let with = format!("{passes},{unknown}");
        assert_eq!(
            changed(passes, &with),
            Some(FileError::NewerApp),
            "{unknown}"
        );
    }
    let renamed = r#""passes":3"#;
    assert_eq!(changed(passes, renamed), Some(FileError::NewerApp));

    // A missing one, whichever it is.
    let (_, header, _) = small();
    let fields: serde_json::Map<String, Value> = serde_json::from_str(&header).unwrap();
    assert_eq!(fields.len(), 11);
    for name in fields.keys() {
        let mut without = fields.clone();
        without.remove(name);
        let without = Value::Object(without).to_string();
        assert_eq!(refused(&without), Some(FileError::Damaged), "{name}");
    }

    // A number's form comes before any number's range, and the KDF's
    // bounds before the lengths' limits, and those before the rest.
    let with = |changes: &[(&str, &str)]| {
        let mut header = header.clone();
        for (old, new) in changes {
            assert_eq!(header.matches(old).count(), 1, "{old}");
            header = header.replace(old, new);
        }
        refused(&header)
    };
    let body_length = format!(r#""bodyLength":{}"#, fields["bodyLength"]);
    let weak = (passes, r#""kdfIterations":2"#);
    let long = (&*body_length, r#""bodyLength":67108865"#);
    let never = (r#""saved":4"#, r#""saved":0"#);
    let form = (r#""filesLength":0"#, r#""filesLength":0.0"#);
    assert_eq!(with(&[never, long, weak, form]), Some(FileError::Damaged));
    assert_eq!(with(&[never, long, weak]), Some(FileError::RefusedSettings));
    assert_eq!(with(&[never, long]), Some(FileError::TooLarge));
    assert_eq!(with(&[never]), Some(FileError::Damaged));
}

#[test]
fn a_header_is_one_json_object_and_nothing_else() {
    let (user_key, header, body) = small();
    let refused = |header: &[u8]| read(&file_of(header, &body, &user_key)).err();
    for wrong in [
        "[]".to_owned(),
        "1".to_owned(),
        "null".to_owned(),
        " ".to_owned(),
        format!("[{header}]"),
        format!("{header}{{}}"),
        format!("{header}x"),
        format!("{header}\0"),
        format!("\u{feff}{header}"),
        header[..header.len() - 1].to_owned(),
        header.replace("}", ",}"),
        header.replace('"', "'"),
    ] {
        assert_eq!(
            refused(wrong.as_bytes()),
            Some(FileError::Damaged),
            "{wrong}"
        );
    }
    let mut not_utf8 = header.clone().into_bytes();
    not_utf8[12] = 0xff;
    assert_eq!(refused(&not_utf8), Some(FileError::Damaged));
    // Never replaced to read it, even where what it's replaced with would
    // be a field of a newer app's.
    for unknown in [&b",\"keyF\xffile\":1}"[..], b",\"keyFile\":\"\xff\"}"] {
        let mut header = header.clone().into_bytes();
        assert_eq!(header.pop(), Some(b'}'));
        header.extend_from_slice(unknown);
        assert_eq!(refused(&header), Some(FileError::Damaged));
        let utf8 = String::from_utf8_lossy(&header);
        assert_eq!(refused(utf8.as_bytes()), Some(FileError::NewerApp));
    }

    // JSON's own whitespace is fine, and no other.
    let spaced = header
        .replace(':', " : ")
        .replace(',', " ,\r\n\t")
        .replace('{', "{ ");
    assert_eq!(refused(format!(" \n{spaced}\t\r ").as_bytes()), None);
    let other = format!("{header}\u{a0}");
    assert_eq!(refused(other.as_bytes()), Some(FileError::Damaged));

    // As long as it may be, which whitespace can make it, and one more.
    let most = MOST_HEADER as usize;
    let longest = format!("{header:<most$}");
    assert_eq!(longest.len(), most);
    let file = file_of(longest.as_bytes(), &body, &user_key);
    assert!(open_with_key(&file, &user_key).is_ok());
    let longer = file_of(format!("{longest} ").as_bytes(), &body, &user_key);
    assert_eq!(read(&longer).err(), Some(FileError::TooLarge));
    assert_eq!(
        write::head(&longest, &user_key).unwrap().len(),
        most + START + CHECKSUM + MAC
    );
    assert_eq!(
        write::head(&format!("{longest} "), &user_key).unwrap_err(),
        FileError::TooLarge
    );
}

#[test]
fn each_value_in_a_header_has_one_form() {
    let (_, header, _) = small();
    let fields: Value = serde_json::from_str(&header).unwrap();
    let (id, salt, hash, key) = (
        text(&fields["vaultId"]),
        text(&fields["salt"]),
        text(&fields["bodySha256"]),
        text(&fields["key"]),
    );
    let changed = |old: &str, new: &str| {
        assert_ne!(old, new);
        read(&with_header(
            &format!("\"{old}\""),
            &serde_json::to_string(new).unwrap(),
        ))
        .err()
    };
    let damaged = |old: &str, new: String| {
        assert_eq!(changed(old, &new), Some(FileError::Damaged), "{new}");
    };
    // Version 1 writes a UUID this way only, whatever kind it is.
    damaged(id, id.to_uppercase());
    damaged(id, id.replace('-', ""));
    damaged(id, format!("{{{id}}}"));
    damaged(id, format!("urn:uuid:{id}"));
    damaged(id, format!("{id} "));
    damaged(id, id.replacen('-', "_", 1));
    damaged(id, format!("g{}", &id[1..]));
    damaged(id, String::new());
    assert_eq!(changed(id, "00000000-0000-0000-0000-000000000000"), None);

    for binary in [salt, hash] {
        damaged(binary, binary.trim_end_matches('=').to_owned());
        damaged(binary, format!("{binary}="));
        damaged(binary, format!("{binary}\n"));
        damaged(binary, format!(" {binary}"));
        damaged(binary, String::new());
        damaged(binary, STANDARD.encode([0; 15]));
        damaged(binary, STANDARD.encode([0; 33]));
    }
    // The bits that padding leaves over are zero, so there's one way to
    // write it: here the last two of these four aren't used.
    damaged(salt, format!("{}B==", &salt[..salt.len() - 3]));

    let parts: Vec<&str> = key[2..].split('|').collect();
    let [iv, data, mac] = parts[..] else {
        panic!("a type 2 string");
    };
    for wrong in [
        String::new(),
        "2.".to_owned(),
        format!("2.{iv}|{data}"),
        format!("{key}|"),
        format!("{key} "),
        format!(" {key}"),
        format!("02{}", &key[1..]),
        format!("{iv}|{data}|{mac}"),
        format!("0.{iv}|{data}"),
        format!("1{}", &key[1..]),
        format!("3.{data}"),
        format!("4.{data}"),
        format!("7.{data}"),
        format!("2.{}|{data}|{mac}", STANDARD.encode([0; 15])),
        format!("2.{iv}|{}|{mac}", STANDARD.encode([0; 64])),
        format!("2.{iv}|{}|{mac}", STANDARD.encode([0; 79])),
        format!("2.{iv}|{}|{mac}", STANDARD.encode([0; 96])),
        format!("2.{iv}|{data}|{}", STANDARD.encode([0; 31])),
    ] {
        damaged(key, wrong);
    }
    // A value of another kind, or half a surrogate pair.
    for (name, old) in [
        ("vaultId", id),
        ("salt", salt),
        ("key", key),
        ("bodySha256", hash),
    ] {
        for new in ["1", "null", "[]", "{}", "true", r#""\ud800""#] {
            let old = format!(r#""{name}":"{old}""#);
            let new = format!(r#""{name}":{new}"#);
            assert_eq!(
                read(&with_header(&old, &new)).err(),
                Some(FileError::Damaged),
                "{new}"
            );
        }
    }
}

#[test]
fn a_number_is_digits_only_up_to_the_most() {
    for (text, number) in [
        ("0", 0),
        ("1", 1),
        ("10", 10),
        ("9007199254740991", MOST_NUMBER),
    ] {
        assert_eq!(json::number(text), Some(number));
    }
    for wrong in [
        "",
        "00",
        "01",
        "-1",
        "-0",
        "+1",
        "1.0",
        "1e0",
        "1E0",
        " 1",
        "1 ",
        "0x1",
        "1_000",
        "\u{661}",
        "9007199254740992",
        "9007199254740993",
        "18446744073709551616",
        "18446744073709551617",
        "99999999999999999999999999",
    ] {
        assert_eq!(json::number(wrong), None, "{wrong}");
    }
}

#[test]
fn the_smallest_body_opens() {
    let (user_key, _, _) = small();
    // One block, the least there can be: its JSON, and padding.
    let file = with_body_text(r#"{"ciphers":[]}"#, 0);
    let mut checked = read(&file).unwrap();
    assert_eq!(checked.header().body_length, LEAST_ENCRYPTED);
    assert!(checked.open_with_key(&user_key).is_ok());
}

// Opening.

#[test]
fn a_wrong_password_says_when_a_newer_app_may_know_it() {
    let saves = &vectors()["saves"];
    let file = b64(&saves["save4"]["file"]);
    let mut checked = read(&file).unwrap();
    for (typed, unknown_character) in [
        ("wrong", false),
        ("", false),
        ("wrong \u{40000}", true),
        ("wrong \u{fdd0}", true),
    ] {
        let password = MasterPassword::for_opening(typed.as_bytes()).unwrap();
        assert_eq!(
            checked.open(&password).unwrap_err(),
            FileError::WrongPassword { unknown_character },
            "{typed:?}"
        );
    }
    // After wrong ones, the right one opens it.
    let right = text(&saves["password"]).as_bytes();
    let right = MasterPassword::for_opening(right).unwrap();
    assert!(checked.open(&right).is_ok());
}

/// A file made by someone with the password, whose wrapped key is in the
/// right form and opens, but isn't 64 bytes: it makes no header key.
#[test]
fn a_key_that_opens_to_another_length_is_a_changed_file() {
    let saves = &vectors()["saves"];
    let (user_key, header, body) = small();
    let mut header = Header::parse(header.as_bytes()).unwrap();
    let password = MasterPassword::for_opening(text(&saves["password"]).as_bytes()).unwrap();
    let stretched = stretched(&password, &header.salt, header.settings).unwrap();
    for length in [65, 79] {
        header.key = stretched.encrypt(&vec![7; length]);
        let file = file_of(header.text().as_bytes(), &body, &user_key);
        assert!(read(&file).is_ok());
        let mut checked = read(&file).unwrap();
        assert_eq!(checked.open(&password).unwrap_err(), FileError::Changed);
        // Its MAC is right for the key it should be, which opens it.
        assert!(checked.open_with_key(&user_key).is_ok());
    }
}

/// A file that's one thing the first time it's read from `swap_at`, and
/// another after that.
struct Swapped {
    first: Cursor<Vec<u8>>,
    then: Vec<u8>,
    swap_at: u64,
    seeks: u32,
}

impl Read for Swapped {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.first.read(out)
    }
}

impl Seek for Swapped {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        if to == SeekFrom::Start(self.swap_at) {
            self.seeks += 1;
            *self.first.get_mut() = self.then.clone();
        }
        self.first.seek(to)
    }
}

#[test]
fn the_body_thats_decrypted_is_the_one_that_was_checked() {
    let (user_key, header, body) = small();
    let file = b64(&vectors()["saves"]["save4"]["file"]);
    let another = vectors()["refused"]["cases"]
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "anotherSavesBody")
        .unwrap();
    // The same length, and a right MAC under this vault's own body key.
    let another = b64(&another["file"]);
    assert_eq!(another.len(), file.len());
    let start = (file.len() - body.len()) as u64;
    assert_eq!(start as usize, START + header.len() + CHECKSUM + MAC);
    assert!(
        crate::crypto::decrypt_file(another[start as usize..].to_vec(), &body_key(&user_key))
            .is_ok()
    );

    let swapped = |then: Vec<u8>| {
        let mut checked = Checked::read(Swapped {
            first: Cursor::new(file.clone()),
            then,
            swap_at: start,
            seeks: 0,
        })
        .unwrap();
        checked.open_with_key(&user_key).map(|_| ())
    };
    assert_eq!(swapped(file.clone()), Ok(()));
    assert_eq!(swapped(another), Err(FileError::Damaged));
    // Cut short since.
    let cut = file[..file.len() - 1].to_vec();
    assert_eq!(swapped(cut), Err(FileError::NotWhole));
    assert_eq!(swapped(Vec::new()), Err(FileError::NotWhole));
}

/// A file that says it's longer than it is, or fails as it's read.
struct Odd {
    file: Cursor<Vec<u8>>,
    length: Option<u64>,
    fails_at: Option<u64>,
    interrupted: bool,
}

impl Read for Odd {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.fails_at.is_some_and(|at| self.file.position() >= at) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        self.interrupted = !self.interrupted;
        if self.interrupted {
            return Err(io::ErrorKind::Interrupted.into());
        }
        // A few bytes at a time, as a slow disk or a phone's picker may,
        // and none from where it fails.
        let left = self
            .fails_at
            .map_or(5, |at| at.saturating_sub(self.file.position()));
        let count = out.len().min(5).min(left as usize);
        self.file.read(&mut out[..count])
    }
}

impl Seek for Odd {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = self.file.seek(to)?;
        Ok(match to {
            SeekFrom::End(0) => self.length.unwrap_or(at),
            _ => at,
        })
    }
}

#[test]
fn a_file_that_ends_early_or_cant_be_read_says_so() {
    let (user_key, _, body) = small();
    let file = b64(&vectors()["saves"]["save4"]["file"]);
    let odd = |length: Option<u64>, fails_at: Option<u64>| {
        Checked::read(Odd {
            file: Cursor::new(file.clone()),
            length,
            fails_at,
            interrupted: false,
        })?
        .open_with_key(&user_key)
        .map(|_| ())
    };
    // Interrupted, and a few bytes at a time, is only slower.
    assert_eq!(odd(None, None), Ok(()));
    let whole = file.len() as u64;
    for fails_at in [0, 9, 13, 20, whole - body.len() as u64, whole - 1] {
        assert_eq!(
            odd(None, Some(fails_at)),
            Err(FileError::Io(io::ErrorKind::PermissionDenied)),
            "at {fails_at}"
        );
    }
    // It said it was whole, and ended partway.
    for cut in [8, 12, 16, 100, file.len() - 1] {
        let short = Checked::read(Odd {
            file: Cursor::new(file[..cut].to_vec()),
            length: Some(whole),
            fails_at: None,
            interrupted: false,
        });
        assert_eq!(short.err(), Some(FileError::NotWhole), "cut to {cut}");
    }
}

/// Each length is checked against the file's before anything after it is
/// read, so a short file is refused from how long it is.
#[test]
fn a_short_file_is_refused_before_the_rest_of_it_is_read() {
    let file = b64(&vectors()["saves"]["save4"]["file"]);
    let (_, header, _) = small();
    let body_at = START + header.len() + CHECKSUM + MAC;
    for (cut, most) in [
        // Only the signature.
        (8, 8),
        (15, 8),
        // Only the signature, the version, and the header's length.
        (START, START),
        (START + 1, START),
        (body_at - 1, START),
        // Everything before the body, and none of it.
        (body_at, body_at),
        (body_at + 1, body_at),
        (file.len() - 1, body_at),
    ] {
        let mut source = Sparse {
            start: file[..cut].to_vec(),
            length: cut as u64,
            at: 0,
            read: Cell::new(0),
        };
        let refused = Checked::read(&mut source).err();
        assert_eq!(refused, Some(FileError::NotWhole), "cut to {cut}");
        assert!(
            source.read.get() <= most as u64,
            "cut to {cut}, {} bytes were read",
            source.read.get()
        );
    }
    // Nor is any of one too short for the signature.
    for cut in 0..8 {
        let mut source = Sparse {
            start: file[..cut].to_vec(),
            length: cut as u64,
            at: 0,
            read: Cell::new(0),
        };
        let refused = Checked::read(&mut source).err();
        assert_eq!(refused, Some(FileError::NotAVault), "cut to {cut}");
        assert_eq!(source.read.get(), 0, "cut to {cut}");
    }
}

// Memory.

#[test]
fn a_device_without_the_memory_says_so() {
    let saves = &vectors()["saves"];
    let file = b64(&saves["save4"]["file"]);
    let typed = text(&saves["password"]).as_bytes();
    let password = MasterPassword::for_opening(typed).unwrap();
    let mut checked = read(&file).unwrap();
    let new = strong(text(&vectors()["newPassword"]["password"]));
    let opened = checked.open(&password).unwrap();
    without_memory(|| {
        // Before the password is tried, so it's never called wrong.
        assert_eq!(checked.open(&password).unwrap_err(), FileError::NoMemory);
        let wrong = MasterPassword::for_opening(b"wrong").unwrap();
        assert_eq!(checked.open(&wrong).unwrap_err(), FileError::NoMemory);
        assert_eq!(Unlocked::create(&new).unwrap_err(), FileError::NoMemory);
        assert_eq!(
            opened
                .vault
                .change_password(&opened.body, &new)
                .unwrap_err(),
            FileError::NoMemory
        );
        // With the user key there's no KDF, so it opens, and it's saved.
        let opened = checked.open_with_key(opened.vault.user_key()).unwrap();
        assert!(opened.vault.save(&opened.body).is_ok());
    });
    // And once there's enough, it opens.
    assert!(checked.open(&password).is_ok());
}

#[test]
fn reserved_memory_gives_the_key_accounts_get() {
    // Accounts' own Argon2id vector, email salt and all.
    let account: Value =
        serde_json::from_str(include_str!("../../../tests/vectors/core-v1.json")).unwrap();
    let account = &account["account"];
    let argon2id = &account["argon2id"];
    let prelogin = serde_json::from_value(argon2id["prelogin"].clone()).unwrap();
    let kdf = Kdf::from_prelogin(&prelogin).unwrap();
    let email = crate::kdf::normalize_email(text(&account["emailAsTyped"]));
    let mut cases = vec![(text(&account["password"]).to_owned(), email, kdf)];
    // Smaller ones, so there can be many: each setting, more memory than
    // the lanes divide evenly, and any password and salt.
    for (iterations, memory_mib, parallelism) in
        [(1, 1, 1), (2, 1, 3), (3, 2, 4), (10, 1, 16), (1, 5, 7)]
    {
        for (password, salt) in [("", ""), ("caf\u{e9}", "salt"), ("\u{1f511}", "\0")] {
            let kdf = Kdf::Argon2id {
                iterations,
                memory_mib,
                parallelism,
            };
            cases.push((password.to_owned(), salt.to_owned(), kdf));
        }
    }
    for (i, (password, salt, kdf)) in cases.iter().enumerate() {
        let Kdf::Argon2id {
            iterations,
            memory_mib,
            parallelism,
        } = *kdf
        else {
            panic!("Argon2id");
        };
        let as_accounts = MasterKey::derive_salted(password, salt.as_bytes(), kdf).unwrap();
        if i == 0 {
            assert_eq!(as_accounts.bytes()[..], b64(&argon2id["masterKey"]));
        }
        let params = Params::new(memory_mib * 1024, iterations, parallelism, Some(32)).unwrap();
        let mut memory = memory::Memory::reserve(params.block_count()).unwrap();
        // Whatever was in the memory before doesn't matter.
        for block in memory.blocks() {
            block.as_mut().fill(u64::MAX);
        }
        let reserved =
            MasterKey::derive_salted_in(password, salt.as_bytes(), params, memory.blocks())
                .unwrap();
        assert_eq!(reserved.bytes(), as_accounts.bytes(), "{kdf:?}");
    }
}

// Writing.

#[test]
fn nothing_is_written_that_wouldnt_open() {
    let (user_key, header, _) = small();
    let header = Header::parse(header.as_bytes()).unwrap();
    let right = body(&body_with("[]", "[]", "")).unwrap();
    let save = |header: &Header, body: &Body| {
        Unlocked::of(header, &user_key)
            .save(body)
            .map(|_| ())
            .unwrap_err()
    };

    // Settings outside the bounds, each way.
    for (iterations, memory_mib, parallelism) in [
        (2, 64, 4),
        (11, 64, 4),
        (3, 63, 4),
        (3, 257, 4),
        (3, 64, 3),
        (3, 64, 17),
        (0, 0, 0),
        (u32::MAX, u32::MAX, u32::MAX),
    ] {
        let mut weak = header.clone();
        weak.settings = Settings::unchecked(iterations, memory_mib, parallelism);
        assert_eq!(
            save(&weak, &right),
            FileError::RefusedSettings,
            "{iterations}, {memory_mib}, {parallelism}"
        );
    }
    // The last save, and past it.
    for saved in [MOST_NUMBER, MOST_NUMBER + 1, u64::MAX] {
        let mut last = header.clone();
        last.saved = saved;
        assert_eq!(save(&last, &right), FileError::NoMoreSaves, "{saved}");
    }
    // Anything else its own reader refuses.
    let mut wrong = header.clone();
    wrong.vault_id = "not an id".to_owned();
    assert_eq!(save(&wrong, &right), FileError::Damaged);
    let mut wrong = header.clone();
    wrong.vault_id = r#"","keyFile":""#.to_owned();
    assert_eq!(save(&wrong, &right), FileError::NewerApp);
    let mut wrong = header.clone();
    wrong.key = EncString::Aes {
        iv: [0; 16],
        data: vec![0; 48],
        mac: [0; 32],
    };
    assert_eq!(save(&wrong, &right), FileError::Damaged);

    // A list of attachments that a backup couldn't be read with. (Over
    // 2 GiB of them is above.)
    for files in [
        r#"[{"id":"0123456789abcdef0123456789abcdef","length":64}]"#,
        r#"[{"id":"0123456789abcdef0123456789abcdef","length":65.0}]"#,
        r#"[],"files":[]"#,
        "null",
    ] {
        let wrong = body(&body_with("[]", files, "")).unwrap();
        assert_eq!(save(&header, &wrong), FileError::Damaged, "{files}");
    }
    let listed = r#"[{"id":"0123456789abcdef0123456789abcdef","length":65}]"#;
    let listed = body(&body_with("[]", listed, "")).unwrap();
    let file = bytes(&small_vault().save(&listed).unwrap().file);
    assert_eq!(read(&file).unwrap().header().files_length, 65);
}

#[test]
fn every_save_and_vault_has_random_values_of_its_own() {
    let vault = small_vault();
    let right = body(&body_with("[]", "[]", "")).unwrap();
    let iv = |saved: &Saved| {
        let file = bytes(&saved.file);
        let body = read(&file).unwrap().header().body_length as usize;
        file[file.len() - body + 1..][..16].to_vec()
    };
    let (a, b) = (vault.save(&right).unwrap(), vault.save(&right).unwrap());
    assert_eq!((a.vault.saved(), b.vault.saved()), (5, 5));
    assert_ne!(iv(&a), iv(&b));

    let password = strong(text(&vectors()["saves"]["password"]));
    let (a, b) = (
        Unlocked::create(&password).unwrap(),
        Unlocked::create(&password).unwrap(),
    );
    let made = |vault: &Unlocked| {
        let file = bytes(&vault.save(&right).unwrap().file);
        let typed = text(&vectors()["saves"]["password"]).as_bytes();
        let opened = open(&file, typed).unwrap();
        assert_eq!(opened.vault.user_key(), vault.user_key());
        assert_eq!(opened.vault.saved(), 1);
        assert_eq!(opened.vault.settings(), Settings::WRITTEN);
        let header = read(&file).unwrap().header().clone();
        (header.vault_id, header.salt, header.key)
    };
    let ((id_a, salt_a, key_a), (id_b, salt_b, key_b)) = (made(&a), made(&b));
    assert!(id_a != id_b && salt_a != salt_b && key_a != key_b);
    assert!(a.user_key() != b.user_key());
    assert_eq!(uuid::Uuid::parse_str(&id_a).unwrap().get_version_num(), 4);
}

#[test]
fn a_backup_is_written_only_with_every_attachment_whole() {
    let (user_key, _, _) = small();
    let id = "0123456789abcdef0123456789abcdef";
    let backup = |list: &str, files_length: u64, attachment: io::Result<Vec<u8>>| {
        let file = with_body_text(&body_with("[]", list, ""), files_length);
        let mut checked = read(&file).unwrap();
        let opened = checked.open_with_key(&user_key).unwrap();
        let mut attachment = Some(attachment.map(Cursor::new));
        let mut out = Vec::new();
        let result = write_backup(&mut checked, &opened, &mut out, |given| {
            assert_eq!(given, AttachmentId::new(id).unwrap());
            attachment.take().unwrap()
        });
        // With anything wrong with the list, nothing is written at all.
        if attachment.is_some() && result.is_err() {
            assert!(out.is_empty());
        }
        result.map(|()| out.len() - file.len())
    };
    let list = format!(r#"[{{"id":"{id}","length":65}}]"#);
    assert_eq!(backup(&list, 65, Ok(vec![2; 65])), Ok(65));
    assert_eq!(backup(&list, 65, Ok(vec![2; 64])), Err(FileError::NotWhole));
    assert_eq!(backup(&list, 65, Ok(vec![2; 66])), Err(FileError::Damaged));
    let gone = Err(io::ErrorKind::NotFound.into());
    assert_eq!(
        backup(&list, 65, gone),
        Err(FileError::Io(io::ErrorKind::NotFound))
    );
    // No telling where they'd go, or what one of them is.
    assert_eq!(backup(&list, 81, Ok(vec![])), Err(FileError::Damaged));
    let bad = r#"[{"id":"../../accounts","length":65}]"#;
    assert_eq!(backup(bad, 65, Ok(vec![])), Err(FileError::Damaged));
}

// A new master password.

#[test]
fn a_new_password_never_gets_weaker_settings_than_the_apps() {
    let of = |iterations, memory_mib, parallelism| {
        Settings::checked(1, iterations, memory_mib, parallelism)
            .unwrap()
            .for_new_password()
    };
    let app = Settings::WRITTEN;
    // The vault's own, when they're stronger.
    for (iterations, memory_mib, parallelism) in [
        (6, 64, 4),
        (10, 256, 16),
        (7, 64, 4),
        (6, 65, 4),
        (6, 64, 5),
    ] {
        assert_eq!(
            of(iterations, memory_mib, parallelism),
            Settings::unchecked(iterations as u32, memory_mib as u32, parallelism as u32)
        );
    }
    // The app's, when any of them is less.
    for (iterations, memory_mib, parallelism) in [(3, 64, 4), (5, 256, 16)] {
        assert_eq!(of(iterations, memory_mib, parallelism), app);
    }
}

#[test]
fn a_new_password_changes_only_whats_under_the_key() {
    let (user_key, _, _) = small();
    let vault = small_vault();
    let new = strong(text(&vectors()["newPassword"]["password"]));
    let value = |plain: &str| user_key.encrypt_str(plain).to_string();
    let (a, b, c) = (value("a"), value("b"), value("c"));
    // Every way JSON writes the same string, and what it must leave alone:
    // numbers in any form, fields given twice, and their order.
    let escaped = b.replacen("2.", "\\u0032.", 1).replace('/', "\\/");
    let text = format!(
        "{{ \"slashes\":[\"\\\\\",\"\\\\\\\\\",\"\\\\\\\"\"], \"z\" : [1.0, 1e5, -0, 12345678901234567890123, 1.10],\r\n\t\"a\":\"2.0\", \
         \"a\":\"\\u0041\\ud83d\\ude00 \\ud800 \\\"\", \"b\":\"{a}\", \"c\":\"{escaped}\", \
         \"ciphers\":[{{\"deep\":[[{{\"x\":\"{c}\"}}]],\"k\":null}}], \"files\":[],\
         \"notes\":[\"\",\"2.\",\"2\",\"2.5 miles\",\"3.a|b\",\"a | 2.b\",\"\\\\\"] }} \n"
    );
    let before = body(&text).unwrap();
    let (changed, after) = vault.change_password(&before, &new).unwrap();
    assert_ne!(changed.user_key(), vault.user_key());

    // Put back what was under the old key, and it's the same bytes.
    let opens = |says: &str| {
        let value = EncString::parse(says).ok()?;
        let plain = value.decrypt_string(changed.user_key()).ok()?;
        assert!(value.decrypt(&user_key).is_err());
        Some(plain.as_str().to_owned())
    };
    let mut found = Vec::new();
    let put_back = json::replace_strings(after.text(), Zeroizing::default(), |says| {
        let Some(plain) = opens(says) else {
            return Ok(None);
        };
        found.push(plain.clone());
        Ok::<_, ()>(Some(match &*plain {
            "a" => a.clone(),
            "b" => escaped.clone(),
            "c" => c.clone(),
            other => panic!("{other}"),
        }))
    })
    .unwrap();
    assert_eq!(*put_back, text);
    assert_eq!(found, ["a", "b", "c"]);

    // Nor is a value missed after a string that ends in an escaped
    // backslash. It would be left under a key that's gone.
    for slashes in [r#"\\"#, r#"\\\\"#, r#"\\\""#] {
        let after = format!(r#"{{"ciphers":[],"files":[],"s":"{slashes}","v":"{a}"}}"#);
        let (changed, after) = vault.change_password(&body(&after).unwrap(), &new).unwrap();
        let after: Value = serde_json::from_str(after.text()).unwrap();
        let value = EncString::parse(super::text(&after["v"])).unwrap();
        let opened = value.decrypt_string(changed.user_key()).unwrap();
        assert_eq!(&*opened, "a", "{slashes}");
    }

    // A name that's a type 2 string is under the key too.
    let named = format!(r#"{{"ciphers":[],"files":[],"later":{{"{a}":1}}}}"#);
    let (changed, after) = vault.change_password(&body(&named).unwrap(), &new).unwrap();
    let after: Value = serde_json::from_str(after.text()).unwrap();
    let name = after["later"].as_object().unwrap().keys().next().unwrap();
    let value = EncString::parse(name).unwrap();
    assert_eq!(&*value.decrypt_string(changed.user_key()).unwrap(), "a");
}

#[test]
fn a_value_that_doesnt_open_stops_a_new_password() {
    let (user_key, _, _) = small();
    let vault = small_vault();
    let new = strong(text(&vectors()["newPassword"]["password"]));
    let right = user_key.encrypt_str("right").to_string();
    let parts: Vec<&str> = right[2..].split('|').collect();
    let [iv, data, mac] = parts[..] else {
        panic!("a type 2 string");
    };
    let others = SymmetricKey::generate()
        .encrypt_str("another's")
        .to_string();
    let no_mac = STANDARD.encode([0; 32]);
    for wrong in [
        others,
        // Damaged, rather than a kind the app doesn't know.
        format!("2.{iv}|{data}"),
        format!("2.{iv}|{data}|{mac}|"),
        format!("2.{iv}|{data}|{no_mac}"),
        format!("2.{iv}|{data}|{}", &mac[1..]),
        "2.|".to_owned(),
    ] {
        for text in [
            format!(r#"{{"ciphers":[{{"a":"{right}","b":"{wrong}"}}],"files":[]}}"#),
            format!(r#"{{"ciphers":[],"files":[],"later":["{wrong}"]}}"#),
        ] {
            assert_eq!(
                vault
                    .change_password(&body(&text).unwrap(), &new)
                    .unwrap_err(),
                FileError::ValueDoesntOpen,
                "{wrong}"
            );
        }
    }
}

#[test]
fn nothing_secret_prints() {
    let saves = &vectors()["saves"];
    let file = b64(&saves["save4"]["file"]);
    let opened = open(&file, text(&saves["password"]).as_bytes()).unwrap();
    let saved = opened.vault.save(&opened.body).unwrap();
    assert_eq!(
        format!("{:?}", opened.vault),
        format!(
            "Unlocked {{ vault_id: \"{}\", saved: 4, .. }}",
            text(&saves["vaultId"])
        )
    );
    assert_eq!(format!("{:?}", opened.body), "Body(..)");
    assert_eq!(format!("{:?}", saved.file), "File(..)");
}
