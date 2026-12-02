//! The master password against the vectors, and against Unicode's own test
//! of NFC, which runs through `take`: what it gives is what the key is
//! derived from.

// Cargo's registry is on the computer that builds: phones' tests run on an
// emulator or a simulator, which can't see it.
#[cfg(not(phone))]
use std::collections::HashSet;
#[cfg(not(phone))]
use std::fs;
#[cfg(not(phone))]
use std::path::PathBuf;

use icu_normalizer::properties::{
    CanonicalCombiningClassMapBorrowed, CanonicalDecompositionBorrowed, Decomposed,
};
use icu_properties::props::CanonicalCombiningClass;

use super::super::tests::{b64, text, vectors};
use super::*;

fn nfc(typed: &str) -> String {
    let Ok(password) = take(typed.as_bytes()) else {
        panic!("{typed:?} isn't text");
    };
    password.nfc().to_owned()
}

/// Every code point but the surrogates.
fn every_char() -> impl Iterator<Item = char> {
    (0..=0x10ffff).filter_map(char::from_u32)
}

/// A locked crate's files, where cargo unpacked them to build this: its
/// registry, in cargo's folder. Not on phones, whose tests can't see it.
#[cfg(not(phone))]
fn unpacked(name: &str) -> PathBuf {
    // By line, since a checkout on Windows may end them with CRLF.
    let mut lock = include_str!("../../../Cargo.lock").lines();
    let named = format!("name = \"{name}\"");
    let version = lock
        .find(|line| *line == named)
        .and_then(|_| lock.next())
        .and_then(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .expect("the crate and its version are in Cargo.lock");
    let cargo = std::env::var_os("CARGO_HOME").map_or_else(
        || dirs::home_dir().expect("a home folder").join(".cargo"),
        PathBuf::from,
    );
    let registry = cargo.join("registry").join("src");
    fs::read_dir(&registry)
        .into_iter()
        .flatten()
        .flatten()
        .map(|index| index.path().join(format!("{name}-{version}")))
        .find(|path| path.is_dir())
        .unwrap_or_else(|| panic!("{name} {version} isn't in {}", registry.display()))
}

/// Where each data crate says its data came from: the ICU (or Unicode) and
/// CLDR releases.
#[cfg(not(phone))]
fn sources(data_crate: &str) -> Vec<String> {
    let manifest = fs::read_to_string(unpacked(data_crate).join("Cargo.toml")).unwrap();
    let mut inside = false;
    manifest
        .lines()
        .filter(|line| {
            if line.starts_with('[') {
                inside = line.starts_with("[package.metadata.sources.");
            }
            inside && !line.is_empty()
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn the_two_crates_have_data_from_the_same_unicode() {
    // What each says its data was made from, where cargo's registry can be
    // read: not on phones, whose tests run on an emulator or a simulator.
    #[cfg(not(phone))]
    {
        let from = sources("icu_normalizer_data");
        assert!(
            from.iter()
                .any(|l| l.contains("sources.icuexport]") || l.contains("sources.unicode]")),
            "it says which release: {from:?}"
        );
        assert_eq!(
            from,
            sources("icu_properties_data"),
            "update icu_normalizer and icu_properties together"
        );
    }

    // And the data itself, whatever the packages say. Each Unicode version
    // with a new mark gives it a combining class, and both crates have those.
    let normalizer = CanonicalCombiningClassMapBorrowed::new();
    let decomposition = CanonicalDecompositionBorrowed::new();
    let properties = CodePointMapData::<CanonicalCombiningClass>::new();
    let mut marks = 0;
    for c in every_char() {
        let class = normalizer.get_u8(c);
        assert_eq!(
            class,
            properties.get(c).0,
            "U+{:04X}'s combining class",
            u32::from(c)
        );
        marks += usize::from(class != 0);
        // Nothing NFC would change is a character one has and the other
        // doesn't.
        let changes = !matches!(decomposition.decompose(c), Decomposed::Default);
        assert!(
            !((class != 0 || changes) && is_unassigned(c)),
            "U+{:04X} isn't assigned, but NFC changes it",
            u32::from(c)
        );
    }
    assert!(marks > 900, "{marks} marks");
}

#[test]
fn the_data_is_unicode_17_or_later() {
    let v = &vectors()["password"]["unicode17"];
    let typed = String::from_utf8(b64(&v["utf8"])).unwrap();
    assert_eq!(nfc(&typed).as_bytes(), b64(&v["nfcUtf8"]));
    // What Unicode 15's NFC would leave.
    assert_ne!(nfc(&typed).as_bytes(), b64(&v["unicode15Utf8"]));
    assert!(!is_unassigned('\u{1acf}'));
}

/// Unicode's NormalizationTest.txt for the crate's version: from the locked
/// icu_normalizer's own published tests, in cargo's registry, so nothing is
/// downloaded or copied into this repo. Both of its conformance rules for
/// NFC, through `take`. Not on phones, whose tests can't see the registry:
/// the computers' run it, on the same code.
#[cfg(not(phone))]
#[test]
fn unicodes_own_test_of_nfc_passes() {
    let path = unpacked("icu_normalizer").join("tests/data/NormalizationTest.txt");
    let test = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let version = test
        .strip_prefix("# NormalizationTest-")
        .and_then(|rest| rest.split('.').next())
        .and_then(|major| major.parse::<u32>().ok())
        .expect("it says which Unicode it's for");
    assert!(version >= 17, "it's Unicode {version}'s");

    let parse = |column: &str| -> String {
        column
            .split(' ')
            .map(|hex| char::from_u32(u32::from_str_radix(hex, 16).unwrap()).unwrap())
            .collect()
    };
    let mut part = 0;
    let mut in_part_1 = HashSet::new();
    let mut lines = 0;
    for line in test.lines() {
        if let Some(number) = line.strip_prefix("@Part") {
            part = number[..1].parse().unwrap();
        } else if !line.is_empty() && !line.starts_with('#') {
            let columns: Vec<String> = line.split(';').take(5).map(parse).collect();
            let [c1, c2, c3, c4, c5] = &columns[..] else {
                panic!("not 5 columns: {line}");
            };
            for typed in [c1, c2, c3] {
                assert_eq!(&nfc(typed), c2, "{line}");
            }
            for typed in [c4, c5] {
                assert_eq!(&nfc(typed), c4, "{line}");
            }
            if part == 1 {
                in_part_1.insert(c1.chars().next().unwrap());
            }
            lines += 1;
        }
    }
    assert!(lines > 20_000, "{lines} lines");
    assert!(in_part_1.len() > 15_000, "{} in part 1", in_part_1.len());
    // Every other character is its own NFC. (U+0000 and U+FFFD are never in
    // a master password, and the unassigned ones hold too.)
    for c in every_char().filter(|c| !matches!(c, '\0' | '\u{fffd}') && !in_part_1.contains(c)) {
        let mut utf8 = [0; 4];
        let typed = &*c.encode_utf8(&mut utf8);
        assert_eq!(nfc(typed), typed, "U+{:04X}", u32::from(c));
    }
}

#[test]
fn what_can_be_set_is_the_vectors() {
    let setting = &vectors()["password"]["setting"];
    assert_eq!(setting["fewest"], FEWEST as u64);
    let cases = setting["cases"].as_array().unwrap();
    assert_eq!(cases.len(), 13);
    for case in cases {
        let about = text(&case["about"]);
        let typed = b64(&case["utf8"]);
        let answer = NewMasterPassword::for_setting(&typed).map(|_| ());
        match text(&case["answer"]) {
            "ok" => assert!(
                matches!(answer, Ok(()) | Err(CantSet::NotStrong)),
                "{about}: {answer:?}"
            ),
            "tooShort" => assert_eq!(answer, Err(CantSet::TooShort), "{about}"),
            "unassigned" => assert_eq!(answer, Err(CantSet::Unassigned), "{about}"),
            "notText" => assert_eq!(answer, Err(CantSet::NotText), "{about}"),
            other => panic!("{about}: {other}"),
        }
        if let Some(counted) = case["counted"].as_u64() {
            let Ok(password) = take(&typed) else {
                panic!("{about}: it's text");
            };
            assert_eq!(password.characters() as u64, counted, "{about}");
        }
    }
}

#[test]
fn only_the_first_problem_is_said() {
    let problem = |typed: &[u8]| NewMasterPassword::for_setting(typed).unwrap_err();
    // Each has every problem after its own.
    assert_eq!(problem(b"\xff"), CantSet::NotText);
    assert_eq!(problem("\0\u{40000}".as_bytes()), CantSet::NotText);
    assert_eq!(problem("\u{fffd}\u{fdd0}".as_bytes()), CantSet::NotText);
    assert_eq!(problem("\u{40000}".as_bytes()), CantSet::Unassigned);
    assert_eq!(problem("\u{10ffff}".as_bytes()), CantSet::Unassigned);
    assert_eq!(problem(b""), CantSet::TooShort);
    assert_eq!(problem(b"password123"), CantSet::TooShort);
    assert_eq!(problem(b"password1234"), CantSet::NotStrong);
    assert_eq!(problem(&[b' '; 12]), CantSet::NotStrong);
    // 4 of 4 is strong, and 3 of 4 isn't.
    for (typed, score) in [("trombone-kettle-violet-anchor", 4), ("monkeybanana7", 3)] {
        assert_eq!(health::strength(typed, &[]), score, "{typed}");
        assert_eq!(
            NewMasterPassword::for_setting(typed.as_bytes()).is_ok(),
            score == 4,
            "{typed}"
        );
    }
}

#[test]
fn strength_and_length_are_of_the_password_in_nfc() {
    // 11 characters in NFC, and 22 as typed.
    let typed = "e\u{301}".repeat(11);
    assert_eq!(typed.chars().count(), 22);
    assert_eq!(
        NewMasterPassword::for_setting(typed.as_bytes()).unwrap_err(),
        CantSet::TooShort
    );
    // Strong as typed, with some of its letters the Kelvin sign (U+212A),
    // and not in NFC, where each is a plain K.
    let typed = "\u{212a}\u{212a}\u{212a}\u{212a}K\u{212a}KKKK\u{212a}K";
    assert_eq!(health::strength(typed, &[]), STRONG);
    assert_eq!(nfc(typed), "K".repeat(12));
    assert_eq!(
        NewMasterPassword::for_setting(typed.as_bytes()).unwrap_err(),
        CantSet::NotStrong
    );
}

#[test]
fn opening_refuses_only_text_that_isnt_whole_and_calls_it_a_wrong_password() {
    for broken in [
        &b"\xff"[..],
        b"half a pair \xed\xa0\xbd",
        b"cut short caf\xc3",
        b"a zero byte \0 in it",
        "replaced \u{fffd} here".as_bytes(),
        // An update wouldn't help with these either.
        "\u{40000} \0".as_bytes(),
    ] {
        assert_eq!(
            MasterPassword::for_opening(broken).unwrap_err(),
            FileError::WrongPassword {
                unknown_character: false
            }
        );
    }
    for (typed, unknown) in [
        ("", false),
        ("short", false),
        (" private use \u{e000} ", false),
        ("\u{1acf}", false),
        ("a later character \u{40000}", true),
        ("a noncharacter \u{fdd0}", true),
    ] {
        let password = MasterPassword::for_opening(typed.as_bytes()).unwrap();
        assert_eq!(password.nfc(), typed);
        assert_eq!(password.unknown_character(), unknown, "{typed:?}");
    }
}

#[test]
fn nothing_but_nfc_is_done_to_a_password() {
    // Not trimmed, folded, or put in NFKC, and a byte order mark stays.
    for typed in [" \t\n Ab ", "\u{feff}Ab", "\u{ff21}\u{fb01}", "\u{200d}"] {
        assert_eq!(nfc(typed), typed);
    }
}

#[test]
fn the_normalized_copy_never_moves() {
    // The most NFC makes of one character is three times its UTF-8
    // (U+1D160 is one), so the most it makes of any text is too.
    let mut most = 0.0f64;
    for c in every_char().filter(|c| !matches!(c, '\0' | '\u{fffd}')) {
        let typed = c.to_string();
        most = most.max(nfc(&typed).len() as f64 / typed.len() as f64);
    }
    assert_eq!(most, MOST_LONGER as f64);

    for typed in [
        "\u{1d160}".repeat(5_000),
        "\u{fb2c}".repeat(5_000),
        "e\u{301}".repeat(5_000),
        "plain text ".repeat(5_000),
        "a\u{323}\u{307}\u{1acf}".repeat(5_000),
    ] {
        let mut room = Room::for_nfc_of(&typed).unwrap();
        let before = (room.0.as_ptr(), room.0.capacity());
        assert!(before.1 >= typed.len() * 3);
        ComposingNormalizerBorrowed::new_nfc()
            .normalize_to(&typed, &mut room)
            .unwrap();
        assert_eq!((room.0.as_ptr(), room.0.capacity()), before);
    }
    // With no room for more, it refuses, and nothing moves.
    let mut room = Room::for_nfc_of("a").unwrap();
    let before = (room.0.as_ptr(), room.0.capacity());
    let too_much = "a".repeat(before.1 + 1);
    assert!(room.write_str(&too_much).is_err());
    assert!(room.write_str(&too_much[1..]).is_ok());
    assert!(room.write_char('a').is_err());
    assert_eq!((room.0.as_ptr(), room.0.capacity()), before);
}

#[test]
fn a_password_never_prints() {
    let typed = "trombone-kettle-violet-anchor".as_bytes();
    assert_eq!(
        format!(
            "{:?} {:?}",
            MasterPassword::for_opening(typed).unwrap(),
            NewMasterPassword::for_setting(typed).unwrap()
        ),
        "MasterPassword(..) NewMasterPassword(..)"
    );
}
