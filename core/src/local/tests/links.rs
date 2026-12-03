//! Links, at every name: a symbolic link to a file and to a folder, a hard
//! link where a partial file would be, a folder where a file should be,
//! and on Windows a junction. Whatever is tried (saving, opening, listing,
//! choosing a previous copy, deleting, making, canceling), nothing outside
//! the vault's folder is read, changed, or deleted, and the link itself is
//! never followed, renamed over, or deleted. On Apple systems and Linux the
//! links' targets are made unreadable, so following one would be a
//! different error than the refusal the tests expect.

use std::fs;
use std::path::Path;

use super::super::{Found, KeepError, Local, Opening, PreviousCopy};
use super::saving::*;

/// The names in a vault's folder, each a plain file or not there.
const FILES: [&str; 7] = [
    "vault",
    "previous-1",
    "previous-2",
    "previous-3",
    "vault.partial",
    "previous.partial",
    "lock",
];

/// Everything that can be tried on a vault's folder, and what each gave.
fn try_everything(case: &mut Ready) -> Vec<(&'static str, Result<(), KeepError>)> {
    let id = case.id.clone().unwrap();
    let mut answers = Vec::new();
    let saved = case
        .kept
        .as_mut()
        .map(|kept| kept.save(&body_n(9)))
        .unwrap_or(Ok(()));
    answers.push(("save", saved));
    answers.push((
        "open",
        case.local.open(&id).map(|opening| match opening {
            Opening::Whole(_) => (),
            Opening::NotWhole { .. } => (),
        }),
    ));
    answers.push(("list", case.local.list().map(|_| ())));
    answers.push((
        "use a previous copy",
        case.local.use_previous(&id, PreviousCopy::One).map(|_| ()),
    ));
    answers.push(("cancel", case.local.cancel(&id)));
    answers.push(("delete", case.local.delete(&id)));
    answers
}

/// Whether `path` is still the link it was made as.
fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
}

#[cfg(unix)]
pub(super) mod unix {
    use std::os::unix::fs::{symlink, PermissionsExt};
    use std::path::PathBuf;

    use super::super::super::disk::layer::{self, Op, Plan};
    use super::*;

    /// Makes a pipe (a FIFO) at `path`, as another program could, or gives
    /// false where the system refuses to. Android refuses the shell user
    /// the phone tests run as a pipe in /data/local/tmp, so there's none
    /// there for a save to meet; anywhere else it has to work.
    pub(in super::super) fn make_pipe(path: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
        // SAFETY: `name` is NUL-terminated and outlives the call, which
        // only reads it.
        if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } == 0 {
            return true;
        }
        let error = std::io::Error::last_os_error();
        assert!(
            cfg!(target_os = "android") && error.kind() == std::io::ErrorKind::PermissionDenied,
            "mkfifo {}: {error}",
            path.display()
        );
        false
    }

    /// Whether this system lets the tests make a pipe in their folders.
    fn pipes_can_be_made() -> bool {
        let sandbox = Sandbox::new();
        let can = make_pipe(&sandbox.outside().join("pipe"));
        if !can {
            println!("this system refuses to make a pipe here, so none can be met");
        }
        can
    }

    /// A file and a folder outside the app's, unreadable, with what's in
    /// them as it was made.
    fn targets(sandbox: &Sandbox) -> (PathBuf, PathBuf, Snapshot) {
        let file = sandbox.outside().join("theirs");
        fs::write(&file, "theirs").unwrap();
        let folder = sandbox.outside().join("their-folder");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("vault"), "not a vault").unwrap();
        let before = snapshot(&sandbox.outside());
        fs::set_permissions(&file, fs::Permissions::from_mode(0o000)).unwrap();
        fs::set_permissions(&folder, fs::Permissions::from_mode(0o000)).unwrap();
        (file, folder, before)
    }

    /// The targets readable again, and as they were.
    fn untouched(
        sandbox: &Sandbox,
        file: &Path,
        folder: &Path,
        before: &[(PathBuf, Option<Vec<u8>>)],
        what: &str,
    ) {
        fs::set_permissions(file, fs::Permissions::from_mode(0o600)).unwrap();
        fs::set_permissions(folder, fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(snapshot(&sandbox.outside()), before, "{what}");
    }

    #[test]
    fn a_symbolic_link_at_any_of_a_vaults_names_stops_everything_and_is_never_followed() {
        let template = template(4);
        let mut tried = 0;
        for name in FILES {
            for to_folder in [false, true] {
                let mut case = ready_from(&template);
                let id = case.id.clone().unwrap();
                let dir = case.sandbox.vault_dir(&id);
                let (file, folder, before) = targets(&case.sandbox);
                let _ = fs::remove_file(dir.join(name));
                let target = if to_folder { &folder } else { &file };
                symlink(target, dir.join(name)).unwrap();
                let inside = snapshot(&dir);
                let what = format!("a link at {name} to {}", target.display());
                for (act, answer) in try_everything(&mut case) {
                    let what = format!("{what}: {act}");
                    match (act, name) {
                        // Opening and listing don't look at anything but
                        // `vault` (and only when it isn't whole) or the
                        // folders, and change nothing.
                        ("open", _) if name != "vault" => assert!(answer.is_ok(), "{what}"),
                        ("list", _) => assert!(answer.is_ok(), "{what}"),
                        // Canceling refuses a vault before it looks further.
                        ("cancel", _) => assert!(
                            matches!(answer, Err(KeepError::IsAVault | KeepError::NotOurs)),
                            "{what}: {answer:?}"
                        ),
                        _ => assert!(
                            matches!(answer, Err(KeepError::NotOurs)),
                            "{what}: {answer:?}"
                        ),
                    }
                    assert_eq!(snapshot(&dir), inside, "{what}");
                    tried += 1;
                }
                assert!(is_link(&dir.join(name)), "{what}");
                untouched(&case.sandbox, &file, &folder, &before, &what);
            }
        }
        println!("symbolic links at a vault's names: {tried} tries");
    }

    #[test]
    fn a_link_in_place_of_local_or_a_vaults_folder_stops_everything() {
        let template = template(2);
        for local_too in [false, true] {
            let mut case = ready_from(&template);
            let id = case.id.clone().unwrap();
            let (file, folder, before) = targets(&case.sandbox);
            // The real folder moves aside; a link to the outside takes its
            // place.
            let place = if local_too {
                case.sandbox.app().join("local")
            } else {
                case.sandbox.vault_dir(&id)
            };
            let aside = case.sandbox.outside().join("moved-aside");
            fs::rename(&place, &aside).unwrap();
            symlink(&folder, &place).unwrap();
            let moved = snapshot(&aside);
            for (act, answer) in try_everything(&mut case) {
                let what = format!("a link at {}: {act}", place.display());
                match act {
                    // `local/<id>` a link: listed as something else.
                    "list" if !local_too => {
                        assert_eq!(
                            case.local.list().unwrap(),
                            vec![Found::Other(id.as_str().into())],
                            "{what}"
                        );
                    }
                    _ => assert!(
                        matches!(answer, Err(KeepError::NotOurs)),
                        "{what}: {answer:?}"
                    ),
                }
            }
            // Making a vault where `local/` is a link.
            if local_too {
                assert!(matches!(
                    case.local.make(keys(), &body_n(0)),
                    Err(KeepError::NotOurs)
                ));
            }
            assert!(is_link(&place));
            assert_eq!(snapshot(&aside), moved);
            fs::remove_dir_all(&aside).unwrap();
            untouched(
                &case.sandbox,
                &file,
                &folder,
                &before,
                "a link for a folder",
            );
        }
    }

    #[test]
    fn a_pipe_at_any_of_a_vaults_names_is_refused_without_waiting_for_it() {
        if !pipes_can_be_made() {
            return;
        }
        let template = template(4);
        for name in FILES {
            let mut case = ready_from(&template);
            let id = case.id.clone().unwrap();
            let dir = case.sandbox.vault_dir(&id);
            let _ = fs::remove_file(dir.join(name));
            assert!(make_pipe(&dir.join(name)));
            let saved = case.kept.as_mut().unwrap().save(&body_n(5));
            assert!(
                matches!(saved, Err(KeepError::NotOurs)),
                "{name}: {saved:?}"
            );
            if name == "vault" {
                assert!(matches!(case.local.open(&id), Err(KeepError::NotOurs)));
            }
            assert!(
                matches!(case.local.delete(&id), Err(KeepError::NotOurs)),
                "{name}"
            );
        }
    }

    /// A link made at `vault.partial` just after a save deleted what was
    /// left there and just before it makes the file new, as another process
    /// could: the save is refused (`O_EXCL`), and the file outside isn't
    /// written through it. A link put in place of `vault.partial` just
    /// before it's read back isn't followed (`O_NOFOLLOW`).
    #[test]
    fn links_put_in_place_during_a_save_are_never_written_or_read_through() {
        let template = template(4);
        let run = {
            let mut case = ready_from(&template);
            let (answer, run) = layer::run(Plan::default(), || {
                case.kept.as_mut().unwrap().save(&body_n(5))
            });
            answer.unwrap();
            run
        };
        let create = run
            .seen
            .iter()
            .position(|(op, path)| *op == Op::Create && path.ends_with("vault.partial"))
            .unwrap();
        let read_back = run
            .seen
            .iter()
            .position(|(op, path)| *op == Op::Read && path.ends_with("vault.partial"))
            .unwrap();
        for (at, hard, what) in [
            (create, true, "a hard link before the new file is made"),
            (create, false, "a symbolic link before the new file is made"),
            (read_back, false, "a symbolic link before it's read back"),
        ] {
            // Where the system refuses hard links, no one can put one there.
            if hard && !hard_links_work() {
                println!("{what}: this system refuses hard links");
                continue;
            }
            let mut case = ready_from(&template);
            let theirs = case.sandbox.outside().join("theirs");
            fs::write(&theirs, "theirs").unwrap();
            let before = snapshot(&case.sandbox.outside());
            let target = theirs.clone();
            let plan = Plan {
                tamper: Some((
                    at,
                    Box::new(move |path: &Path| {
                        let _ = fs::remove_file(path);
                        if hard {
                            fs::hard_link(&target, path).unwrap();
                        } else {
                            symlink(&target, path).unwrap();
                        }
                    }),
                )),
                ..Plan::default()
            };
            let (answer, _) = layer::run(plan, || case.kept.as_mut().unwrap().save(&body_n(5)));
            assert!(answer.is_err(), "{what}: {answer:?}");
            assert_eq!(snapshot(&case.sandbox.outside()), before, "{what}");
            let partial = case
                .sandbox
                .vault_dir(case.id.as_ref().unwrap())
                .join("vault.partial");
            if !hard {
                // Left where it is: a link is never deleted.
                assert!(is_link(&partial), "{what}");
                fs::remove_file(&partial).unwrap();
            }
            vault_is(&case, what, &text_n(4));
        }
    }

    /// A pipe put in place of `vault` just before a save opens it, after
    /// the save looked at the name: the open doesn't wait for it
    /// (`O_NONBLOCK`), and it's refused as not a plain file.
    #[test]
    fn a_pipe_put_in_place_during_a_save_is_refused_without_waiting() {
        if !pipes_can_be_made() {
            return;
        }
        let template = template(4);
        let run = {
            let mut case = ready_from(&template);
            let (answer, run) = layer::run(Plan::default(), || {
                case.kept.as_mut().unwrap().save(&body_n(5))
            });
            answer.unwrap();
            run
        };
        let read = run
            .seen
            .iter()
            .position(|(op, path)| *op == Op::Read && path.ends_with("vault"))
            .unwrap();
        let mut case = ready_from(&template);
        let plan = Plan {
            tamper: Some((
                read,
                Box::new(|path: &Path| {
                    fs::rename(path, path.with_file_name("vault-aside")).unwrap();
                    assert!(make_pipe(path));
                }),
            )),
            ..Plan::default()
        };
        let (answer, _) = layer::run(plan, || case.kept.as_mut().unwrap().save(&body_n(5)));
        assert!(matches!(answer, Err(KeepError::NotOurs)), "{answer:?}");
    }

    /// A partial file that's a second name for a file outside: a save
    /// deletes the name, which is the vault's folder's, and the file
    /// outside is as it was.
    #[test]
    fn a_hard_link_where_a_partial_file_would_be_is_deleted_as_a_name_and_its_file_is_left() {
        // Where the system refuses hard links, no one can put one there.
        if !hard_links_work() {
            println!("this system refuses hard links");
            return;
        }
        let template = template(4);
        for name in ["vault.partial", "previous.partial"] {
            let mut case = ready_from(&template);
            let id = case.id.clone().unwrap();
            let theirs = case.sandbox.outside().join("theirs");
            fs::write(&theirs, "theirs").unwrap();
            fs::hard_link(&theirs, case.sandbox.vault_dir(&id).join(name)).unwrap();
            let before = snapshot(&case.sandbox.outside());
            case.kept.as_mut().unwrap().save(&body_n(5)).unwrap();
            assert_eq!(snapshot(&case.sandbox.outside()), before, "{name}");
            after_a_save(&case, name, &text_n(5), &text_n(5));
        }
    }
}

/// A folder where one of a vault's files should be: a save is refused,
/// with nothing changed.
#[test]
fn a_folder_where_a_file_should_be_stops_a_save() {
    let template = template(4);
    for name in FILES {
        let mut case = ready_from(&template);
        let id = case.id.clone().unwrap();
        let dir = case.sandbox.vault_dir(&id);
        let _ = fs::remove_file(dir.join(name));
        fs::create_dir(dir.join(name)).unwrap();
        fs::write(dir.join(name).join("inside"), "x").unwrap();
        let inside = snapshot(&dir);
        let saved = case.kept.as_mut().unwrap().save(&body_n(5));
        assert!(
            matches!(saved, Err(KeepError::NotOurs)),
            "{name}: {saved:?}"
        );
        assert_eq!(snapshot(&dir), inside, "{name}");
        let chosen = case.local.use_previous(&id, PreviousCopy::One);
        assert!(
            matches!(chosen, Err(KeepError::NotOurs)),
            "{name}: {chosen:?}"
        );
        assert_eq!(snapshot(&dir), inside, "{name}");
    }
}

/// A file where `local/` or a vault's folder should be.
#[test]
fn a_file_where_a_folder_should_be_stops_everything() {
    let template = template(1);
    let local = Local::in_app_folder(&template.sandbox.app());
    let dir = template.sandbox.vault_dir(&template.id);
    fs::remove_dir_all(&dir).unwrap();
    fs::write(&dir, "not a folder").unwrap();
    assert!(matches!(local.open(&template.id), Err(KeepError::NotOurs)));
    assert!(matches!(
        local.delete(&template.id),
        Err(KeepError::NotOurs)
    ));
    assert_eq!(
        local.list().unwrap(),
        vec![Found::Other(template.id.as_str().into())]
    );
    assert_eq!(fs::read(&dir).unwrap(), b"not a folder");
    let other = Sandbox::new();
    fs::write(other.app().join("local"), "not a folder").unwrap();
    let local = Local::in_app_folder(&other.app());
    assert!(matches!(local.list(), Err(KeepError::NotOurs)));
    assert!(matches!(
        local.make(keys(), &body_n(0)),
        Err(KeepError::NotOurs)
    ));
    assert_eq!(
        fs::read(other.app().join("local")).unwrap(),
        b"not a folder"
    );
}

#[cfg(windows)]
mod windows {
    use std::process::Command;

    use super::*;

    /// A junction (which needs no administrator) at `link`, to `target`.
    fn junction(link: &Path, target: &Path) {
        let made = Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
    }

    #[test]
    fn a_junction_in_place_of_local_or_a_vaults_folder_stops_everything() {
        let template = template(2);
        for local_too in [false, true] {
            let mut case = ready_from(&template);
            let id = case.id.clone().unwrap();
            let theirs = case.sandbox.outside().join("their-folder");
            fs::create_dir(&theirs).unwrap();
            fs::write(theirs.join("vault"), "not a vault").unwrap();
            let before = snapshot(&case.sandbox.outside());
            let place = if local_too {
                case.sandbox.app().join("local")
            } else {
                case.sandbox.vault_dir(&id)
            };
            let aside = case.sandbox.root().join("moved-aside");
            fs::rename(&place, &aside).unwrap();
            junction(&place, &theirs);
            for (act, answer) in try_everything(&mut case) {
                let what = format!("a junction at {}: {act}", place.display());
                match act {
                    "list" if !local_too => assert!(answer.is_ok(), "{what}"),
                    _ => assert!(
                        matches!(answer, Err(KeepError::NotOurs)),
                        "{what}: {answer:?}"
                    ),
                }
            }
            assert_eq!(snapshot(&case.sandbox.outside()), before);
            assert!(place.exists());
            fs::remove_dir(&place).unwrap();
            fs::remove_dir_all(&aside).unwrap();
        }
    }

    /// A symbolic link at a vault's names, where Windows lets this account
    /// make one (it needs Developer Mode or an administrator).
    #[test]
    fn a_symbolic_link_at_any_of_a_vaults_names_stops_a_save() {
        use std::os::windows::fs::symlink_file;
        let template = template(4);
        for name in FILES {
            let mut case = ready_from(&template);
            let id = case.id.clone().unwrap();
            let dir = case.sandbox.vault_dir(&id);
            let theirs = case.sandbox.outside().join("theirs");
            fs::write(&theirs, "theirs").unwrap();
            let _ = fs::remove_file(dir.join(name));
            if symlink_file(&theirs, dir.join(name)).is_err() {
                println!("no symbolic links here: skipped");
                return;
            }
            let saved = case.kept.as_mut().unwrap().save(&body_n(5));
            assert!(
                matches!(saved, Err(KeepError::NotOurs)),
                "{name}: {saved:?}"
            );
            assert!(is_link(&dir.join(name)), "{name}");
            assert_eq!(fs::read(&theirs).unwrap(), b"theirs", "{name}");
        }
    }
}
