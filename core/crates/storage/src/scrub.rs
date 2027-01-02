//! Takes deleted text out of the database file. SQLite only marks the place of a deleted row as free, so without
//! this its text stays readable in the file until something else is written there.

use rusqlite::{Connection, OptionalExtension};

use crate::{Storage, StorageError};

/// Set from clearing all chats until the file has been written again without them.
const CLEARED_KEY: &str = "cleared_chats_in_file";

/// Whether deletes on this connection overwrite what they free.
pub(crate) fn overwrite_deleted(conn: &Connection, on: bool) -> Result<(), StorageError> {
    conn.execute_batch(match on {
        true => "PRAGMA secure_delete = ON",
        false => "PRAGMA secure_delete = OFF",
    })?;
    Ok(())
}

/// Notes, in the transaction that clears the chats, that the file still holds them.
pub(crate) fn note_cleared(conn: &Connection) -> Result<(), StorageError> {
    conn.execute(
        "INSERT OR REPLACE INTO kv (key, value) VALUES (?1, '1')",
        [CLEARED_KEY],
    )?;
    Ok(())
}

/// Writes the file again with only what is left, if the chats were cleared. That is far less than overwriting each
/// of them. The note goes last, so one that was stopped, had no room or was held up by a reader is done again.
pub(crate) fn finish_clearing(conn: &Connection) -> Result<(), StorageError> {
    let noted = conn
        .query_row("SELECT 1 FROM kv WHERE key = ?1", [CLEARED_KEY], |_| Ok(()))
        .optional()?;
    if noted.is_none() {
        return Ok(());
    }
    conn.execute_batch("VACUUM")?;
    let held_up: bool = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| row.get(0))?;
    if held_up {
        tracing::warn!(target: "storage.scrub", "the database is being read; the next start clears its file");
        return Ok(());
    }
    conn.execute("DELETE FROM kv WHERE key = ?1", [CLEARED_KEY])?;
    Ok(())
}

impl Storage {
    /// Finishes clearing the file when the app was closed, or had no room, before that was done.
    pub fn finish_clearing(&self) -> Result<(), StorageError> {
        self.write("finishClearing", |conn| finish_clearing(conn))
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::time::Duration;

    use super::*;
    use crate::background_check::DELAY;
    use crate::{RunSave, SourceSave};

    /// Not one word, so it is only found where a message or a page is stored, never in the list of words.
    const SAID: &str = "Zebra Quilt Harbour";

    fn save(storage: &Storage, id: &str) {
        let long = format!("{SAID} ").repeat(1000);
        let chat = serde_json::json!({"id": id, "title": SAID, "updatedAt": 1, "messages": [
            {"id": "m1", "role": "user", "content": SAID}, {"id": "m2", "role": "assistant", "content": long}]});
        storage
            .save_chat(&serde_json::from_value(chat).expect("a chat"))
            .expect("save");
        storage
            .save_research_run(&RunSave {
                id: format!("run-{id}"),
                chat_id: Some(id.into()),
                question: SAID.into(),
                depth: "quick".into(),
                status: "done".into(),
                plan_json: "{}".into(),
                hosts_json: "[]".into(),
                sources: vec![SourceSave {
                    id: "s1".into(),
                    status: "read".into(),
                    text: Some(long),
                    ..SourceSave::default()
                }],
                ..RunSave::default()
            })
            .expect("save");
    }

    /// How often the text stands in the database file and its journal.
    fn found(dir: &Path) -> usize {
        ["draggy.db", "draggy.db-wal"]
            .iter()
            .filter_map(|name| std::fs::read(dir.join(name)).ok())
            .map(|bytes| {
                let text = SAID.as_bytes();
                bytes.windows(text.len()).filter(|at| *at == text).count()
            })
            .sum()
    }

    fn other(dir: &Path) -> Connection {
        Connection::open(dir.join("draggy.db")).expect("opens")
    }

    fn fold_in(dir: &Path) {
        other(dir)
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("folds the journal in");
    }

    fn noted(storage: &Storage) -> bool {
        storage.get_value(CLEARED_KEY).expect("reads").is_some()
    }

    #[test]
    fn a_deleted_chat_and_its_research_leave_no_text_in_the_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open(dir.path()).expect("open");
        save(&storage, "a");
        fold_in(dir.path());
        assert!(found(dir.path()) > 0);
        storage.delete_chat("a").expect("deletes");
        fold_in(dir.path());
        assert_eq!(found(dir.path()), 0);
    }

    #[test]
    fn clearing_the_chats_leaves_a_small_file_without_them_that_goes_on_working() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open(dir.path()).expect("open");
        for n in 0..20 {
            save(&storage, &format!("c{n}"));
        }
        fold_in(dir.path());
        let size = || {
            std::fs::metadata(dir.path().join("draggy.db"))
                .expect("a file")
                .len()
        };
        let before = size();
        storage.clear_chats().expect("clears");
        assert_eq!(found(dir.path()), 0);
        assert!(size() * 2 < before, "{} of {before}", size());
        assert!(!noted(&storage));

        save(&storage, "next");
        assert_eq!(storage.search_chats("quilt").len(), 2);
        storage.delete_chat("next").expect("deletes");
        fold_in(dir.path());
        assert_eq!(found(dir.path()), 0, "deletes overwrite again");
    }

    #[test]
    fn a_reader_or_a_stop_leaves_the_file_to_the_next_start() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage =
            Storage::open_waiting(dir.path(), DELAY, Duration::from_millis(50)).expect("open");
        save(&storage, "a");
        let reader = other(dir.path());
        reader
            .execute_batch("BEGIN; SELECT COUNT(*) FROM chats;")
            .expect("reads");
        storage.clear_chats().expect("the chats are gone");
        assert!(storage.load_chat_summaries().expect("lists").is_empty());
        assert!(noted(&storage));
        drop(reader);
        drop(storage);

        let storage = Storage::open(dir.path()).expect("the next start");
        storage.finish_clearing().expect("finishes");
        assert_eq!(found(dir.path()), 0);
        assert!(!noted(&storage));

        save(&storage, "b");
        let mut conn = storage.lock().expect("open");
        overwrite_deleted(&conn, false).expect("as clearing does");
        storage.clear_all(&mut conn).expect("clears");
        drop(conn);
        // Stopped before the file was written again.
        drop(storage);
        assert!(found(dir.path()) > 0);
        let storage = Storage::open(dir.path()).expect("the next start");
        storage.finish_clearing().expect("finishes");
        assert_eq!(found(dir.path()), 0);
    }

    #[test]
    fn a_start_leaves_a_file_alone_whose_chats_were_not_cleared() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open(dir.path()).expect("open");
        for n in 0..5 {
            save(&storage, &format!("c{n}"));
        }
        storage.delete_chat("c1").expect("deletes");
        let free = || -> i64 {
            other(dir.path())
                .query_row("PRAGMA freelist_count", [], |row| row.get(0))
                .expect("counts")
        };
        let before = free();
        assert!(before > 0);
        storage.finish_clearing().expect("nothing to do");
        assert_eq!(free(), before);
    }
}
