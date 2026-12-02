//! Two processes, real ones: the test program runs itself again as the
//! other (`child_process`, which does nothing in an ordinary run), told
//! what to do one line at a time on its standard input, and answering on
//! its standard output. One saves between the other's opening and its save,
//! in both orders; several save at once; one holds the lock while another
//! waits; and one sets a new master password while the other saves. Nothing
//! is lost, and nothing is saved twice.

use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::time::Duration;

use base64::{engine::general_purpose::STANDARD, Engine};

use super::super::{FolderId, KeepError, Local, NewMasterPassword};
use super::saving::*;
use crate::crypto::SymmetricKey;

const NEW_PASSWORD: &[u8] = b"Zr4#pLq8-vWm2!xKt9sb";

/// The other process, and its two ends.
struct Other {
    child: Child,
    /// Closed when it's dropped, so it ends whatever it's waiting for.
    to: Option<ChildStdin>,
    from: BufReader<ChildStdout>,
}

impl Other {
    fn start(app: &Path, id: &FolderId, key: &SymmetricKey) -> Other {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "local::tests::processes::child_process",
                "--exact",
                "--nocapture",
                "--test-threads=1",
            ])
            .env("PB_LOCAL_CHILD_APP", app)
            .env("PB_LOCAL_CHILD_ID", id.as_str())
            .env("PB_LOCAL_CHILD_KEY", STANDARD.encode(key.to_bytes()))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .unwrap();
        let to = child.stdin.take();
        let from = BufReader::new(child.stdout.take().unwrap());
        Other { child, to, from }
    }

    fn tell(&mut self, line: &str) {
        let to = self.to.as_mut().unwrap();
        writeln!(to, "{line}").unwrap();
        to.flush().unwrap();
    }

    /// Its next answer, past whatever else the test harness prints.
    fn answer(&mut self) -> String {
        let mut line = String::new();
        loop {
            line.clear();
            assert!(self.from.read_line(&mut line).unwrap() > 0, "it ended");
            // The harness may have begun the line ("test ... ").
            if let Some((_, answer)) = line.trim_end().split_once("pb: ") {
                return answer.to_owned();
            }
        }
    }

    fn ask(&mut self, line: &str) -> String {
        self.tell(line);
        self.answer()
    }
}

impl Drop for Other {
    fn drop(&mut self) {
        drop(self.to.take());
        let _ = self.child.wait();
    }
}

/// The other process. In an ordinary run there's nothing in its
/// environment, and it does nothing.
#[test]
fn child_process() {
    let Ok(app) = std::env::var("PB_LOCAL_CHILD_APP") else {
        return;
    };
    let id = FolderId::parse(&std::env::var("PB_LOCAL_CHILD_ID").unwrap()).unwrap();
    let mut key = SymmetricKey::from_bytes(
        &STANDARD
            .decode(std::env::var("PB_LOCAL_CHILD_KEY").unwrap())
            .unwrap(),
    )
    .unwrap();
    let local = Local::in_app_folder(Path::new(&app));
    let mut open = None;
    let say = |answer: String| {
        println!("pb: {answer}");
        std::io::stdout().flush().unwrap();
    };
    let mut lines = std::io::stdin().lock().lines();
    while let Some(line) = lines.next() {
        let line = line.unwrap();
        let (command, rest) = line.split_once(' ').unwrap_or((&line, ""));
        match command {
            "open" => {
                let (kept, body) = open_kept(&local, &id, &key);
                say(format!("opened {}", kept.vault().saved()));
                open = Some((kept, body.text().to_owned()));
            }
            // One try at saving, as the app makes one.
            "save-once" => {
                let (kept, text) = open.as_mut().unwrap();
                let answer = match kept.save(&body_of(&with_item(text, rest))) {
                    Ok(()) => "saved".to_owned(),
                    Err(KeepError::Newer(_)) => "newer".to_owned(),
                    Err(KeepError::NewPassword) => "new password".to_owned(),
                    Err(error) => format!("{error:?}"),
                };
                say(answer);
            }
            // Saving until it's saved, taking each newer save first.
            "save" => {
                let (kept, text) = open.as_mut().unwrap();
                let mut tries = 0;
                loop {
                    tries += 1;
                    match kept.save(&body_of(&with_item(text, rest))) {
                        Ok(()) => break,
                        Err(KeepError::Newer(newer)) => *text = kept.take(*newer).text().to_owned(),
                        Err(error) => panic!("{error:?}"),
                    }
                }
                say(format!("saved in {tries}"));
            }
            "password" => {
                let (kept, text) = open.as_mut().unwrap();
                let password = NewMasterPassword::for_setting(NEW_PASSWORD).unwrap();
                loop {
                    match kept.change_password(&body_of(text), &password) {
                        Ok(left) => {
                            assert!(left.is_empty());
                            break;
                        }
                        Err(KeepError::Newer(newer)) => *text = kept.take(*newer).text().to_owned(),
                        Err(error) => panic!("{error:?}"),
                    }
                }
                key = kept.vault().user_key().clone();
                say(format!("changed {}", STANDARD.encode(key.to_bytes())));
            }
            "key" => {
                key = SymmetricKey::from_bytes(&STANDARD.decode(rest).unwrap()).unwrap();
                say("ok".to_owned());
            }
            "hold" => {
                let folder = local.vault_folder(&id, false).unwrap();
                let lock = folder
                    .lock("lock", Duration::from_secs(10))
                    .unwrap()
                    .unwrap();
                say("holding".to_owned());
                // Until it's told to let go, or its input ends.
                let _ = lines.next();
                drop(lock);
                say("released".to_owned());
            }
            "quit" => return,
            other => panic!("{other}"),
        }
    }
}

/// The vault as it is on the disk: its save count and its body's text.
fn on_disk(local: &Local, id: &FolderId, key: &SymmetricKey) -> (u64, String) {
    let (kept, body) = open_kept(local, id, key);
    (kept.vault().saved(), body.text().to_owned())
}

fn once(text: &str, item: &str) -> bool {
    text.matches(&format!("\"{item}\"")).count() == 2
}

#[test]
fn one_process_saving_between_the_others_open_and_save_loses_nothing_in_either_order() {
    for first_saves_first in [true, false] {
        let template = template(1);
        let local = Local::in_app_folder(&template.sandbox.app());
        let key = keys().user_key();
        let mut a = Other::start(&template.sandbox.app(), &template.id, key);
        let mut b = Other::start(&template.sandbox.app(), &template.id, key);
        assert_eq!(a.ask("open"), "opened 2");
        assert_eq!(b.ask("open"), "opened 2");
        let (early, late) = if first_saves_first {
            (&mut a, &mut b)
        } else {
            (&mut b, &mut a)
        };
        assert_eq!(early.ask("save-once early"), "saved");
        // The other's save finds the disk changed, and saves nothing.
        assert_eq!(late.ask("save-once late"), "newer");
        let (saved, text) = on_disk(&local, &template.id, key);
        assert_eq!(saved, 3);
        assert!(once(&text, "early") && !text.contains("\"late\""));
        // It takes the newer save, makes its change on it, and saves.
        assert_eq!(late.ask("save late"), "saved in 2");
        let (saved, text) = on_disk(&local, &template.id, key);
        assert_eq!(saved, 4);
        assert!(once(&text, "early") && once(&text, "late"));
    }
}

#[test]
fn several_processes_saving_at_once_each_save_once_and_lose_nothing() {
    let template = template(1);
    let local = Local::in_app_folder(&template.sandbox.app());
    let key = keys().user_key();
    let mut others: Vec<Other> = (0..4)
        .map(|_| Other::start(&template.sandbox.app(), &template.id, key))
        .collect();
    for other in &mut others {
        assert_eq!(other.ask("open"), "opened 2");
    }
    for (n, other) in others.iter_mut().enumerate() {
        other.tell(&format!("save p{n}"));
    }
    let tries: Vec<String> = others.iter_mut().map(|other| other.answer()).collect();
    println!("four processes at once: {tries:?}");
    let (saved, text) = on_disk(&local, &template.id, key);
    assert_eq!(saved, 2 + 4);
    for n in 0..4 {
        assert!(once(&text, &format!("p{n}")), "p{n}");
    }
}

#[test]
fn a_lock_held_by_another_process_is_waited_for_then_said() {
    let template = template(1);
    let local = Local::in_app_folder(&template.sandbox.app());
    let key = keys().user_key();
    let mut holder = Other::start(&template.sandbox.app(), &template.id, key);
    assert_eq!(holder.ask("hold"), "holding");
    let (mut kept, _) = open_kept(
        &local.waiting(Duration::from_millis(300)),
        &template.id,
        key,
    );
    assert!(matches!(kept.save(&body_n(2)), Err(KeepError::Busy)));
    assert_eq!(holder.ask("release"), "released");
    kept.save(&body_n(2)).unwrap();
    // A process that ends lets go of its lock.
    assert_eq!(holder.ask("hold"), "holding");
    drop(holder);
    kept.save(&body_n(3)).unwrap();
}

#[test]
fn a_new_master_password_in_one_process_while_the_other_saves_loses_nothing() {
    for password_first in [true, false] {
        let template = template(1);
        let local = Local::in_app_folder(&template.sandbox.app());
        let key = keys().user_key();
        let mut changer = Other::start(&template.sandbox.app(), &template.id, key);
        let mut saver = Other::start(&template.sandbox.app(), &template.id, key);
        assert_eq!(changer.ask("open"), "opened 2");
        assert_eq!(saver.ask("open"), "opened 2");
        let new_key = if password_first {
            let changed = changer.ask("password");
            let new_key = changed.strip_prefix("changed ").unwrap().to_owned();
            // The other process's save finds another key, and saves nothing.
            assert_eq!(saver.ask("save-once theirs"), "new password");
            // With the new password it opens, and saves.
            assert_eq!(saver.ask(&format!("key {new_key}")), "ok");
            assert_eq!(saver.ask("open"), "opened 3");
            assert_eq!(saver.ask("save-once theirs"), "saved");
            new_key
        } else {
            assert_eq!(saver.ask("save-once theirs"), "saved");
            // The new password takes the other's save first.
            let changed = changer.ask("password");
            changed.strip_prefix("changed ").unwrap().to_owned()
        };
        let new_key = SymmetricKey::from_bytes(&STANDARD.decode(new_key).unwrap()).unwrap();
        let (saved, text) = on_disk(&local, &template.id, &new_key);
        assert_eq!(saved, 4);
        assert!(once(&text, "theirs"));
        // The old password's copies are gone, or were moved out after.
        let dir = template.sandbox.vault_dir(&template.id);
        for name in ["previous-1", "previous-2", "previous-3"] {
            let Ok(file) = std::fs::read(dir.join(name)) else {
                continue;
            };
            let mut checked = super::super::Checked::read(std::io::Cursor::new(file)).unwrap();
            assert!(
                checked.open_with_key(key).is_err(),
                "{name} opens with the old key"
            );
        }
    }
}
