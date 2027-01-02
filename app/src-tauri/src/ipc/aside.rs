//! Saved lists that are damaged. Each is moved into a file in the data folder, where it can still be repaired, and a
//! new list is started. One that only could not be read is not damaged, and stays where it is.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_providers::registry;
use draggy_storage::secrets::write_private_atomic_with;
use draggy_storage::{Storage, StorageError, held::Disk};
use serde::de::IgnoredAny;
use serde_json::{Map, Value};

/// A list kept in the database.
pub struct List {
    pub key: &'static str,
    /// What a damaged one is called in the data folder, before the time.
    file: &'static str,
    is_damaged: fn(&str) -> bool,
    /// What takes the place of a damaged one, when that is not an empty list.
    fresh: Option<&'static str>,
}

pub static PROVIDERS: List = List {
    key: registry::LIST_KEY,
    file: "providers.json",
    is_damaged: registry::is_damaged,
    fresh: None,
};
pub static MCP_SERVERS: List = List {
    key: "mcpServers",
    file: "mcp-servers.json",
    is_damaged: is_no_object,
    fresh: None,
};
/// The servers that are switched on.
pub static MCP_ENABLED: List = List {
    key: "mcpEnabledByWorkspace",
    file: "mcp-enabled.json",
    is_damaged: is_no_object,
    fresh: None,
};

pub static API_SERVER: List = List {
    key: "apiServer",
    file: "api-server.json",
    is_damaged: is_no_object,
    fresh: None,
};

/// Which skills are on. Without the switches a skill the person turned off would be on again, so all start off.
pub static SKILLS: List = List {
    key: "skillsEnabled",
    file: "skills-enabled.json",
    is_damaged: is_no_object,
    fresh: Some(r#"{"*":false}"#),
};

pub static SETTINGS: List = List {
    key: crate::theme::SETTINGS_KEY,
    file: "settings.json",
    is_damaged: is_no_text_of_an_object,
    fresh: None,
};

/// The window writes these. It may cut a text inside an emoji, which `Value` refuses and JavaScript reads.
fn is_no_text_of_an_object(text: &str) -> bool {
    !text.trim_start().starts_with('{') || serde_json::from_str::<IgnoredAny>(text).is_err()
}

fn is_no_object(text: &str) -> bool {
    serde_json::from_str::<Map<String, Value>>(text).is_err()
}

/// Held while a list is moved, so that a new one started by then is not taken for the damaged one.
static MOVING: Mutex<()> = Mutex::new(());

impl List {
    /// The saved text, with a damaged one set aside first. `None` when nothing is saved, and once for a damaged list
    /// that starts empty.
    pub fn read(&self, db: &Storage) -> Result<Option<String>, StorageError> {
        let _moving = MOVING.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(text) = db.get_value(self.key)? else {
            return Ok(None);
        };
        if !(self.is_damaged)(&text) {
            return Ok(Some(text));
        }
        let kept = new_file(self.file, db.folder());
        write_private_atomic_with(&Disk, &kept, text.as_bytes())?;
        if let Err(error) = db.set_value(self.key, self.fresh.unwrap_or("{}")) {
            // The damaged list is still in the database, so the next read moves it.
            let _ = std::fs::remove_file(&kept);
            return Err(error);
        }
        tracing::warn!(target: "storage", list = self.key, "the saved list is damaged, so it is set aside");
        Ok(self.fresh.map(str::to_owned))
    }

    /// Where the last damaged list is kept, if one still is.
    pub fn kept(&self, folder: &Path) -> Option<PathBuf> {
        last_kept(self.file, folder)
    }
}

const PROJECTS_FILE: &str = "projects.json";

/// Sets aside the damaged settings and permissions of projects. The projects themselves stay.
pub fn projects(db: &Storage) -> Result<(), StorageError> {
    let mut kept = None;
    let cleared = db.clear_damaged_workspaces(|text| {
        let file = new_file(PROJECTS_FILE, db.folder());
        write_private_atomic_with(&Disk, &file, text.as_bytes())?;
        kept = Some(file);
        Ok(())
    });
    match (&cleared, kept) {
        (Ok(()), Some(_)) => {
            tracing::warn!(target: "storage", "damaged settings of projects are set aside");
        }
        (Err(_), Some(file)) => {
            // They are still in the database, so the next read moves them.
            let _ = std::fs::remove_file(file);
        }
        (_, None) => {}
    }
    cleared
}

/// Where the last damaged settings of projects are kept.
pub fn kept_projects(folder: &Path) -> Option<PathBuf> {
    last_kept(PROJECTS_FILE, folder)
}

fn new_file(name: &str, folder: &Path) -> PathBuf {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis());
    folder.join(format!("{name}.unreadable-{stamp}"))
}

fn last_kept(name: &str, folder: &Path) -> Option<PathBuf> {
    let prefix = format!("{name}.unreadable-");
    let names = std::fs::read_dir(folder).ok()?.flatten();
    let last = names
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(&prefix))
        .max()?;
    Some(folder.join(last))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn open() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().expect("tempdir");
        let db = Storage::open(dir.path()).expect("open");
        (dir, db)
    }

    #[test]
    fn a_damaged_list_is_kept_in_a_file_and_a_new_one_is_started() {
        for list in [
            &PROVIDERS,
            &MCP_SERVERS,
            &MCP_ENABLED,
            &API_SERVER,
            &SETTINGS,
            &SKILLS,
        ] {
            for damaged in ["{\"instances\":[{", "[]", "\"text\"", ""] {
                let (dir, db) = open();
                db.set_value(list.key, damaged).expect("damaged");

                assert_eq!(list.read(&db).expect("read").as_deref(), list.fresh);

                let kept = list.kept(dir.path()).expect("kept");
                let text = std::fs::read_to_string(kept).expect("file");
                assert_eq!(text, damaged);
                assert_eq!(
                    list.read(&db).expect("read").as_deref(),
                    Some(list.fresh.unwrap_or("{}"))
                );
            }
        }
    }

    #[test]
    fn settings_the_window_can_read_are_not_damaged() {
        let (dir, db) = open();
        let cut_emoji = r#"{"customInstructions":["Answer with \ud83d"]}"#;
        db.set_value(SETTINGS.key, cut_emoji).expect("saved");

        assert_eq!(
            SETTINGS.read(&db).expect("read").as_deref(),
            Some(cut_emoji)
        );
        assert_eq!(SETTINGS.kept(dir.path()), None);
    }

    #[test]
    fn a_list_that_is_whole_or_was_never_saved_stays_where_it_is() {
        let (dir, db) = open();
        assert_eq!(MCP_SERVERS.read(&db).expect("read"), None);
        let whole = "{\"notion\":{\"enabled\":true}}";
        db.set_value(MCP_SERVERS.key, whole).expect("saved");

        assert_eq!(MCP_SERVERS.read(&db).expect("read").as_deref(), Some(whole));
        assert_eq!(MCP_SERVERS.kept(dir.path()), None);
    }

    #[test]
    fn damaged_permissions_of_a_project_are_kept_in_a_file() {
        let (dir, db) = open();
        projects(&db).expect("nothing to do");
        assert_eq!(kept_projects(dir.path()), None);
        let other = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("other");
        let damage = "UPDATE workspaces SET grants = '[{\"tool\":\"read_file' WHERE id = 'default'";
        other.execute_batch(damage).expect("damaged");
        let refuse = "CREATE TRIGGER refuse BEFORE UPDATE ON workspaces BEGIN SELECT RAISE(ABORT, 'full'); END";
        other.execute_batch(refuse).expect("trigger");

        assert!(projects(&db).is_err());
        assert_eq!(kept_projects(dir.path()), None);

        other.execute_batch("DROP TRIGGER refuse").expect("dropped");
        projects(&db).expect("set aside");
        let kept = kept_projects(dir.path()).expect("kept");
        let text = std::fs::read_to_string(kept).expect("file");
        assert!(text.contains("read_file"), "{text}");
        assert_eq!(db.list_workspaces().expect("read").len(), 1);
    }

    #[test]
    fn a_list_that_cannot_be_read_now_is_never_set_aside() {
        let (dir, db) = open();
        db.set_value(PROVIDERS.key, "{\"instances\":[]}")
            .expect("saved");
        let other = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("other");
        other
            .execute_batch("UPDATE kv SET value = CAST(value AS BLOB)")
            .expect("changed");
        assert!(PROVIDERS.read(&db).is_err());

        db.close();
        assert!(PROVIDERS.read(&db).is_err());
        assert_eq!(PROVIDERS.kept(dir.path()), None);
    }

    #[test]
    fn a_damaged_list_that_cannot_be_moved_stays_and_is_an_error() {
        let (dir, db) = open();
        db.set_value(MCP_SERVERS.key, "{").expect("damaged");
        let other = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("other");
        let refuse =
            "CREATE TRIGGER refuse BEFORE UPDATE ON kv BEGIN SELECT RAISE(ABORT, 'full'); END";
        other.execute_batch(refuse).expect("trigger");

        assert!(MCP_SERVERS.read(&db).is_err());

        assert_eq!(MCP_SERVERS.kept(dir.path()), None);
        let still = db.get_value(MCP_SERVERS.key).expect("read");
        assert_eq!(still.as_deref(), Some("{"));
    }
}
