//! A local vault's file (src/local), taken apart: every byte of a whole one
//! changed, every length it can be cut to, and random edits, some of them
//! made by someone with its key. None may stop the app, open as anything but
//! what was saved, or take memory for what a file only says is there. And
//! what's left in the KDF's memory once it's freed: nothing.
//!
//! It's a test of its own because it watches every allocation. The vectors
//! are in src/local/tests. A file is opened with its user key here, not its
//! password, so each try takes microseconds.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::io::Cursor;
use std::panic::{catch_unwind, AssertUnwindSafe};

use base64::{engine::general_purpose::STANDARD, Engine};
use hmac::{Hmac, Mac};
use passbundle_core::crypto::{FileToEncrypt, SymmetricKey};
use passbundle_core::local::{Checked, FileError, MasterPassword, Opened};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The system's allocator, counting what each thread takes, and looking at
/// the KDF's memory as it's freed.
struct Watched;

#[global_allocator]
static ALLOCATOR: Watched = Watched;

thread_local! {
    static IN_USE: Cell<usize> = const { Cell::new(0) };
    static PEAK: Cell<usize> = const { Cell::new(0) };
    static LARGEST: Cell<usize> = const { Cell::new(0) };
    /// How many times the KDF's memory was freed, and how many of those
    /// weren't all zeros.
    static FREED: Cell<usize> = const { Cell::new(0) };
    static NOT_WIPED: Cell<usize> = const { Cell::new(0) };
}

/// Argon2's blocks are the only thing here this large, on this boundary.
fn is_kdf_memory(layout: Layout) -> bool {
    layout.size() >= 1024 * 1024 && layout.align() == 64
}

// Each `Cell` is made without allocating and never dropped, so it's there
// for as long as its thread is.
unsafe impl GlobalAlloc for Watched {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let in_use = IN_USE.get().saturating_add(layout.size());
        IN_USE.set(in_use);
        PEAK.set(PEAK.get().max(in_use));
        LARGEST.set(LARGEST.get().max(layout.size()));
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        IN_USE.set(IN_USE.get().saturating_sub(layout.size()));
        if is_kdf_memory(layout) {
            // Still allocated, and every block of it was written.
            let bytes = unsafe { std::slice::from_raw_parts(at, layout.size()) };
            let (_, words, _) = unsafe { bytes.align_to::<u64>() };
            FREED.set(FREED.get() + 1);
            if words.iter().any(|word| *word != 0) {
                NOT_WIPED.set(NOT_WIPED.get() + 1);
            }
        }
        unsafe { System.dealloc(at, layout) }
    }
}

/// What `run` gives, the most this thread had at once on top of what it had
/// before, and the largest single allocation.
fn watching<T>(run: impl FnOnce() -> T) -> (T, usize, usize) {
    let before = IN_USE.get();
    PEAK.set(before);
    LARGEST.set(0);
    let result = run();
    (result, PEAK.get().saturating_sub(before), LARGEST.get())
}

/// The most opening a small file takes: the 64 KiB its body is hashed in,
/// and a few times the file. A length that's only said to be there (up to
/// 64 MiB, or 2 GiB) would be far more.
fn most_for(file: &[u8]) -> usize {
    128 * 1024 + 8 * file.len()
}

fn vectors() -> Value {
    serde_json::from_str(include_str!("vectors/local-vault-v1.json")).unwrap()
}

fn b64(v: &Value) -> Vec<u8> {
    STANDARD.decode(v.as_str().unwrap()).unwrap()
}

/// One of the vectors' vaults, to change.
struct Sample {
    file: Vec<u8>,
    header: String,
    body_text: String,
    user_key: SymmetricKey,
    header_key: Vec<u8>,
    body_key: SymmetricKey,
}

impl Sample {
    fn new(vault: &Value, save: &Value, file: &Value) -> Sample {
        Sample {
            file: b64(file),
            header: save["header"].as_str().unwrap().to_owned(),
            body_text: save["bodyText"].as_str().unwrap().to_owned(),
            user_key: SymmetricKey::from_bytes(&b64(&vault["userKey"])).unwrap(),
            header_key: b64(&vault["headerKey"]),
            body_key: SymmetricKey::from_bytes(&b64(&vault["bodyKey"])).unwrap(),
        }
    }

    /// The small vault's fourth save.
    fn save_4() -> Sample {
        let v = vectors();
        let save = &v["saves"]["save4"];
        Sample::new(&v["saves"], save, &save["file"])
    }

    /// The vault with everything in it, backed up with its attachments.
    fn backup() -> Sample {
        let vault = &vectors()["vault"];
        Sample::new(vault, vault, &vault["backup"])
    }

    /// Where the header ends and the checksum starts.
    fn header_end(&self) -> usize {
        16 + self.header.len()
    }

    /// Opens it, and what it had in memory to do it.
    fn open(&self, file: &[u8]) -> Result<Opened, FileError> {
        let most = most_for(file);
        let (opened, peak, largest) =
            watching(|| Checked::read(Cursor::new(file))?.open_with_key(&self.user_key));
        assert!(
            peak <= most && largest <= most,
            "took {peak} bytes, {largest} of them at once, for a file of {}",
            file.len()
        );
        opened
    }

    /// Anyone's change: whatever opens is what was saved. Answers whether
    /// it opened.
    fn is_refused_or_the_same(&self, file: &[u8]) -> bool {
        let Ok(opened) = self.open(file) else {
            return false;
        };
        assert_eq!(opened.body.text(), self.body_text, "opened as another");
        let end = self.header_end() + 64;
        assert_eq!(file[..end], self.file[..end], "under another header");
        true
    }

    /// The whole file with this header and body, its checksum and MAC
    /// right, and these bytes after it: what only someone with the key can
    /// make.
    fn signed(&self, header: &[u8], body: &[u8], after: &[u8]) -> Vec<u8> {
        let mut file = self.file[..12].to_vec();
        file.extend_from_slice(&u32::try_from(header.len()).unwrap().to_be_bytes());
        file.extend_from_slice(header);
        let checksum = Sha256::digest(&file);
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&self.header_key).unwrap();
        mac.update(&file);
        file.extend_from_slice(&checksum);
        file.extend_from_slice(&mac.finalize().into_bytes());
        file.extend_from_slice(body);
        file.extend_from_slice(after);
        file
    }

    /// The same, for this body as plain text, with its length and hash
    /// right in the header.
    fn with_body(&self, text: &[u8], after: &[u8]) -> Vec<u8> {
        let mut left = text;
        let mut body = FileToEncrypt::with_room(text.len()).unwrap();
        while !left.is_empty() {
            body.read_from(&mut left, usize::MAX).unwrap();
        }
        let body = body.encrypt(&self.body_key);
        let fields: Value = serde_json::from_str(&self.header).unwrap();
        let header = self
            .header
            .replace(
                &format!("\"bodyLength\":{}", fields["bodyLength"]),
                &format!("\"bodyLength\":{}", body.len()),
            )
            .replace(
                fields["bodySha256"].as_str().unwrap(),
                &STANDARD.encode(Sha256::digest(&body)),
            );
        self.signed(header.as_bytes(), &body, after)
    }

    /// Someone with the key's change: it may open, as a vault that, if it
    /// can be saved, opens again as it was. Answers whether it opened.
    fn is_refused_or_works(&self, file: &[u8]) -> bool {
        let Ok(opened) = self.open(file) else {
            return false;
        };
        let Ok(saved) = opened.vault.save(&opened.body) else {
            return true;
        };
        let mut again = Vec::new();
        saved.file.write_to(&mut again).unwrap();
        let again = self.open(&again).expect("what's saved opens");
        assert_eq!(again.body.text(), opened.body.text());
        assert_eq!(again.vault.saved(), opened.vault.saved() + 1);
        assert_eq!(again.each_attachment(|_| Ok(())), Ok(true));
        true
    }
}

/// SplitMix64: the same numbers every time, for the same seed.
struct Numbers(u64);

impl Numbers {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    /// From 0 to one less than `most`.
    fn below(&mut self, most: usize) -> usize {
        (self.next() % most as u64) as usize
    }

    fn pick<'a, T: ?Sized>(&mut self, from: &[&'a T]) -> &'a T {
        from[self.below(from.len())]
    }
}

/// Up to four edits: bits, bytes, pieces taken out, put in, or moved, and
/// what a parser may trip on.
fn edit(bytes: &mut Vec<u8>, numbers: &mut Numbers, words: &[&[u8]]) {
    for _ in 0..=numbers.below(4) {
        let at = numbers.below(bytes.len() + 1);
        let end = (at + numbers.below(40)).min(bytes.len());
        match numbers.below(8) {
            0 if at < bytes.len() => bytes[at] ^= 1 << numbers.below(8),
            1 if at < bytes.len() => bytes[at] = numbers.next() as u8,
            2 => drop(bytes.drain(at..end)),
            3 => {
                let piece = bytes[at..end].to_vec();
                let to = numbers.below(bytes.len() + 1);
                bytes.splice(to..to, piece);
            }
            4 => bytes.truncate(at),
            5 if at + 4 <= bytes.len() => {
                let number: u32 = *numbers.pick(&[
                    &0,
                    &1,
                    &64,
                    &4096,
                    &4097,
                    &0x7fff_ffff,
                    &0x8000_0000,
                    &u32::MAX,
                ]);
                bytes[at..at + 4].copy_from_slice(&number.to_be_bytes());
            }
            6 => drop(bytes.splice(at..end, numbers.pick(words).iter().copied())),
            _ => drop(bytes.splice(at..at, numbers.pick(words).iter().copied())),
        }
    }
}

/// Runs each case, and says which one failed, and on what file, whether it
/// was a check or a panic. Answers how many files opened.
fn each_case(
    name: &str,
    seed: u64,
    cases: u32,
    case: impl Fn(&mut Numbers) -> Vec<u8>,
    check: impl Fn(&[u8]) -> bool,
) -> u32 {
    let mut opened = 0;
    for number in 0..cases {
        // Each case has its own numbers, so one can be run alone.
        let file = case(&mut Numbers(seed ^ (u64::from(number) << 32)));
        match catch_unwind(AssertUnwindSafe(|| check(&file))) {
            Ok(opens) => opened += u32::from(opens),
            Err(_) => panic!(
                "{name}, case {number} of seed {seed:#x} (what failed is above), the file in base64:\n{}",
                STANDARD.encode(&file)
            ),
        }
    }
    println!("{name}: {opened} of {cases} opened");
    opened
}

const JSON: &[&[u8]] = &[
    b"\"",
    b"\\",
    b"\\u",
    b"\\ud800",
    b"{",
    b"}",
    b"[",
    b"]",
    b",",
    b":",
    b" ",
    b"\n",
    b"\0",
    b"\xff",
    b"\xef\xbb\xbf",
    b"0",
    b"-",
    b"-0",
    b".0",
    b"e0",
    b"1e999",
    b"null",
    b"true",
    b"2.",
    b"|",
    b"=",
    b"[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[[",
    b"{\"a\":{\"a\":{\"a\":{",
    b"9007199254740991",
    b"9007199254740992",
    b"18446744073709551615",
    b"18446744073709551616",
    b"4294967296",
    b"2147483648",
    b"2147483649",
    b"67108864",
    b"67108849",
    b"67108865",
    b"65",
    b"\"saved\":1,",
    b"\"kdf\":1,",
    b"\"keyFile\":1,",
    b"\"bodyLength\":",
    b"\"filesLength\":",
    b"\"ciphers\":[],",
    b"\"files\":[],",
    b"\"length\":65,",
    b"\"id\":\"../../accounts\",",
    b"{\"id\":\"0123456789abcdef0123456789abcdef\",\"length\":9007199254740977},",
];

#[test]
fn no_byte_can_change_and_no_length_is_whole_but_its_own() {
    let sample = Sample::save_4();
    let file = &sample.file;
    let header_end = sample.header_end();
    assert!(sample.open(file).is_ok());
    let mut tried = 0;
    for at in 0..file.len() {
        for bit in 0..8 {
            let mut changed = file.clone();
            changed[at] ^= 1 << bit;
            assert!(sample.open(&changed).is_err(), "bit {bit} of byte {at}");
            tried += 1;
            // With the checksum put right, as anyone can.
            if at < header_end {
                let checksum = Sha256::digest(&changed[..header_end]);
                changed[header_end..header_end + 32].copy_from_slice(&checksum);
                assert!(
                    sample.open(&changed).is_err(),
                    "bit {bit} of byte {at}, with the checksum right"
                );
                tried += 1;
            }
        }
        // Said before a password would be asked for.
        let cut = Checked::read(Cursor::new(&file[..at])).err();
        let wanted = if at < 8 {
            FileError::NotAVault
        } else {
            FileError::NotWhole
        };
        assert_eq!(cut, Some(wanted), "cut to {at}");
        tried += 1;
    }
    assert_eq!(tried, file.len() * 9 + header_end * 8);
}

#[test]
fn random_edits_by_anyone_never_open_as_something_else() {
    for (sample, cases) in [(Sample::save_4(), 10_000), (Sample::backup(), 2_000)] {
        let plain = |numbers: &mut Numbers| {
            let mut file = sample.file.clone();
            edit(&mut file, numbers, JSON);
            file
        };
        let check = |file: &[u8]| sample.is_refused_or_the_same(file);
        let opened = each_case("edited", 0x5041_5353, cases, plain, check);
        // Some edits leave a file as it was, or change only an attachment.
        assert!(opened > 0 && opened < cases / 2, "{opened}");
        // The header alone, with its length and its checksum put right, and
        // the MAC it had.
        let header_end = sample.header_end();
        let checksummed = |numbers: &mut Numbers| {
            let mut header = sample.header.clone().into_bytes();
            edit(&mut header, numbers, JSON);
            let mut file = sample.file[..12].to_vec();
            file.extend_from_slice(&u32::try_from(header.len()).unwrap().to_be_bytes());
            file.extend_from_slice(&header);
            let checksum = Sha256::digest(&file);
            file.extend_from_slice(&checksum);
            file.extend_from_slice(&sample.file[header_end + 32..]);
            file
        };
        let opened = each_case("its checksum right", 0x4255_4e44, cases, checksummed, check);
        assert!(opened > 0 && opened < cases / 2, "{opened}");
    }
}

#[test]
fn random_edits_by_someone_with_the_key_never_stop_the_app() {
    for (sample, cases) in [(Sample::save_4(), 10_000), (Sample::backup(), 1_000)] {
        let body_at = sample.header_end() + 64;
        let body_end = body_at
            + serde_json::from_str::<Value>(&sample.header).unwrap()["bodyLength"]
                .as_u64()
                .unwrap() as usize;
        let header = |numbers: &mut Numbers| {
            let mut header = sample.header.clone().into_bytes();
            edit(&mut header, numbers, JSON);
            sample.signed(
                &header,
                &sample.file[body_at..body_end],
                &sample.file[body_end..],
            )
        };
        let check = |file: &[u8]| sample.is_refused_or_works(file);
        let opened = each_case("a signed header", 0x4b45_5931, cases, header, check);
        assert!(opened > 0 && opened < cases / 2, "{opened}");
        let body = |numbers: &mut Numbers| {
            let mut text = sample.body_text.clone().into_bytes();
            // Near the end, where the list of files is, half the time.
            if numbers.below(2) == 0 {
                let mut end = text.split_off(text.len() - text.len().min(120));
                edit(&mut end, numbers, JSON);
                text.extend_from_slice(&end);
            } else {
                edit(&mut text, numbers, JSON);
            }
            sample.with_body(&text, &sample.file[body_end..])
        };
        // Much of a body's JSON can change and still be a body.
        let opened = each_case("a signed body", 0x4b45_5932, cases, body, check);
        assert!(opened > cases / 10 && opened < cases, "{opened}");
    }
}

/// How many attachments there are is the file's to say, so listing them
/// takes nothing for each: here over a million, in a 15 MB body.
#[test]
fn a_long_list_of_attachments_takes_no_memory_of_its_own() {
    let sample = Sample::save_4();
    let count = 1_000_000;
    let list = vec![r#"{"length":65}"#; count].join(",");
    let text = format!(r#"{{"ciphers":[],"files":[{list}]}}"#);
    drop(list);
    let header = format!("\"filesLength\":{}", 65 * count);
    let sample = Sample {
        header: sample.header.replace("\"filesLength\":0", &header),
        ..sample
    };
    let file = sample.with_body(text.as_bytes(), &[]);
    let (listed, peak, _) = watching(|| {
        let mut source = Checked::read(Cursor::new(&file)).unwrap();
        let opened = source.open_with_key(&sample.user_key).unwrap();
        let mut listed = 0;
        let right = opened.each_attachment(|attachment| {
            listed += usize::from(attachment.id.is_none() && attachment.at.is_none());
            Ok(())
        });
        assert_eq!(right, Ok(true));
        listed
    });
    assert_eq!(listed, count);
    // The body, once, and a little.
    assert!(peak < text.len() + 256 * 1024, "{peak} for {}", text.len());
}

#[test]
fn the_kdfs_memory_is_wiped_before_its_freed() {
    let freed = |run: &dyn Fn()| {
        FREED.set(0);
        NOT_WIPED.set(0);
        run();
        (FREED.get(), NOT_WIPED.get())
    };
    // It's seen when it isn't.
    let not_wiped = || {
        let mut blocks = vec![argon2::Block::default(); 2 * 1024];
        blocks[1_500].as_mut()[7] = 1;
        drop(std::hint::black_box(blocks));
    };
    assert_eq!(freed(&not_wiped), (1, 1));

    let v = vectors();
    let file = b64(&v["saves"]["save4"]["file"]);
    let open = |typed: &[u8]| {
        Checked::read(Cursor::new(&file[..]))
            .unwrap()
            .open(&MasterPassword::for_opening(typed).unwrap())
            .is_ok()
    };
    let right = v["saves"]["password"].as_str().unwrap().as_bytes();
    assert_eq!(freed(&|| assert!(open(right))), (1, 0));
    assert_eq!(freed(&|| assert!(!open(b"wrong"))), (1, 0));
    // All 64 MiB, at once.
    let (_, peak, largest) = watching(|| open(right));
    assert_eq!(largest, 64 * 1024 * 1024);
    assert!(peak < 65 * 1024 * 1024, "{peak}");
}
