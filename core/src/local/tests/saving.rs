//! Keeping a local vault on the disk (folders.rs, saving.rs, disk.rs), on
//! real files in folders of the tests' own, never the app's: a first save,
//! a later one (with hard links where the system has them, and copying),
//! a new master password, and choosing a previous copy, each stopped before
//! and after every file operation and halfway through every write, each
//! with every operation failing instead, and then started again from what's
//! on the disk. The same runs under a model of a power cut are power.rs;
//! links are links.rs; two processes are processes.rs.

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use super::super::disk::layer::{self, Fault, Op, Plan, Run, When};
use super::super::*;
use crate::crypto::SymmetricKey;

/// What an act answers.
type Answer<T> = std::result::Result<T, KeepError>;

const PASSWORD: &[u8] = b"tq7-Vbx!92kLmz#Rw4pe";
const NEW_PASSWORD: &[u8] = b"Zr4#pLq8-vWm2!xKt9sb";

/// A new vault's keys: made once, since the KDF takes a moment.
pub(super) fn keys() -> &'static Unlocked {
    static KEYS: OnceLock<Unlocked> = OnceLock::new();
    KEYS.get_or_init(|| {
        Unlocked::create(&NewMasterPassword::for_setting(PASSWORD).unwrap()).unwrap()
    })
}

/// Another vault's keys, under another password.
pub(super) fn other_keys() -> &'static Unlocked {
    static KEYS: OnceLock<Unlocked> = OnceLock::new();
    KEYS.get_or_init(|| {
        Unlocked::create(&NewMasterPassword::for_setting(NEW_PASSWORD).unwrap()).unwrap()
    })
}

/// Another vault's file, whole: its own id and keys.
fn another_vault() -> Vec<u8> {
    let sandbox = Sandbox::new();
    let local = Local::in_app_folder(&sandbox.app());
    let kept = local.make(other_keys(), &body_n(0)).unwrap();
    fs::read(sandbox.vault_dir(kept.id()).join("vault")).unwrap()
}

/// A body with these items, as text.
pub(super) fn text_with(items: &[String]) -> String {
    let ciphers: Vec<String> = items
        .iter()
        .map(|id| format!(r#"{{"id":"{id}","name":"{id}"}}"#))
        .collect();
    format!(
        r#"{{"name":"Test","folders":[],"ciphers":[{}],"files":[]}}"#,
        ciphers.join(",")
    )
}

pub(super) fn body_of(text: &str) -> Body {
    Body::new(Zeroizing::new(text.to_owned())).unwrap()
}

/// The body saved the nth time: items 0 to n.
pub(super) fn text_n(n: usize) -> String {
    text_with(&(0..=n).map(|n| n.to_string()).collect::<Vec<_>>())
}

pub(super) fn body_n(n: usize) -> Body {
    body_of(&text_n(n))
}

/// A folder of a test's own, deleted when it's dropped.
pub(super) struct Sandbox(PathBuf);

impl Sandbox {
    pub(super) fn new() -> Sandbox {
        let dir = std::env::temp_dir().join(format!("pb-local-{}", uuid::Uuid::new_v4().simple()));
        fs::create_dir_all(dir.join("app")).unwrap();
        fs::create_dir_all(dir.join("outside")).unwrap();
        Sandbox(dir)
    }

    /// The folder everything of the test's is in.
    pub(super) fn root(&self) -> &Path {
        &self.0
    }

    /// The app's folder.
    pub(super) fn app(&self) -> PathBuf {
        self.0.join("app")
    }

    /// A folder beside the app's, which nothing may touch.
    pub(super) fn outside(&self) -> PathBuf {
        self.0.join("outside")
    }

    pub(super) fn vault_dir(&self, id: &FolderId) -> PathBuf {
        self.app().join("local").join(id.as_str())
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Copies a folder, and what's in it, as plain files and folders.
pub(super) fn copy_tree(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(entry.file_name()));
        } else if kind.is_file() {
            fs::copy(entry.path(), to.join(entry.file_name())).unwrap();
        }
    }
}

/// What's in a folder, every file's bytes by its path in it: to compare.
pub(super) type Snapshot = Vec<(PathBuf, Option<Vec<u8>>)>;

pub(super) fn snapshot(dir: &Path) -> Snapshot {
    let mut all = Vec::new();
    fn walk(base: &Path, dir: &Path, all: &mut Snapshot) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries {
            let entry = entry.unwrap();
            let path = entry.path();
            let name = path.strip_prefix(base).unwrap().to_owned();
            let kind = entry.file_type().unwrap();
            if kind.is_dir() {
                all.push((name, None));
                walk(base, &path, all);
            } else {
                all.push((name, fs::read(&path).ok()));
            }
        }
    }
    walk(dir, dir, &mut all);
    all.sort();
    all
}

/// The vault opened from the disk, with its user key.
pub(super) fn open_kept(local: &Local, id: &FolderId, key: &SymmetricKey) -> (Kept, Body) {
    match local.open(id).unwrap() {
        Opening::Whole(mut whole) => whole.open_with_key(key).unwrap(),
        other => panic!("not whole: {other:?}"),
    }
}

/// A vault made, then saved `saves` more times: items 0 to `saves`, with
/// the saves before it as previous copies.
pub(super) struct Template {
    pub(super) sandbox: Sandbox,
    pub(super) id: FolderId,
    pub(super) saves: usize,
}

pub(super) fn template(saves: usize) -> Template {
    let sandbox = Sandbox::new();
    let local = Local::in_app_folder(&sandbox.app());
    let mut kept = local.make(keys(), &body_n(0)).unwrap();
    for n in 1..=saves {
        kept.save(&body_n(n)).unwrap();
    }
    Template {
        id: kept.id().clone(),
        sandbox,
        saves,
    }
}

/// What a case runs on: a copy of a template, and the vault opened from it.
pub(super) struct Ready {
    pub(super) sandbox: Sandbox,
    pub(super) local: Local,
    pub(super) id: Option<FolderId>,
    pub(super) kept: Option<Kept>,
}

pub(super) fn ready_from(template: &Template) -> Ready {
    let sandbox = Sandbox::new();
    copy_tree(&template.sandbox.app(), &sandbox.app());
    let local = Local::in_app_folder(&sandbox.app());
    let (kept, body) = open_kept(&local, &template.id, keys().user_key());
    assert_eq!(body.text(), text_n(template.saves));
    Ready {
        sandbox,
        local,
        id: Some(template.id.clone()),
        kept: Some(kept),
    }
}

/// An empty app folder, for making a vault.
pub(super) fn ready_empty() -> Ready {
    let sandbox = Sandbox::new();
    let local = Local::in_app_folder(&sandbox.app());
    Ready {
        sandbox,
        local,
        id: None,
        kept: None,
    }
}

/// Runs `act` once without stopping, to know its operations, then once
/// stopped before each, once after each, and once halfway through each
/// write and copy, each time on a new copy from `ready`, and has `restart`
/// look at what's left on the disk with nothing in memory. `plan` is what
/// every run has besides (links refused, say). Gives how many stops.
pub(super) fn every_stop(
    plan: impl Fn() -> Plan,
    ready: impl Fn() -> Ready,
    act: impl Fn(&mut Ready) -> Answer<()>,
    restart: impl Fn(&Ready, &str),
) -> usize {
    let mut whole = ready();
    let (answer, run) = layer::run(plan(), || act(&mut whole));
    answer.unwrap();
    restart(&whole, "not stopped");
    let mut stops = 0;
    for (at, (op, path)) in run.seen.iter().enumerate() {
        let mut whens = vec![When::Before];
        // Only one that did what it does has an after: not a hard link the
        // system refused, say, where the act then copies instead.
        if run.finished.contains(&at) {
            whens.push(When::After);
        }
        if matches!(op, Op::Write | Op::Copy) {
            whens.push(When::Halfway);
        }
        for when in whens {
            let mut case = ready();
            let mut stopped = plan();
            stopped.stop = Some((at, when));
            let (_, run) = layer::run(stopped, || act(&mut case));
            let what = format!("stopped {when:?} {op:?} #{at} on {}", path.display());
            assert!(run.stopped, "{what}: didn't stop");
            // Nothing of the run is kept in memory: as after a crash.
            case.kept = None;
            restart(&case, &what);
            stops += 1;
        }
    }
    stops
}

/// The operations an act makes, run once on a copy from `ready`.
pub(super) fn operations(
    plan: Plan,
    ready: impl Fn() -> Ready,
    act: impl Fn(&mut Ready) -> Answer<()>,
) -> Run {
    let mut case = ready();
    let (answer, run) = layer::run(plan, || act(&mut case));
    answer.unwrap();
    run
}

/// After a later save stopped, failed, or lost power: the vault on the disk
/// is whole and is the old save or the new one, and if it's the new one,
/// `previous-1` is the old one. Then the next save works, from what's on
/// the disk, and leaves no partial file.
pub(super) fn after_a_save(case: &Ready, what: &str, old: &str, new: &str) {
    let id = case.id.as_ref().unwrap();
    let (mut kept, body) = open_kept(&case.local, id, keys().user_key());
    assert!(
        body.text() == old || body.text() == new,
        "{what}: vault is neither"
    );
    if body.text() == new && old != new {
        let previous = fs::read(case.sandbox.vault_dir(id).join("previous-1")).unwrap();
        let mut checked = Checked::read(std::io::Cursor::new(previous)).unwrap();
        let opened = checked.open_with_key(keys().user_key()).unwrap();
        assert_eq!(
            opened.body.text(),
            old,
            "{what}: previous-1 isn't the old save"
        );
    }
    next_save_works(case, &mut kept, what);
}

/// After a save that failed or was refused: the vault on the disk is
/// `text`, and the next save works.
pub(super) fn vault_is(case: &Ready, what: &str, text: &str) {
    let id = case.id.as_ref().unwrap();
    let (mut kept, body) = open_kept(&case.local, id, keys().user_key());
    assert_eq!(body.text(), text, "{what}");
    next_save_works(case, &mut kept, what);
}

/// The vault saves again, from what's on the disk, and opens to that.
pub(super) fn next_save_works(case: &Ready, kept: &mut Kept, what: &str) {
    saves_again(&case.local, &case.sandbox, kept, what);
}

pub(super) fn saves_again(local: &Local, sandbox: &Sandbox, kept: &mut Kept, what: &str) {
    let next = text_with(&["next".to_owned()]);
    kept.save(&body_of(&next))
        .unwrap_or_else(|error| panic!("{what}: the next save: {error:?}"));
    let key = kept.vault().user_key().clone();
    let (_, body) = open_kept(local, kept.id(), &key);
    assert_eq!(body.text(), next, "{what}");
    let dir = sandbox.vault_dir(kept.id());
    assert!(!dir.join("vault.partial").exists(), "{what}");
    assert!(!dir.join("previous.partial").exists(), "{what}");
}

/// Whether this system lets the tests' folders have hard links. Android
/// refuses them to the shell user the phone tests run as (and, as far as
/// we know its rules, to apps), so there every save keeps the old file by
/// copying it, and the runs that would use hard links copy too. Anywhere
/// else they have to work.
pub(super) fn hard_links_work() -> bool {
    static WORK: OnceLock<bool> = OnceLock::new();
    *WORK.get_or_init(|| {
        let sandbox = Sandbox::new();
        let file = sandbox.outside().join("file");
        fs::write(&file, "x").unwrap();
        let linked = fs::hard_link(&file, sandbox.outside().join("link"));
        assert!(
            linked.is_ok() || cfg!(target_os = "android"),
            "hard links refused: {linked:?}"
        );
        linked.is_ok()
    })
}

/// That an act with no links refused by its plan kept the old file the way
/// this system lets it: a hard link where they work, a copy where the
/// system refuses them. Gives which, for the test's count.
pub(super) fn kept_the_systems_way(run: &Run, what: &str) -> &'static str {
    let finished = |kind| run.finished.iter().any(|&at| run.seen[at].0 == kind);
    if hard_links_work() {
        assert!(finished(Op::Link) && !finished(Op::Copy), "{what}");
        "with hard links"
    } else {
        assert!(!finished(Op::Link) && finished(Op::Copy), "{what}");
        "copying, since this system refuses hard links"
    }
}

fn links_refused() -> Plan {
    Plan {
        fail_until: Some((Op::Link, Fault::Unsupported, far_off())),
        ..Plan::default()
    }
}

fn far_off() -> Instant {
    Instant::now() + Duration::from_secs(3600)
}

fn save(case: &mut Ready, n: usize) -> Answer<()> {
    case.kept.as_mut().unwrap().save(&body_n(n))
}

#[test]
fn a_later_save_stopped_anywhere_leaves_one_whole_vault_and_the_next_save_works() {
    let template = template(4);
    let (old, new) = (text_n(4), text_n(5));
    let run = operations(
        Plan::default(),
        || ready_from(&template),
        |case| save(case, 5),
    );
    let way = kept_the_systems_way(&run, "a later save");
    let stops = every_stop(
        Plan::default,
        || ready_from(&template),
        |case| save(case, 5),
        |case, what| after_a_save(case, what, &old, &new),
    );
    println!("a later save, {way}: {stops} stops");
    assert!(stops >= 28);
}

#[test]
fn a_later_save_where_links_are_refused_copies_and_stopped_anywhere_leaves_one_whole_vault() {
    let template = template(4);
    let (old, new) = (text_n(4), text_n(5));
    let run = operations(
        links_refused(),
        || ready_from(&template),
        |case| save(case, 5),
    );
    assert!(run.seen.iter().any(|(op, _)| *op == Op::Copy));
    let stops = every_stop(
        links_refused,
        || ready_from(&template),
        |case| save(case, 5),
        |case, what| after_a_save(case, what, &old, &new),
    );
    println!("a later save, copying: {stops} stops");
}

#[test]
fn a_save_keeps_three_previous_copies_newest_first_and_the_vault_counts_up() {
    let template = template(5);
    let dir = template.sandbox.vault_dir(&template.id);
    for (name, n) in [
        ("vault", 5),
        ("previous-1", 4),
        ("previous-2", 3),
        ("previous-3", 2),
    ] {
        let file = fs::read(dir.join(name)).unwrap();
        let mut checked = Checked::read(std::io::Cursor::new(file)).unwrap();
        assert_eq!(checked.header().saved(), n as u64 + 1, "{name}");
        let opened = checked.open_with_key(keys().user_key()).unwrap();
        assert_eq!(opened.body.text(), text_n(n), "{name}");
    }
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    assert_eq!(
        names,
        ["lock", "previous-1", "previous-2", "previous-3", "vault"]
    );
}

/// The first save of a new vault, stopped anywhere: either no folder, a
/// folder that lists as being made (which cancels, and nothing in it opens
/// as a vault), or a whole vault that's the one made, which saves again.
#[test]
fn making_a_vault_stopped_anywhere_never_leaves_something_that_looks_like_one() {
    let made = text_n(0);
    let stops = every_stop(Plan::default, ready_empty, make, |case, what| {
        after_making(case, what, &made)
    });
    println!("making a vault: {stops} stops");
    assert!(stops >= 20);
}

fn make(case: &mut Ready) -> Answer<()> {
    let kept = case.local.make(keys(), &body_n(0))?;
    case.id = Some(kept.id().clone());
    case.kept = Some(kept);
    Ok(())
}

pub(super) fn after_making(case: &Ready, what: &str, made: &str) {
    let found = case.local.list().unwrap();
    assert!(found.len() <= 1, "{what}: {found:?}");
    match found.first() {
        None => {}
        Some(Found::Vault(id)) => {
            let dir = case.sandbox.vault_dir(id);
            assert!(dir.join("vault").exists(), "{what}");
            let (mut kept, body) = open_kept(&case.local, id, keys().user_key());
            assert_eq!(body.text(), made, "{what}");
            saves_again(&case.local, &case.sandbox, &mut kept, what);
        }
        Some(Found::BeingMade(id)) => {
            match case.local.open(id).unwrap() {
                Opening::NotWhole {
                    why: None,
                    previous: None,
                } => {}
                other => panic!("{what}: {other:?}"),
            }
            case.local.cancel(id).unwrap();
            assert_eq!(case.local.list().unwrap(), vec![], "{what}");
        }
        Some(other) => panic!("{what}: {other:?}"),
    }
    // Making another works.
    let kept = case.local.make(keys(), &body_n(0)).unwrap();
    let (_, body) = open_kept(&case.local, kept.id(), keys().user_key());
    assert_eq!(body.text(), made, "{what}");
}

/// The new keys and body for template(4)'s vault under NEW_PASSWORD: made
/// once, since the KDF takes a moment.
pub(super) fn new_keys(template: &Template) -> (Unlocked, String) {
    let local = Local::in_app_folder(&template.sandbox.app());
    let (kept, body) = open_kept(&local, &template.id, keys().user_key());
    let password = NewMasterPassword::for_setting(NEW_PASSWORD).unwrap();
    let (new, body) = kept.vault().change_password(&body, &password).unwrap();
    (new, body.text().to_owned())
}

/// After a new master password stopped: the vault opens with the old key
/// to the old body, or with the new key to the new one, and the next save
/// works with whichever.
pub(super) fn after_a_new_password(case: &Ready, what: &str, new: &Unlocked, new_text: &str) {
    let id = case.id.as_ref().unwrap();
    let Opening::Whole(mut whole) = case.local.open(id).unwrap() else {
        panic!("{what}: not whole");
    };
    let (mut kept, body) = match whole.open_with_key(keys().user_key()) {
        Ok((kept, body)) => {
            assert_eq!(body.text(), text_n(4), "{what}");
            (kept, body)
        }
        Err(FileError::Changed) => {
            let (kept, body) = whole.open_with_key(new.user_key()).unwrap();
            assert_eq!(body.text(), new_text, "{what}");
            (kept, body)
        }
        Err(error) => panic!("{what}: {error:?}"),
    };
    drop(body);
    next_save_works(case, &mut kept, what);
}

#[test]
fn a_new_master_password_stopped_anywhere_leaves_the_old_one_or_the_new_one_whole() {
    let template = template(4);
    let (new, new_text) = new_keys(&template);
    let change = |case: &mut Ready| {
        case.kept
            .as_mut()
            .unwrap()
            .change_to(&new, &body_of(&new_text))
            .map(|_| ())
    };
    let run = operations(Plan::default(), || ready_from(&template), change);
    let way = kept_the_systems_way(&run, "a new master password");
    let stops = every_stop(
        Plan::default,
        || ready_from(&template),
        change,
        |case, what| after_a_new_password(case, what, &new, &new_text),
    );
    println!("a new master password, {way}: {stops} stops");
}

#[test]
fn a_new_master_password_deletes_the_previous_copies_only_once_its_file_is_in_place() {
    let template = template(4);
    let (new, new_text) = new_keys(&template);
    let run = operations(
        Plan::default(),
        || ready_from(&template),
        |case| {
            case.kept
                .as_mut()
                .unwrap()
                .change_to(&new, &body_of(&new_text))
                .map(|_| ())
        },
    );
    let ops: Vec<Op> = run.seen.iter().map(|(op, _)| *op).collect();
    let last_rename = ops.iter().rposition(|op| *op == Op::Rename).unwrap();
    let first_delete = ops.iter().position(|op| *op == Op::Delete).unwrap();
    // The rename into place and the folder's flush come before any delete.
    assert!(last_rename < first_delete);
    assert_eq!(ops[last_rename + 1], Op::FlushFolder);
    let deleted: Vec<String> = run
        .seen
        .iter()
        .filter(|(op, _)| *op == Op::Delete)
        .map(|(_, path)| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    assert_eq!(deleted, ["previous-1", "previous-2", "previous-3"]);
    assert_eq!(*ops.last().unwrap(), Op::FlushFolder);

    // A copy that can't be deleted: the new password is saved anyway, and
    // the copy is named as one that still opens with the old one.
    let mut case = ready_from(&template);
    let at = ops.iter().position(|op| *op == Op::Delete).unwrap() + 1;
    let plan = Plan {
        fail: Some((at, Fault::Denied)),
        ..Plan::default()
    };
    let (left, _) = layer::run(plan, || {
        case.kept
            .as_mut()
            .unwrap()
            .change_to(&new, &body_of(&new_text))
    });
    assert_eq!(left.unwrap(), [PreviousCopy::Two]);
    let dir = case.sandbox.vault_dir(case.id.as_ref().unwrap());
    let kept = fs::read(dir.join("previous-2")).unwrap();
    let mut checked = Checked::read(std::io::Cursor::new(kept)).unwrap();
    checked
        .open(&MasterPassword::for_opening(PASSWORD).unwrap())
        .unwrap();
    assert!(!dir.join("previous-1").exists() && !dir.join("previous-3").exists());
    let (_, body) = open_kept(&case.local, case.id.as_ref().unwrap(), new.user_key());
    assert_eq!(body.text(), new_text);

    // The folder's flush after the deletes fails: all three are named.
    let mut case = ready_from(&template);
    let plan = Plan {
        fail: Some((ops.len() - 1, Fault::Broken)),
        ..Plan::default()
    };
    let (left, _) = layer::run(plan, || {
        case.kept
            .as_mut()
            .unwrap()
            .change_to(&new, &body_of(&new_text))
    });
    assert_eq!(left.unwrap(), PreviousCopy::ALL);
}

/// A vault whose `vault` is damaged, with three whole previous copies.
fn damaged() -> Template {
    let template = template(4);
    let path = template.sandbox.vault_dir(&template.id).join("vault");
    let mut file = fs::read(&path).unwrap();
    let last = file.len() - 1;
    file[last] ^= 1;
    fs::write(&path, file).unwrap();
    template
}

fn ready_damaged(template: &Template) -> Ready {
    let sandbox = Sandbox::new();
    copy_tree(&template.sandbox.app(), &sandbox.app());
    Ready {
        local: Local::in_app_folder(&sandbox.app()),
        sandbox,
        id: Some(template.id.clone()),
        kept: None,
    }
}

/// After choosing a previous copy stopped: `vault` is the damaged file as
/// it was, or the copy; choosing again works; and the damaged file is kept.
pub(super) fn after_choosing(case: &Ready, what: &str, damaged: &[u8]) {
    let id = case.id.as_ref().unwrap();
    let dir = case.sandbox.vault_dir(id);
    let vault = fs::read(dir.join("vault")).unwrap();
    if vault == damaged {
        match case.local.open(id).unwrap() {
            Opening::NotWhole {
                why: Some(FileError::Damaged),
                previous: Some(previous),
            } => assert_eq!(previous.copy, PreviousCopy::One, "{what}"),
            other => panic!("{what}: {other:?}"),
        }
        let kept_as = case.local.use_previous(id, PreviousCopy::One).unwrap();
        let kept_as = kept_as.expect("the damaged file is kept");
        assert_eq!(fs::read(dir.join(kept_as)).unwrap(), damaged, "{what}");
    } else {
        // A damaged file kept by the stopped run is never written over.
        let kept: Vec<PathBuf> = fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .filter(|p| {
                p.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("damaged-")
            })
            .collect();
        assert!(
            kept.iter().any(|p| fs::read(p).unwrap() == damaged),
            "{what}"
        );
    }
    let (mut kept, body) = open_kept(&case.local, id, keys().user_key());
    assert_eq!(body.text(), text_n(3), "{what}");
    next_save_works(case, &mut kept, what);
}

#[test]
fn choosing_a_previous_copy_stopped_anywhere_keeps_the_damaged_file_and_never_loses_vault() {
    let template = damaged();
    let damaged_file = fs::read(template.sandbox.vault_dir(&template.id).join("vault")).unwrap();
    let choose = |case: &mut Ready| {
        let kept_as = case
            .local
            .use_previous(case.id.as_ref().unwrap(), PreviousCopy::One)?;
        assert_eq!(kept_as.as_deref(), Some("damaged-1"));
        Ok(())
    };
    let run = operations(Plan::default(), || ready_damaged(&template), choose);
    let way = kept_the_systems_way(&run, "choosing a previous copy");
    let mut stops = every_stop(
        Plan::default,
        || ready_damaged(&template),
        choose,
        |case, what| after_choosing(case, what, &damaged_file),
    );
    stops += every_stop(
        links_refused,
        || ready_damaged(&template),
        choose,
        |case, what| after_choosing(case, what, &damaged_file),
    );
    println!("choosing a previous copy, {way}, then with links refused: {stops} stops");
}

#[test]
fn opening_offers_the_newest_whole_previous_copy_and_never_opens_it_in_vaults_place() {
    let template = damaged();
    let local = Local::in_app_folder(&template.sandbox.app());
    let dir = template.sandbox.vault_dir(&template.id);
    let Opening::NotWhole {
        why: Some(FileError::Damaged),
        previous: Some(previous),
    } = local.open(&template.id).unwrap()
    else {
        panic!()
    };
    assert_eq!(previous.copy, PreviousCopy::One);
    assert_eq!(previous.saved, 4);
    // previous-1 and previous-2 the other way around, as a power cut that
    // undid some moves could leave them: the newest is still offered.
    fs::rename(dir.join("previous-1"), dir.join("swap")).unwrap();
    fs::rename(dir.join("previous-2"), dir.join("previous-1")).unwrap();
    fs::rename(dir.join("swap"), dir.join("previous-2")).unwrap();
    let Opening::NotWhole { previous, .. } = local.open(&template.id).unwrap() else {
        panic!()
    };
    assert_eq!(
        previous.as_ref().map(|p| (p.copy, p.saved)),
        Some((PreviousCopy::Two, 4))
    );
    fs::rename(dir.join("previous-1"), dir.join("swap")).unwrap();
    fs::rename(dir.join("previous-2"), dir.join("previous-1")).unwrap();
    fs::rename(dir.join("swap"), dir.join("previous-2")).unwrap();
    // previous-1 cut short: previous-2 is the newest that's whole, and
    // previous-1 can't be chosen.
    let one = fs::read(dir.join("previous-1")).unwrap();
    fs::write(dir.join("previous-1"), &one[..one.len() - 1]).unwrap();
    let before = snapshot(&template.sandbox.app());
    assert!(matches!(
        local.use_previous(&template.id, PreviousCopy::One),
        Err(KeepError::OnDisk(FileError::NotWhole))
    ));
    assert_eq!(snapshot(&template.sandbox.app()), before);
    let Opening::NotWhole { previous, .. } = local.open(&template.id).unwrap() else {
        panic!()
    };
    assert_eq!(previous.unwrap().copy, PreviousCopy::Two);
    // No vault at all: the same choice, and nothing changed.
    fs::remove_file(dir.join("vault")).unwrap();
    let before = snapshot(&template.sandbox.app());
    let Opening::NotWhole {
        why: None,
        previous: Some(previous),
    } = local.open(&template.id).unwrap()
    else {
        panic!()
    };
    assert_eq!(previous.copy, PreviousCopy::Two);
    assert_eq!(snapshot(&template.sandbox.app()), before);
    // Choosing it with no vault there keeps nothing, and opens.
    assert_eq!(
        local.use_previous(&template.id, PreviousCopy::Two).unwrap(),
        None
    );
    let (_, body) = open_kept(&local, &template.id, keys().user_key());
    assert_eq!(body.text(), text_n(2));
}

/// Each operation of a save failing in turn, with each way it can fail:
/// nothing's reported as saved but where the new file is in place
/// (`NotConfirmed`), the vault on the disk is whole, and trying again saves.
#[test]
fn a_save_whose_operations_fail_one_at_a_time_never_loses_the_vault_and_saves_on_a_second_try() {
    let template = template(4);
    let (old, new) = (text_n(4), text_n(5));
    let mut cases = 0;
    for refused in [false, true] {
        let plan = || {
            if refused {
                links_refused()
            } else {
                Plan::default()
            }
        };
        let run = operations(plan(), || ready_from(&template), |case| save(case, 5));
        if !refused {
            kept_the_systems_way(&run, "a save");
        }
        for (at, (op, path)) in run.seen.iter().enumerate() {
            for (fault, done) in [
                (Fault::Full, false),
                (Fault::ReadOnly, false),
                (Fault::Denied, false),
                (Fault::Broken, false),
                (Fault::Unsupported, false),
                (Fault::Broken, true),
            ] {
                // Only one that did what it does can then say it failed.
                if done && !run.finished.contains(&at) {
                    continue;
                }
                let how = if done {
                    "done, then said"
                } else {
                    "in place of"
                };
                let what = format!("{fault:?} {how} {op:?} #{at} on {}", path.display());
                let mut case = ready_from(&template);
                let mut failing = plan();
                if done {
                    failing.fail_after = Some((at, fault));
                } else {
                    failing.fail = Some((at, fault));
                }
                let (answer, _) = layer::run(failing, || save(&mut case, 5));
                let on_disk = {
                    let (_, body) =
                        open_kept(&case.local, case.id.as_ref().unwrap(), keys().user_key());
                    body.text().to_owned()
                };
                match answer {
                    // A link that fails falls back to a copy, and a rename
                    // into place that says it failed but didn't is found.
                    Ok(()) => {
                        assert!(
                            (*op == Op::Link && !done) || (*op == Op::Rename && done),
                            "{what}"
                        );
                        assert_eq!(on_disk, new, "{what}");
                    }
                    Err(KeepError::NotConfirmed) => {
                        assert_eq!(*op, Op::FlushFolder, "{what}");
                        assert_eq!(on_disk, new, "{what}");
                    }
                    Err(_) => assert_eq!(on_disk, old, "{what}"),
                }
                // The same vault in memory saves on a second try, and that's
                // what's on the disk.
                save(&mut case, 6).unwrap_or_else(|error| panic!("{what}: {error:?}"));
                vault_is(&case, &what, &text_n(6));
                cases += 1;
            }
        }
    }
    println!("a save, each operation failing: {cases} cases");
}

/// Making a vault, a new master password, and choosing a previous copy,
/// with each operation failing in turn: nothing is reported as done but
/// where it is, what's on the disk is whole and one or the other, and
/// trying again works.
#[test]
fn making_a_new_password_and_choosing_a_copy_with_each_operation_failing_lose_nothing() {
    let mut cases = 0;
    // Making a vault: what a failed make made is gone again, but where the
    // vault is in place.
    let run = operations(Plan::default(), ready_empty, make);
    for at in 0..run.seen.len() {
        let mut case = ready_empty();
        let plan = Plan {
            fail: Some((at, Fault::Full)),
            ..Plan::default()
        };
        let (answer, _) = layer::run(plan, || make(&mut case));
        let found = case.local.list().unwrap();
        match answer {
            Err(KeepError::NotConfirmed) => {
                assert!(matches!(found.as_slice(), [Found::Vault(_)]), "#{at}")
            }
            Err(_) => assert_eq!(found, [], "#{at}"),
            Ok(()) => panic!("#{at}: made"),
        }
        make(&mut case).unwrap();
        cases += 1;
    }
    // A new master password.
    let template = template(4);
    let (new, new_text) = new_keys(&template);
    let change = |case: &mut Ready| {
        case.kept
            .as_mut()
            .unwrap()
            .change_to(&new, &body_of(&new_text))
            .map(|_| ())
    };
    let run = operations(Plan::default(), || ready_from(&template), change);
    for at in 0..run.seen.len() {
        let mut case = ready_from(&template);
        let plan = Plan {
            fail: Some((at, Fault::Broken)),
            ..Plan::default()
        };
        let (answer, _) = layer::run(plan, || change(&mut case));
        let id = case.id.clone().unwrap();
        let in_place = matches!(answer, Ok(()) | Err(KeepError::NotConfirmed));
        let key = if in_place {
            new.user_key()
        } else {
            keys().user_key()
        };
        let (_, body) = open_kept(&case.local, &id, key);
        let expected = if in_place {
            new_text.clone()
        } else {
            text_n(4)
        };
        assert_eq!(body.text(), expected, "#{at}");
        // The same vault in memory: its next save works, under whichever
        // key is in place.
        let kept = case.kept.as_mut().unwrap();
        if !in_place {
            kept.change_to(&new, &body_of(&new_text)).unwrap();
        }
        kept.save(&body_of(&new_text)).unwrap();
        cases += 1;
    }
    // Choosing a previous copy.
    let damaged = damaged();
    let damaged_file = fs::read(damaged.sandbox.vault_dir(&damaged.id).join("vault")).unwrap();
    let choose = |case: &mut Ready| {
        case.local
            .use_previous(case.id.as_ref().unwrap(), PreviousCopy::One)
            .map(|_| ())
    };
    let run = operations(Plan::default(), || ready_damaged(&damaged), choose);
    for at in 0..run.seen.len() {
        let mut case = ready_damaged(&damaged);
        let plan = Plan {
            fail: Some((at, Fault::Denied)),
            ..Plan::default()
        };
        let (answer, _) = layer::run(plan, || choose(&mut case));
        let dir = case.sandbox.vault_dir(case.id.as_ref().unwrap());
        let vault = fs::read(dir.join("vault")).unwrap();
        match answer {
            Ok(()) | Err(KeepError::NotConfirmed) => assert_ne!(vault, damaged_file, "#{at}"),
            Err(_) => assert_eq!(vault, damaged_file, "#{at}"),
        }
        after_choosing(&case, &format!("#{at}"), &damaged_file);
        cases += 1;
    }
    println!("making, a new password, and choosing, each operation failing: {cases} cases");
}

/// A save whose last flush fails: `vault` is the new file, the caller is
/// told it wasn't saved, and the next save doesn't take the new file for
/// someone else's, counts on from it, and is saved.
#[test]
fn a_save_the_disk_doesnt_confirm_is_the_next_saves_starting_point() {
    let template = template(4);
    let run = operations(
        Plan::default(),
        || ready_from(&template),
        |case| save(case, 5),
    );
    let last = run.seen.len() - 1;
    assert_eq!(run.seen[last].0, Op::FlushFolder);
    let mut case = ready_from(&template);
    let plan = Plan {
        fail: Some((last, Fault::Broken)),
        ..Plan::default()
    };
    let (answer, _) = layer::run(plan, || save(&mut case, 5));
    assert!(matches!(answer, Err(KeepError::NotConfirmed)));
    let id = case.id.clone().unwrap();
    let file = fs::read(case.sandbox.vault_dir(&id).join("vault")).unwrap();
    assert_eq!(
        Checked::read(std::io::Cursor::new(file))
            .unwrap()
            .header()
            .saved(),
        6
    );
    save(&mut case, 6).unwrap();
    let file = fs::read(case.sandbox.vault_dir(&id).join("vault")).unwrap();
    assert_eq!(
        Checked::read(std::io::Cursor::new(file))
            .unwrap()
            .header()
            .saved(),
        7
    );

    // Again, and then the file before it is back, as a power cut that undid
    // the rename would leave it: still this vault's own.
    let mut case = ready_from(&template);
    let plan = Plan {
        fail: Some((last, Fault::Broken)),
        ..Plan::default()
    };
    let (answer, _) = layer::run(plan, || save(&mut case, 5));
    assert!(matches!(answer, Err(KeepError::NotConfirmed)));
    let dir = case.sandbox.vault_dir(&id);
    fs::copy(dir.join("previous-1"), dir.join("vault")).unwrap();
    save(&mut case, 6).unwrap();
    vault_is(&case, "the file before it back", &text_n(6));
}

/// What's on the disk isn't the file this process last opened or saved,
/// and isn't a newer save of the vault: an older one put back, one that
/// isn't whole, one changed by something else, or another vault. Nothing
/// is saved, and nothing changes.
#[test]
fn a_save_refuses_an_older_copy_a_damaged_one_or_another_vault_and_changes_nothing() {
    let template = template(4);
    let other_vault = another_vault();
    type Change = Box<dyn Fn(&Path)>;
    type Expected = fn(&KeepError) -> bool;
    let changes: Vec<(&str, Change, Expected)> = vec![
        (
            "an older save put back",
            Box::new(|dir: &Path| {
                fs::copy(dir.join("previous-2"), dir.join("vault")).unwrap();
            }),
            |error| matches!(error, KeepError::Older),
        ),
        (
            "cut short",
            Box::new(|dir: &Path| {
                let file = fs::read(dir.join("vault")).unwrap();
                fs::write(dir.join("vault"), &file[..file.len() - 10]).unwrap();
            }),
            |error| matches!(error, KeepError::OnDisk(FileError::NotWhole)),
        ),
        (
            "a byte changed",
            Box::new(|dir: &Path| {
                let mut file = fs::read(dir.join("vault")).unwrap();
                let last = file.len() - 1;
                file[last] ^= 1;
                fs::write(dir.join("vault"), file).unwrap();
            }),
            |error| matches!(error, KeepError::OnDisk(FileError::Damaged)),
        ),
        (
            "changed with its checksum put right",
            Box::new(|dir: &Path| {
                let file = fs::read(dir.join("vault")).unwrap();
                fs::write(dir.join("vault"), with_header_changed(&file)).unwrap();
            }),
            |error| matches!(error, KeepError::OnDisk(FileError::Changed)),
        ),
        (
            "another vault",
            Box::new(move |dir: &Path| fs::write(dir.join("vault"), &other_vault).unwrap()),
            |error| matches!(error, KeepError::NewPassword),
        ),
        (
            "not there",
            Box::new(|dir: &Path| fs::remove_file(dir.join("vault")).unwrap()),
            |error| matches!(error, KeepError::Missing),
        ),
        (
            "another vault under the same key, saved more times",
            Box::new(|dir: &Path| {
                let other = keys()
                    .with_vault_id("00000000-0000-4000-8000-000000000000")
                    .with_saved(20);
                let mut bytes = Vec::new();
                other
                    .save(&body_n(9))
                    .unwrap()
                    .file
                    .write_to(&mut bytes)
                    .unwrap();
                fs::write(dir.join("vault"), bytes).unwrap();
            }),
            |error| matches!(error, KeepError::OnDisk(FileError::Changed)),
        ),
    ];
    for (what, change, expected) in changes {
        let mut case = ready_from(&template);
        let dir = case.sandbox.vault_dir(case.id.as_ref().unwrap());
        change(&dir);
        let before = snapshot(&dir);
        let answer = save(&mut case, 5);
        assert!(answer.as_ref().is_err_and(expected), "{what}: {answer:?}");
        // The lock's file is the only thing a refused save may have made.
        assert_eq!(snapshot(&dir), before, "{what}");
    }
}

/// A vault's file with one letter of its `vaultId` changed and its
/// checksum put right, so only the header's MAC can tell.
fn with_header_changed(file: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    let length = u32::from_be_bytes(file[12..16].try_into().unwrap()) as usize;
    let signed = 16 + length;
    let mut changed = file.to_vec();
    let at = changed[16..signed]
        .windows(9)
        .position(|w| w == b"vaultId\":")
        .unwrap()
        + 16
        + 10;
    changed[at] = if changed[at] == b'a' { b'b' } else { b'a' };
    let checksum = Sha256::digest(&changed[..signed]);
    changed[signed..signed + 32].copy_from_slice(&checksum);
    changed
}

/// The brief's failures by name: a full disk, a read-only one, permission
/// refused, a flush that fails, and a lock that's held.
#[test]
fn a_full_disk_a_read_only_one_a_refusal_a_failed_flush_and_a_held_lock_each_save_nothing() {
    let template = template(4);
    let run = operations(
        Plan::default(),
        || ready_from(&template),
        |case| save(case, 5),
    );
    let first = |op: Op| run.seen.iter().position(|(seen, _)| *seen == op).unwrap();
    for (op, fault) in [
        (Op::Write, Fault::Full),
        (Op::Create, Fault::ReadOnly),
        (Op::Create, Fault::Denied),
        (Op::Rename, Fault::Denied),
        (Op::Flush, Fault::Broken),
        (Op::Flush, Fault::Full),
    ] {
        let mut case = ready_from(&template);
        let plan = Plan {
            fail: Some((first(op), fault)),
            ..Plan::default()
        };
        let (answer, _) = layer::run(plan, || save(&mut case, 5));
        assert!(matches!(answer, Err(KeepError::Io(_))), "{op:?} {fault:?}");
        vault_is(&case, &format!("{op:?} {fault:?}"), &text_n(4));
    }

    // Another handle in this process holds the lock: the save waits, then
    // says so, and the vault is as it was.
    let case = ready_from(&template);
    let id = case.id.clone().unwrap();
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(case.sandbox.vault_dir(&id).join("lock"))
        .unwrap();
    lock.try_lock().unwrap();
    let (mut waiting, _) = open_kept(
        &case.local.waiting(Duration::from_millis(200)),
        &id,
        keys().user_key(),
    );
    let start = Instant::now();
    assert!(matches!(waiting.save(&body_n(5)), Err(KeepError::Busy)));
    let waited = start.elapsed();
    assert!(waited >= Duration::from_millis(200) && waited < Duration::from_secs(2));
    drop(lock);
    waiting.save(&body_n(5)).unwrap();
}

/// Windows' sharing violation, given in place of a rename, that clears
/// after a second: the save waits it out. One that doesn't: after 2
/// seconds the save fails, and the vault is as it was.
#[test]
fn a_sharing_violation_is_waited_out_for_up_to_two_seconds() {
    let template = template(4);
    let mut case = ready_from(&template);
    let plan = Plan {
        fail_until: Some((
            Op::Rename,
            Fault::Sharing,
            Instant::now() + Duration::from_secs(1),
        )),
        ..Plan::default()
    };
    let start = Instant::now();
    let (answer, _) = layer::run(plan, || save(&mut case, 5));
    answer.unwrap();
    assert!(start.elapsed() >= Duration::from_secs(1));
    vault_is(&case, "cleared", &text_n(5));

    let mut case = ready_from(&template);
    let plan = Plan {
        fail_until: Some((Op::Rename, Fault::Sharing, far_off())),
        ..Plan::default()
    };
    let start = Instant::now();
    let (answer, _) = layer::run(plan, || save(&mut case, 5));
    let took = start.elapsed();
    assert!(matches!(answer, Err(KeepError::Io(_))));
    assert!(took >= Duration::from_secs(2) && took < Duration::from_secs(4));
    vault_is(&case, "held", &text_n(4));
}

/// The same, with a real file held open without sharing it, on Windows.
#[cfg(windows)]
#[test]
fn on_windows_a_file_held_open_by_another_program_is_waited_out() {
    use std::os::windows::fs::OpenOptionsExt;
    const FILE_SHARE_READ: u32 = 1;
    let template = template(4);
    let mut case = ready_from(&template);
    let dir = case.sandbox.vault_dir(case.id.as_ref().unwrap());
    let run = operations(
        Plan::default(),
        || ready_from(&template),
        |case| save(case, 5),
    );
    // Just before `vault.partial` is renamed into place, something opens
    // it without sharing it for a second.
    let at = run
        .seen
        .iter()
        .rposition(|(op, _)| *op == Op::Rename)
        .unwrap();
    let partial = dir.join("vault.partial");
    let plan = Plan {
        tamper: Some((
            at,
            Box::new(move |_: &Path| {
                let held = fs::OpenOptions::new()
                    .read(true)
                    .share_mode(FILE_SHARE_READ)
                    .open(&partial)
                    .unwrap();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_secs(1));
                    drop(held);
                });
            }),
        )),
        ..Plan::default()
    };
    let start = Instant::now();
    let (answer, _) = layer::run(plan, || save(&mut case, 5));
    answer.unwrap();
    assert!(start.elapsed() >= Duration::from_millis(900));
    vault_is(&case, "held for a second", &text_n(5));
}

/// What's read back isn't what was written: one byte changed, the file cut
/// short, and another whole file of the vault put in its place. Each fails
/// the save, and `vault` is as it was.
#[test]
fn a_read_back_that_isnt_what_was_written_fails_the_save_and_leaves_the_old_vault() {
    let template = template(4);
    let run = operations(
        Plan::default(),
        || ready_from(&template),
        |case| save(case, 5),
    );
    let at = run
        .seen
        .iter()
        .position(|(op, path)| *op == Op::Read && path.ends_with("vault.partial"))
        .unwrap();
    type Change = fn(&Path);
    let changes: [(&str, Change); 4] = [
        ("one byte changed", |path| {
            let mut file = fs::read(path).unwrap();
            let middle = file.len() / 2;
            file[middle] ^= 0x40;
            fs::write(path, file).unwrap();
        }),
        ("cut short", |path| {
            let file = fs::read(path).unwrap();
            fs::write(path, &file[..file.len() - 16]).unwrap();
        }),
        ("one byte more", |path| {
            fs::OpenOptions::new()
                .append(true)
                .open(path)
                .unwrap()
                .write_all(b"x")
                .unwrap();
        }),
        ("another save of this vault", |path| {
            let other = fs::read(path.with_file_name("previous-1")).unwrap();
            fs::write(path, other).unwrap();
        }),
    ];
    // The same save again, with other IVs: it opens to the same body, so
    // only comparing every byte tells.
    let again = {
        let case = ready_from(&template);
        let saved = case
            .kept
            .as_ref()
            .unwrap()
            .vault()
            .save(&body_n(5))
            .unwrap();
        let mut bytes = Vec::new();
        saved.file.write_to(&mut bytes).unwrap();
        bytes
    };
    let mut case = ready_from(&template);
    let plan = Plan {
        tamper: Some((
            at,
            Box::new(move |path: &Path| fs::write(path, &again).unwrap()),
        )),
        ..Plan::default()
    };
    let (answer, _) = layer::run(plan, || save(&mut case, 5));
    assert!(matches!(answer, Err(KeepError::ReadBack)), "{answer:?}");
    vault_is(&case, "the same save again", &text_n(4));
    for (what, change) in changes {
        let mut case = ready_from(&template);
        let plan = Plan {
            tamper: Some((at, Box::new(change))),
            ..Plan::default()
        };
        let (answer, _) = layer::run(plan, || save(&mut case, 5));
        assert!(
            matches!(answer, Err(KeepError::ReadBack)),
            "{what}: {answer:?}"
        );
        vault_is(&case, what, &text_n(4));
    }
    // Another vault altogether, whole and under other keys.
    let other_vault = another_vault();
    let mut case = ready_from(&template);
    let plan = Plan {
        tamper: Some((
            at,
            Box::new(move |path: &Path| fs::write(path, &other_vault).unwrap()),
        )),
        ..Plan::default()
    };
    let (answer, _) = layer::run(plan, || save(&mut case, 5));
    assert!(matches!(answer, Err(KeepError::ReadBack)));
    vault_is(&case, "another vault", &text_n(4));
}

/// The vault saved as many times as the count goes is refused before
/// anything is written, and its file is as it was.
#[test]
fn a_vault_at_the_largest_save_count_is_refused_before_anything_is_written() {
    let template = template(1);
    let mut case = ready_from(&template);
    let kept = case.kept.as_mut().unwrap();
    kept.vault = kept.vault.with_saved(MOST_NUMBER);
    let before = snapshot(&case.sandbox.app());
    // The file on the disk is this process's own, as far as the compare
    // goes, so only the count stops it.
    let (answer, run) = layer::run(Plan::default(), || save(&mut case, 2));
    assert!(matches!(
        answer,
        Err(KeepError::Refused(FileError::NoMoreSaves))
    ));
    assert!(run
        .seen
        .iter()
        .all(|(op, _)| matches!(op, Op::Lock | Op::Read)));
    assert_eq!(snapshot(&case.sandbox.app()), before);
}

#[cfg(unix)]
#[test]
fn folders_are_the_persons_alone_and_files_are_made_readable_only_by_them() {
    use std::os::unix::fs::PermissionsExt;
    let template = template(2);
    let mode = |path: PathBuf| fs::symlink_metadata(path).unwrap().permissions().mode() & 0o7777;
    let dir = template.sandbox.vault_dir(&template.id);
    assert_eq!(mode(template.sandbox.app().join("local")), 0o700);
    assert_eq!(mode(dir.clone()), 0o700);
    for name in ["vault", "previous-1", "previous-2", "lock"] {
        assert_eq!(mode(dir.join(name)), 0o600, "{name}");
    }
    // Folders of the person's that are open to others are closed by a save.
    fs::set_permissions(dir.clone(), fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(
        template.sandbox.app().join("local"),
        fs::Permissions::from_mode(0o777),
    )
    .unwrap();
    let local = Local::in_app_folder(&template.sandbox.app());
    // Listing and opening change nothing, even that.
    local.list().unwrap();
    let _ = local.open(&template.id).unwrap();
    assert_eq!(mode(dir.clone()), 0o755);
    let (mut kept, _) = open_kept(&local, &template.id, keys().user_key());
    kept.save(&body_n(3)).unwrap();
    assert_eq!(mode(template.sandbox.app().join("local")), 0o700);
    assert_eq!(mode(dir), 0o700);
}

/// Listing finds every folder, says what each is, and changes nothing.
#[test]
fn listing_finds_every_folder_and_changes_nothing() {
    let template = template(1);
    let local = Local::in_app_folder(&template.sandbox.app());
    let made = FolderId::parse("0123456789abcdef0123456789abcdef").unwrap();
    let dir = template.sandbox.app().join("local");
    fs::create_dir(dir.join(made.as_str())).unwrap();
    fs::write(dir.join(made.as_str()).join("vault.partial"), "part of one").unwrap();
    fs::create_dir(dir.join("not-an-id")).unwrap();
    fs::write(dir.join("a-file"), "x").unwrap();
    // A vault whose `vault` is gone but whose previous copy isn't.
    let copies = FolderId::parse("fedcba9876543210fedcba9876543210").unwrap();
    fs::create_dir(dir.join(copies.as_str())).unwrap();
    fs::write(dir.join(copies.as_str()).join("previous-1"), "x").unwrap();
    let before = snapshot(&template.sandbox.app());
    let found = local.list().unwrap();
    assert_eq!(snapshot(&template.sandbox.app()), before);
    assert!(found.contains(&Found::Vault(template.id.clone())));
    assert!(found.contains(&Found::BeingMade(made)));
    assert!(found.contains(&Found::Vault(copies)));
    assert!(found.contains(&Found::Other("not-an-id".into())));
    assert!(found.contains(&Found::Other("a-file".into())));
    assert_eq!(found.len(), 5);
    // No `local/` yet: no vaults.
    let empty = Sandbox::new();
    assert_eq!(Local::in_app_folder(&empty.app()).list().unwrap(), []);
}

/// A `local/` that can't be read is an error, never an empty list.
#[cfg(unix)]
#[test]
fn a_local_folder_that_cant_be_read_is_never_taken_for_an_empty_one() {
    use std::os::unix::fs::PermissionsExt;
    let template = template(0);
    let dir = template.sandbox.app().join("local");
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o000)).unwrap();
    let local = Local::in_app_folder(&template.sandbox.app());
    let listed = local.list();
    let opened = local.open(&template.id);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(matches!(listed, Err(KeepError::Io(_))), "{listed:?}");
    assert!(matches!(opened, Err(KeepError::Io(_))), "{opened:?}");
}

/// Deleting deletes the vault's folder and nothing else; canceling "Make a
/// vault" refuses a folder with a vault in it.
#[test]
fn deleting_a_vault_deletes_its_folder_and_nothing_beside_it() {
    let template = template(3);
    let local = Local::in_app_folder(&template.sandbox.app());
    let other = local.make(keys(), &body_n(0)).unwrap();
    let dir = template.sandbox.vault_dir(&template.id);
    fs::create_dir(dir.join("files")).unwrap();
    fs::write(dir.join("files").join("0123"), "an attachment").unwrap();
    fs::write(template.sandbox.outside().join("theirs"), "theirs").unwrap();
    assert!(matches!(
        local.cancel(&template.id),
        Err(KeepError::IsAVault)
    ));
    assert!(dir.join("vault").exists());
    local.delete(&template.id).unwrap();
    assert!(!dir.exists());
    assert_eq!(
        local.list().unwrap(),
        vec![Found::Vault(other.id().clone())]
    );
    assert_eq!(
        fs::read(template.sandbox.outside().join("theirs")).unwrap(),
        b"theirs"
    );
    assert!(matches!(
        local.delete(&template.id),
        Err(KeepError::Missing)
    ));
}

/// Another handle in this process saving between this one's open and its
/// save, in both orders, and both at once on two threads: nothing is lost
/// and nothing is saved twice.
#[test]
fn two_handles_in_one_process_never_lose_a_save_or_make_one_twice() {
    let template = template(1);
    let case = ready_from(&template);
    let id = case.id.clone().unwrap();
    let key = keys().user_key().clone();
    let (mut a, a_body) = open_kept(&case.local, &id, &key);
    let (mut b, _) = open_kept(&case.local, &id, &key);
    // b saves between a's open and a's save.
    b.save(&body_of(&with_item(&text_n(1), "b"))).unwrap();
    let Err(KeepError::Newer(newer)) = a.save(&body_of(&with_item(a_body.text(), "a"))) else {
        panic!("a saved over b's save");
    };
    assert_eq!(newer.saved(), 3);
    let merged = a.take(*newer);
    a.save(&body_of(&with_item(merged.text(), "a"))).unwrap();
    // Then b, whose last save isn't on the disk any more, the other way.
    let Err(KeepError::Newer(newer)) = b.save(&body_of(&with_item(&text_n(1), "b2"))) else {
        panic!("b saved over a's save");
    };
    let merged = b.take(*newer);
    b.save(&body_of(&with_item(merged.text(), "b2"))).unwrap();
    let (_, body) = open_kept(&case.local, &id, &key);
    for item in ["\"a\"", "\"b\"", "\"b2\""] {
        assert_eq!(body.text().matches(item).count(), 2, "{item} once");
    }

    // Eight threads at once, each with its own handle, each adding an item
    // and taking the others' saves until its own is saved.
    let threads: Vec<_> = (0..8)
        .map(|n| {
            let local = case.local.clone();
            let (id, key) = (id.clone(), key.clone());
            std::thread::spawn(move || {
                let (mut kept, mut body) = open_kept(&local, &id, &key);
                let item = format!("t{n}");
                loop {
                    match kept.save(&body_of(&with_item(body.text(), &item))) {
                        Ok(()) => return,
                        Err(KeepError::Newer(newer)) => body = kept.take(*newer),
                        Err(error) => panic!("{error:?}"),
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let (kept, body) = open_kept(&case.local, &id, &key);
    for n in 0..8 {
        assert_eq!(
            body.text().matches(&format!("\"t{n}\"")).count(),
            2,
            "t{n} once"
        );
    }
    // Each save counted once: 2 to start, 3 above, and 8.
    assert_eq!(kept.vault().saved(), 2 + 3 + 8);
}

/// A body's text with one more item.
pub(super) fn with_item(text: &str, item: &str) -> String {
    let at = text.find("],\"files\"").unwrap();
    let comma = if text[..at].ends_with('[') { "" } else { "," };
    format!(
        "{}{comma}{{\"id\":\"{item}\",\"name\":\"{item}\"}}{}",
        &text[..at],
        &text[at..]
    )
}

/// The layer isn't in a build that isn't a unit test's: its marker is in
/// this test binary, and local/tests/release-check.sh (run by hand, and in
/// the hand-back) looks for it in a release build.
#[test]
fn the_test_layer_is_in_this_build() {
    assert!(layer::MARKER.starts_with(b"passbundle local vault test layer"));
}

/// How long a save takes, by the vault's size: run in a release build with
/// `cargo test --release --lib -- --ignored --nocapture save_times`.
#[test]
#[ignore]
fn save_times() {
    for target in [0usize, 1 << 20, 8 << 20, 32 << 20, 63 << 20] {
        let template = template(1);
        let mut case = ready_from(&template);
        // Items of 400 KB of letters each, up to the size wanted.
        let mut items = Vec::new();
        let filler = "x".repeat(400_000);
        let mut size = 0;
        while size + 400_100 < target {
            items.push(format!(r#"{{"id":"{}","notes":"{filler}"}}"#, items.len()));
            size += 400_100;
        }
        let text = format!(
            r#"{{"name":"Test","folders":[],"ciphers":[{}],"files":[]}}"#,
            items.join(",")
        );
        let body = body_of(&text);
        case.kept.as_mut().unwrap().save(&body).unwrap();
        let start = Instant::now();
        let saved = case.kept.as_ref().unwrap().vault().save(&body).unwrap();
        let encrypting = start.elapsed();
        drop(saved);
        let start = Instant::now();
        let (answer, run) = layer::run(Plan::default(), || case.kept.as_mut().unwrap().save(&body));
        answer.unwrap();
        let took = start.elapsed();
        println!(
            "{:>9} bytes of body: save {:>7.1} ms (of which encrypting {:>6.1} ms)",
            text.len(),
            took.as_secs_f64() * 1000.0,
            encrypting.as_secs_f64() * 1000.0
        );
        // Each operation, and the work until the next one began.
        println!(
            "    {:>7.1} ms  opening the folders",
            (run.times[0] - start).as_secs_f64() * 1000.0
        );
        let mut times = run.times.clone();
        times.push(start + took);
        for (at, (op, path)) in run.seen.iter().enumerate() {
            println!(
                "    {:>7.1} ms  {op:?} {}",
                (times[at + 1] - times[at]).as_secs_f64() * 1000.0,
                path.file_name().unwrap().to_string_lossy()
            );
        }
    }
}
