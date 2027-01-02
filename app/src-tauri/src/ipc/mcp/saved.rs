//! The MCP server list and the list of switched-on servers, as the database keeps them. One that could not be read
//! never counts as empty and is never saved over, and a damaged one is set aside.

use std::fmt;
use std::sync::{Mutex, PoisonError};

use draggy_storage::{Storage, StorageError};
use serde_json::{Map, Value};

use crate::ipc::aside::{List, MCP_SERVERS};

pub const UNREAD: &str = "Draggy could not read the MCP settings. Try again.";
const UNSAVED: &str = "Draggy could not save the MCP settings.";

/// Held through a change, so that two changes at once both last.
static CHANGING: Mutex<()> = Mutex::new(());

#[derive(Debug)]
pub enum Failure {
    /// Nothing is known about the list.
    Unread(StorageError),
    Unsaved(StorageError),
}

impl Failure {
    /// The sentence for the person.
    pub fn said(&self) -> &'static str {
        match self {
            Self::Unread(_) => UNREAD,
            Self::Unsaved(_) => UNSAVED,
        }
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unread(error) => write!(f, "list not read: {error}"),
            Self::Unsaved(error) => write!(f, "list not saved: {error}"),
        }
    }
}

/// The saved list. It is empty only when none was ever saved, or a damaged one was set aside.
pub fn read(db: &Storage, list: &List) -> Result<Map<String, Value>, Failure> {
    match list.read(db).map_err(Failure::Unread)? {
        Some(text) => {
            serde_json::from_str(&text).map_err(|error| Failure::Unread(StorageError::Json(error)))
        }
        None => Ok(Map::new()),
    }
}

/// Changes the saved list as it is now, and saves it.
pub fn change<T>(
    db: &Storage,
    list: &List,
    change: impl FnOnce(&mut Map<String, Value>) -> T,
) -> Result<T, Failure> {
    let _changing = CHANGING.lock().unwrap_or_else(PoisonError::into_inner);
    let mut stored = read(db, list)?;
    let done = change(&mut stored);
    db.set_value(list.key, &Value::Object(stored).to_string())
        .map_err(Failure::Unsaved)?;
    Ok(done)
}

/// Adds the servers whose id is free by now. `clear` first forgets what an earlier server of that name left behind.
/// False, with nothing added, when it could not.
pub fn add_new(
    db: &Storage,
    servers: Map<String, Value>,
    clear: impl Fn(&str) -> bool,
) -> Result<bool, Failure> {
    change(db, &MCP_SERVERS, |stored| {
        let new: Map<String, Value> = servers
            .into_iter()
            .filter(|(id, _)| !stored.contains_key(id))
            .collect();
        let cleared = new.keys().all(|id| clear(id));
        if cleared {
            stored.extend(new);
        }
        cleared
    })
}

/// Saves one server. `plan` is told which server has the id at that moment, and nothing changes when it refuses.
pub fn save_one(
    db: &Storage,
    list: &List,
    id: String,
    plan: impl FnOnce(Option<&Value>) -> Result<Value, String>,
) -> Result<Result<(), String>, Failure> {
    change(db, list, |stored| {
        let entry = plan(stored.get(&id))?;
        stored.insert(id, entry);
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn open() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Storage::open(dir.path()).expect("open");
        (dir, db)
    }

    fn add(db: &Storage, id: &str) -> Result<(), Failure> {
        change(db, &MCP_SERVERS, |list| {
            list.insert(id.to_owned(), json!({ "enabled": true }));
        })
    }

    #[test]
    fn a_list_that_was_never_saved_is_empty_and_takes_servers() {
        let (_dir, db) = open();
        assert!(read(&db, &MCP_SERVERS).expect("read").is_empty());

        add(&db, "one").expect("saved");
        add(&db, "two").expect("saved");

        let ids: Vec<String> = read(&db, &MCP_SERVERS)
            .expect("read")
            .keys()
            .cloned()
            .collect();
        assert_eq!(ids, ["one", "two"]);
    }

    #[test]
    fn a_server_added_during_an_import_stays_and_keeps_its_keys() {
        let (_dir, db) = open();
        add(&db, "files").expect("saved");
        let found = json!({ "files": { "command": "other" }, "notes": { "command": "notes" } });
        let found = found.as_object().cloned().expect("object");
        let cleared = std::cell::RefCell::new(Vec::new());
        let clear = |works: bool| {
            let cleared = &cleared;
            move |id: &str| {
                cleared.borrow_mut().push(id.to_owned());
                works
            }
        };

        assert!(!add_new(&db, found.clone(), clear(false)).expect("read"));
        assert_eq!(read(&db, &MCP_SERVERS).expect("read").len(), 1);
        assert!(add_new(&db, found, clear(true)).expect("saved"));

        assert_eq!(*cleared.borrow(), ["notes", "notes"]);
        let stored = read(&db, &MCP_SERVERS).expect("read");
        assert_eq!(stored["files"], json!({ "enabled": true }));
        assert_eq!(stored["notes"], json!({ "command": "notes" }));
    }

    #[test]
    fn a_refused_server_leaves_the_one_that_has_its_id() {
        let (_dir, db) = open();
        add(&db, "files").expect("saved");
        let only_when_free = |id: &str| {
            save_one(
                &db,
                &MCP_SERVERS,
                id.to_owned(),
                |existing| match existing {
                    Some(_) => Err("taken".to_owned()),
                    None => Ok(json!({ "command": "npx" })),
                },
            )
            .expect("read")
        };

        assert_eq!(only_when_free("files"), Err("taken".to_owned()));
        assert_eq!(only_when_free("files-2"), Ok(()));

        let stored = read(&db, &MCP_SERVERS).expect("read");
        assert_eq!(stored["files"], json!({ "enabled": true }));
        assert_eq!(stored["files-2"], json!({ "command": "npx" }));
    }

    #[test]
    fn a_damaged_list_is_set_aside_and_a_new_one_takes_servers() {
        let (dir, db) = open();
        db.set_value(MCP_SERVERS.key, "{\"notion\":{\"enabled\":true}")
            .expect("damaged");

        add(&db, "one").expect("saved");

        assert_eq!(read(&db, &MCP_SERVERS).expect("read").len(), 1);
        let kept = MCP_SERVERS.kept(dir.path()).expect("kept");
        let text = std::fs::read_to_string(kept).expect("file");
        assert_eq!(text, "{\"notion\":{\"enabled\":true}");
    }

    #[test]
    fn a_list_that_could_not_be_read_once_keeps_its_servers() {
        let (dir, db) = open();
        add(&db, "one").expect("saved");
        // As bytes the value cannot be read as text, while a save would still go through.
        let other = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("other");
        let keep_as = |kind: &str| {
            let change = format!("UPDATE kv SET value = CAST(value AS {kind})");
            other.execute_batch(&change).expect("changed");
        };

        keep_as("BLOB");
        assert_eq!(add(&db, "two").expect_err("refused").said(), UNREAD);
        keep_as("TEXT");

        add(&db, "two").expect("saved");
        assert_eq!(read(&db, &MCP_SERVERS).expect("read").len(), 2);
    }

    #[test]
    fn a_closed_database_is_not_an_empty_list() {
        let (_dir, db) = open();
        add(&db, "one").expect("saved");
        db.close();

        assert_eq!(read(&db, &MCP_SERVERS).expect_err("closed").said(), UNREAD);
        assert_eq!(add(&db, "two").expect_err("closed").said(), UNREAD);
    }
}
