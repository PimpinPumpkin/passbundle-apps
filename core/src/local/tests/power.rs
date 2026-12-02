//! A power cut isn't a crash. After a crash, everything each operation did
//! is on the disk; after a power cut, what wasn't flushed may not be. This
//! is a model of what a disk may lose, run over what each scenario in
//! saving.rs did (the layer writes it down), cut off after each of its
//! operations:
//!
//! - **A file's bytes** written since its last flush may be all there,
//!   missing, cut short to half, or zeros.
//! - **A name** made, linked, renamed, or deleted since its folder's last
//!   flush may or may not have happened, each on its own, in any
//!   combination: undone, or done out of order. What was flushed stays.
//! - **A folder** that isn't there takes what's in it with it.
//!
//! Each distinct disk that can leave is made in a folder of its own and
//! started again from, as after a stop. What it doesn't model: a drive that
//! says it flushed and didn't; a rename that's half done (two names, or
//! none: journaled file systems don't, FAT32 and exFAT might); damage to
//! bytes that were flushed; one folder's flush keeping changes in another;
//! and file systems that keep more than this says (most keep more, in
//! order, which is a case of this).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use super::super::disk::layer::{self, Done, Fault, Op, Plan};
use super::super::{KeepError, Local, PreviousCopy};
use super::saving::*;

/// A disk: each path, and a file's bytes or None for a folder.
type Disk = BTreeMap<PathBuf, Option<Vec<u8>>>;

/// What's at a path: a folder, or a file, by its bytes' number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Node {
    Folder,
    File(usize),
}

#[derive(Clone, Debug)]
enum Change {
    Add(PathBuf, Node),
    Remove(PathBuf),
    Move(PathBuf, PathBuf),
}

struct Model {
    /// What the running system sees.
    live: BTreeMap<PathBuf, Node>,
    /// What's sure to be there after a power cut.
    kept: BTreeMap<PathBuf, Node>,
    /// Each file's bytes as written, and as last flushed.
    bytes: Vec<(Vec<u8>, Vec<u8>)>,
    /// The layer's numbers for new files, to their bytes.
    files: HashMap<usize, usize>,
    /// Changes to names since their folder's last flush, with the folder.
    pending: Vec<(PathBuf, Change)>,
}

fn parent(path: &Path) -> PathBuf {
    path.parent().unwrap().to_owned()
}

impl Model {
    fn new(disk: &Disk) -> Model {
        let mut bytes = Vec::new();
        let live: BTreeMap<PathBuf, Node> = disk
            .iter()
            .map(|(path, file)| {
                let node = match file {
                    None => Node::Folder,
                    Some(file) => {
                        bytes.push((file.clone(), file.clone()));
                        Node::File(bytes.len() - 1)
                    }
                };
                (path.clone(), node)
            })
            .collect();
        Model {
            kept: live.clone(),
            live,
            bytes,
            files: HashMap::new(),
            pending: Vec::new(),
        }
    }

    fn change(&mut self, path: &Path, change: Change) {
        self.pending.push((parent(path), change));
    }

    fn apply(&mut self, done: &Done) {
        match done {
            Done::Lock(path) => {
                if !self.live.contains_key(path) {
                    self.bytes.push((Vec::new(), Vec::new()));
                    let node = Node::File(self.bytes.len() - 1);
                    self.live.insert(path.clone(), node);
                    self.change(path, Change::Add(path.clone(), node));
                }
            }
            Done::MakeFolder(path) => {
                self.live.insert(path.clone(), Node::Folder);
                self.change(path, Change::Add(path.clone(), Node::Folder));
            }
            Done::Create(path, number) => {
                self.bytes.push((Vec::new(), Vec::new()));
                let node = Node::File(self.bytes.len() - 1);
                self.files.insert(*number, self.bytes.len() - 1);
                self.live.insert(path.clone(), node);
                self.change(path, Change::Add(path.clone(), node));
            }
            Done::Write(number, written) => {
                self.bytes[self.files[number]].0.extend_from_slice(written);
            }
            Done::Flush(number) => {
                let file = &mut self.bytes[self.files[number]];
                file.1 = file.0.clone();
            }
            Done::Read(_) => {}
            Done::Link(from, to) => {
                let node = self.live[from];
                self.live.insert(to.clone(), node);
                self.change(to, Change::Add(to.clone(), node));
            }
            Done::Rename(from, to) => {
                let node = self.live.remove(from).unwrap();
                assert!(matches!(node, Node::File(_)), "only files are renamed");
                self.live.insert(to.clone(), node);
                self.change(to, Change::Move(from.clone(), to.clone()));
            }
            Done::Delete(path) | Done::RemoveFolder(path) => {
                self.live.remove(path);
                self.change(path, Change::Remove(path.clone()));
            }
            Done::FlushFolder(folder) => {
                let (now, later): (Vec<_>, Vec<_>) =
                    self.pending.drain(..).partition(|(at, _)| at == folder);
                self.pending = later;
                for (_, change) in now {
                    change_names(&mut self.kept, &change);
                }
            }
        }
    }

    /// Every disk a power cut now can leave.
    fn after_a_power_cut(&self) -> Vec<Disk> {
        assert!(self.pending.len() <= 12, "{} changes", self.pending.len());
        let mut disks = Vec::new();
        for some in 0u32..(1 << self.pending.len()) {
            let mut names = self.kept.clone();
            for (at, (_, change)) in self.pending.iter().enumerate() {
                if some & (1 << at) != 0 {
                    change_names(&mut names, change);
                }
            }
            // Only what's in folders that are there.
            let folders: Vec<PathBuf> = names
                .iter()
                .filter(|(_, node)| **node == Node::Folder)
                .map(|(path, _)| path.clone())
                .collect();
            names.retain(|path, _| {
                path.ancestors()
                    .skip(1)
                    .take_while(|up| up.components().count() > 1)
                    .all(|up| folders.iter().any(|folder| folder == up))
            });
            // Each file not flushed since it was written: as written, as
            // flushed, cut to half of what's since, or zeros.
            let mut choices: Vec<Disk> = vec![Disk::new()];
            for (path, node) in &names {
                let ways: Vec<Option<Vec<u8>>> = match node {
                    Node::Folder => vec![None],
                    Node::File(number) => {
                        let (written, flushed) = &self.bytes[*number];
                        if written == flushed {
                            vec![Some(written.clone())]
                        } else {
                            let since = written.len().saturating_sub(flushed.len());
                            let mut half = flushed.clone();
                            half.extend_from_slice(&written[flushed.len()..][..since / 2]);
                            let mut zeros = flushed.clone();
                            zeros.resize(written.len(), 0);
                            vec![
                                Some(written.clone()),
                                Some(flushed.clone()),
                                Some(half),
                                Some(zeros),
                            ]
                        }
                    }
                };
                choices = choices
                    .into_iter()
                    .flat_map(|disk| {
                        ways.iter().map(move |way| {
                            let mut disk = disk.clone();
                            disk.insert(path.clone(), way.clone());
                            disk
                        })
                    })
                    .collect();
            }
            disks.extend(choices);
        }
        disks
    }
}

fn change_names(names: &mut BTreeMap<PathBuf, Node>, change: &Change) {
    match change {
        Change::Add(path, node) => {
            names.insert(path.clone(), *node);
        }
        Change::Remove(path) => {
            names.remove(path);
        }
        Change::Move(from, to) => {
            if let Some(node) = names.remove(from) {
                names.insert(to.clone(), node);
            }
        }
    }
}

/// What's in `app/` under `root`, by its path from `root`.
fn disk_of(root: &Path) -> Disk {
    let mut disk = Disk::new();
    fn walk(root: &Path, dir: &Path, disk: &mut Disk) {
        disk.insert(dir.strip_prefix(root).unwrap().to_owned(), None);
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                walk(root, &path, disk);
            } else {
                disk.insert(
                    path.strip_prefix(root).unwrap().to_owned(),
                    Some(fs::read(&path).unwrap()),
                );
            }
        }
    }
    walk(root, &root.join("app"), &mut disk);
    disk
}

/// What a run did, by paths from `root`.
fn from_root(done: Vec<Done>, root: &Path) -> Vec<Done> {
    let at = |path: PathBuf| path.strip_prefix(root).unwrap().to_owned();
    done.into_iter()
        .map(|done| match done {
            Done::Lock(path) => Done::Lock(at(path)),
            Done::MakeFolder(path) => Done::MakeFolder(at(path)),
            Done::Create(path, number) => Done::Create(at(path), number),
            Done::Read(path) => Done::Read(at(path)),
            Done::Link(from, to) => Done::Link(at(from), at(to)),
            Done::Rename(from, to) => Done::Rename(at(from), at(to)),
            Done::FlushFolder(path) => Done::FlushFolder(at(path)),
            Done::Delete(path) => Done::Delete(at(path)),
            Done::RemoveFolder(path) => Done::RemoveFolder(at(path)),
            other => other,
        })
        .collect()
}

/// Runs `act` once, writing down what it does, then for each point it can
/// be cut off at, makes every disk a power cut there can leave, and has
/// `restart` start again from each. Gives how many disks.
fn every_power_cut(
    plan: impl Fn() -> Plan,
    ready: impl Fn() -> Ready,
    act: impl Fn(&mut Ready) -> std::result::Result<(), KeepError>,
    restart: impl Fn(&Ready, &str),
    finished: impl Fn(&Ready, &str),
) -> usize {
    let mut case = ready();
    let root = case.sandbox.root().to_owned();
    let before = disk_of(&root);
    let mut recording = plan();
    recording.record = true;
    let (answer, run) = layer::run(recording, || act(&mut case));
    answer.unwrap();
    let done = from_root(run.done, &root);
    let mut tried = HashSet::new();
    for cut in 0..=done.len() {
        let mut model = Model::new(&before);
        for done in &done[..cut] {
            model.apply(done);
        }
        let last = cut == done.len();
        for disk in model.after_a_power_cut() {
            let new = tried.insert(disk.clone());
            if !new && !last {
                continue;
            }
            let sandbox = Sandbox::new();
            let made = sandbox.root().to_owned();
            fs::remove_dir_all(made.join("app")).unwrap();
            for (path, file) in &disk {
                match file {
                    None => fs::create_dir_all(made.join(path)).unwrap(),
                    Some(bytes) => fs::write(made.join(path), bytes).unwrap(),
                }
            }
            private(&made.join("app"));
            let start = Ready {
                local: Local::in_app_folder(&sandbox.app()),
                sandbox,
                id: case.id.clone(),
                kept: None,
            };
            let what = format!("a power cut after {cut} of {} operations", done.len());
            // Once the run has said it's done, a power cut can't undo it.
            if last {
                finished(&start, &what);
            }
            if new {
                restart(&start, &what);
            }
        }
    }
    tried.len()
}

/// Folders 0700 and files 0600, as the app makes them.
fn private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700)).unwrap();
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                private(&path);
            } else {
                fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
            }
        }
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn links_refused() -> Plan {
    Plan {
        fail_until: Some((
            Op::Link,
            Fault::Unsupported,
            std::time::Instant::now() + std::time::Duration::from_secs(3600),
        )),
        ..Plan::default()
    }
}

#[test]
fn a_later_save_cut_off_by_a_power_cut_anywhere_leaves_one_whole_vault() {
    let template = template(4);
    let (old, new) = (text_n(4), text_n(5));
    for plan in [Plan::default as fn() -> Plan, links_refused] {
        let disks = every_power_cut(
            plan,
            || ready_from(&template),
            |case| case.kept.as_mut().unwrap().save(&body_n(5)),
            |case, what| after_a_save(case, what, &old, &new),
            |case, what| after_a_save(case, what, &new, &new),
        );
        println!("a later save, a power cut: {disks} disks");
    }
}

#[test]
fn making_a_vault_cut_off_by_a_power_cut_anywhere_never_leaves_something_that_looks_like_one() {
    let made = text_n(0);
    let disks = every_power_cut(
        Plan::default,
        ready_empty,
        |case| {
            let kept = case.local.make(keys(), &body_n(0))?;
            case.id = Some(kept.id().clone());
            Ok(())
        },
        |case, what| after_making(case, what, &made),
        |case, what| {
            let found = case.local.list().unwrap();
            assert!(
                matches!(found.as_slice(), [super::super::Found::Vault(_)]),
                "{what}"
            );
        },
    );
    println!("making a vault, a power cut: {disks} disks");
}

#[test]
fn a_new_master_password_cut_off_by_a_power_cut_anywhere_leaves_the_old_or_the_new_whole() {
    let template = template(4);
    let (new, new_text) = new_keys(&template);
    let disks = every_power_cut(
        Plan::default,
        || ready_from(&template),
        |case| {
            case.kept
                .as_mut()
                .unwrap()
                .change_to(&new, &body_of(&new_text))
                .map(|_| ())
        },
        |case, what| after_a_new_password(case, what, &new, &new_text),
        |case, what| {
            let id = case.id.as_ref().unwrap();
            let (_, body) = open_kept(&case.local, id, new.user_key());
            assert_eq!(body.text(), new_text, "{what}");
        },
    );
    println!("a new master password, a power cut: {disks} disks");
}

#[test]
fn choosing_a_previous_copy_cut_off_by_a_power_cut_anywhere_keeps_the_damaged_file() {
    let template = template(4);
    let path = template.sandbox.vault_dir(&template.id).join("vault");
    let mut damaged = fs::read(&path).unwrap();
    let last = damaged.len() - 1;
    damaged[last] ^= 1;
    fs::write(&path, &damaged).unwrap();
    for plan in [Plan::default as fn() -> Plan, links_refused] {
        let disks = every_power_cut(
            plan,
            || {
                let sandbox = Sandbox::new();
                copy_tree(&template.sandbox.app(), &sandbox.app());
                Ready {
                    local: Local::in_app_folder(&sandbox.app()),
                    sandbox,
                    id: Some(template.id.clone()),
                    kept: None,
                }
            },
            |case| {
                case.local
                    .use_previous(case.id.as_ref().unwrap(), PreviousCopy::One)
                    .map(|_| ())
            },
            |case, what| after_choosing(case, what, &damaged),
            |case, what| {
                let dir = case.sandbox.vault_dir(case.id.as_ref().unwrap());
                assert_eq!(
                    fs::read(dir.join("vault")).unwrap(),
                    fs::read(dir.join("previous-1")).unwrap(),
                    "{what}"
                );
            },
        );
        println!("choosing a previous copy, a power cut: {disks} disks");
    }
}

/// The model itself: a file written and not flushed can come back in each
/// of its four ways, and a rename that wasn't flushed can be undone.
#[test]
fn the_model_loses_what_wasnt_flushed_and_nothing_that_was() {
    let mut disk = Disk::new();
    disk.insert("app".into(), None);
    disk.insert("app/old".into(), Some(b"old".to_vec()));
    let mut model = Model::new(&disk);
    model.apply(&Done::Create("app/new".into(), 1));
    model.apply(&Done::Write(1, b"0123".to_vec()));
    let ways: HashSet<Option<Vec<u8>>> = model
        .after_a_power_cut()
        .into_iter()
        .map(|disk| disk.get(Path::new("app/new")).cloned().flatten())
        .collect();
    let expected: HashSet<Option<Vec<u8>>> = [
        None,
        Some(b"0123".to_vec()),
        Some(Vec::new()),
        Some(b"01".to_vec()),
        Some(vec![0; 4]),
    ]
    .into_iter()
    .collect();
    assert_eq!(ways, expected);
    model.apply(&Done::Flush(1));
    model.apply(&Done::FlushFolder("app".into()));
    model.apply(&Done::Rename("app/new".into(), "app/old".into()));
    let olds: HashSet<Vec<u8>> = model
        .after_a_power_cut()
        .into_iter()
        .map(|disk| disk[Path::new("app/old")].clone().unwrap())
        .collect();
    assert_eq!(
        olds,
        [b"old".to_vec(), b"0123".to_vec()].into_iter().collect()
    );
    model.apply(&Done::FlushFolder("app".into()));
    assert_eq!(model.after_a_power_cut().len(), 1);
}
