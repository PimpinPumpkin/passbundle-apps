//! The vaults as the screens list them (the meta repo's DESIGN.md, "Where
//! it lives" and "The screens (piece 7)"): each one's name and color, their
//! order, and the vault the screens show, in `local.json` beside when each
//! was last backed up (backups.rs). Every change goes through backups.rs'
//! `change_local`: read as JSON values, the one value changed, everything
//! else kept at every level, and a file that isn't that form, or can't be
//! read, never written over. A folder in `local/` the file doesn't list is
//! still a vault (accounts.rs shows it after the listed ones); nothing here
//! deletes anything.

use std::collections::HashMap;
use std::path::Path;

use serde_json::{json, Value};

use super::backups::{change_entry, change_local, read_local};
use super::{FolderId, LocalError};

/// What `local.json` lists now, as it's written: each id once, in its
/// order, with the name and tone it has, if they're text. Whether a name or
/// a tone is one the screens take is the caller's to check (accounts.rs).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Listed {
    pub order: Vec<String>,
    pub names: HashMap<String, String>,
    pub tones: HashMap<String, String>,
    /// The vault the screens showed last, if one did.
    pub shown: Option<String>,
}

/// `local.json`, as it lists the vaults: nothing when it isn't there, can't
/// be read, or isn't the form this reads.
pub fn read(app: &Path) -> Listed {
    let Some(local) = read_local(app) else {
        return Listed::default();
    };
    let mut listed = Listed::default();
    if let Some(Value::Array(vaults)) = local.get("vaults") {
        for entry in vaults {
            let Some(id) = entry.get("id").and_then(Value::as_str) else {
                continue;
            };
            if !crate::accounts::is_id(id) || listed.order.iter().any(|o| o == id) {
                continue;
            }
            listed.order.push(id.to_owned());
            if let Some(name) = entry.get("name").and_then(Value::as_str) {
                listed.names.insert(id.to_owned(), name.to_owned());
            }
            if let Some(tone) = entry.get("tone").and_then(Value::as_str) {
                listed.tones.insert(id.to_owned(), tone.to_owned());
            }
        }
    }
    listed.shown = local
        .get("shown")
        .and_then(Value::as_str)
        .filter(|id| crate::accounts::is_id(id))
        .map(str::to_owned);
    listed
}

/// Names a vault and gives it a color, listing it at the end if it isn't
/// listed yet: `name` None takes its name out (it's "On this device"), and
/// `tone` None keeps the color it has. Everything else in its entry, and in
/// the file, stays.
pub fn label(
    app: &Path,
    id: &FolderId,
    name: Option<&str>,
    tone: Option<&str>,
) -> Result<(), LocalError> {
    change_entry(
        app,
        id,
        |entry| {
            match name {
                Some(name) => entry.insert("name".to_owned(), json!(name)),
                None => entry.remove("name"),
            };
            if let Some(tone) = tone {
                entry.insert("tone".to_owned(), json!(tone));
            }
        },
        false,
    )
}

/// Keeps which vault the screens show for the next start, or (None) that
/// an account is shown. Nothing is written when it says so already.
pub fn show(app: &Path, shown: Option<&FolderId>) -> Result<(), LocalError> {
    change_local(app, |local, _| {
        let now = shown.map(|id| json!(id.as_str()));
        if local.get("shown") == now.as_ref() {
            return Ok(false);
        }
        match now {
            Some(id) => local.insert("shown".to_owned(), id),
            None => local.remove("shown"),
        };
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder() -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("pb-listed-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn id(n: u8) -> FolderId {
        FolderId::parse(&format!("{n:0>32}")).unwrap()
    }

    fn file(dir: &Path) -> Value {
        serde_json::from_str(&std::fs::read_to_string(dir.join("local.json")).unwrap()).unwrap()
    }

    #[test]
    fn names_colors_order_and_the_vault_shown_keep_everything_else() {
        let dir = folder();
        assert_eq!(read(&dir), Listed::default());
        // Nothing to say: nothing written.
        show(&dir, None).unwrap();
        assert!(!dir.join("local.json").exists());

        // What a newer version wrote, at every level, stays.
        std::fs::write(
            dir.join("local.json"),
            json!({
                "later": {"kept": true},
                "vaults": [
                    {"id": id(2).as_str(), "lastBackup": {"at": 5, "saved": 1}, "later": [1]},
                    {"id": "not an id", "name": "Skipped"},
                ],
            })
            .to_string(),
        )
        .unwrap();
        label(&dir, &id(1), Some("Home"), Some("ruby")).unwrap();
        label(&dir, &id(2), Some("Work"), Some("gold")).unwrap();
        label(&dir, &id(2), None, None).unwrap();
        show(&dir, Some(&id(1))).unwrap();
        let listed = read(&dir);
        assert_eq!(listed.order, [id(2).as_str(), id(1).as_str()]);
        assert_eq!(listed.names.get(id(1).as_str()).unwrap(), "Home");
        assert!(!listed.names.contains_key(id(2).as_str()));
        assert_eq!(listed.tones.get(id(2).as_str()).unwrap(), "gold");
        assert_eq!(listed.shown.as_deref(), Some(id(1).as_str()));
        let written = file(&dir);
        assert_eq!(written["later"], json!({"kept": true}));
        assert_eq!(
            written["vaults"][0]["lastBackup"],
            json!({"at": 5, "saved": 1})
        );
        assert_eq!(written["vaults"][0]["later"], json!([1]));
        assert_eq!(written["vaults"][1]["name"], "Skipped");
        show(&dir, None).unwrap();
        assert_eq!(read(&dir).shown, None);
        assert!(file(&dir).get("shown").is_none());
        assert_eq!(file(&dir)["later"], json!({"kept": true}));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_isnt_its_form_is_never_written_over() {
        // Not JSON, or not an object: nothing is written, and it lists none.
        for text in ["not json", "[1, 2]"] {
            let dir = folder();
            std::fs::write(dir.join("local.json"), text).unwrap();
            assert_eq!(read(&dir), Listed::default(), "{text}");
            assert!(label(&dir, &id(1), Some("Home"), None).is_err(), "{text}");
            assert!(show(&dir, Some(&id(1))).is_err(), "{text}");
            assert_eq!(
                std::fs::read_to_string(dir.join("local.json")).unwrap(),
                text
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
        // A list that isn't one: no name or color is written over it, and
        // the vault shown, a value of its own, keeps it as it is.
        let dir = folder();
        std::fs::write(dir.join("local.json"), r#"{"vaults": "not a list"}"#).unwrap();
        assert!(label(&dir, &id(1), Some("Home"), None).is_err());
        show(&dir, Some(&id(1))).unwrap();
        assert_eq!(file(&dir)["vaults"], "not a list");
        assert_eq!(read(&dir).shown.as_deref(), Some(id(1).as_str()));
        let _ = std::fs::remove_dir_all(&dir);
        // Something in the list that isn't an entry: kept, and the vault
        // listed after it.
        let dir = folder();
        std::fs::write(dir.join("local.json"), r#"{"vaults": [7]}"#).unwrap();
        label(&dir, &id(1), Some("Home"), None).unwrap();
        assert_eq!(file(&dir)["vaults"][0], 7);
        assert_eq!(read(&dir).order, [id(1).as_str()]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
