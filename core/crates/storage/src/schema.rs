//! The schema Electron-era builds created, so both read the same file.
//! Changes here must be additive: the last Electron release has to keep opening the database.

use rusqlite::Connection;

/// The version the kv row `schema_version` records. Electron-era builds read that row, not `PRAGMA user_version`.
pub const SCHEMA_VERSION: i64 = 4;

/// Idempotent: every statement is `IF NOT EXISTS`, so running it on an open database changes nothing.
const SCHEMA: &str = r#"
  PRAGMA journal_mode = WAL;
  PRAGMA foreign_keys = ON;

  CREATE TABLE IF NOT EXISTS workspaces (
    id              TEXT PRIMARY KEY,
    name            TEXT NOT NULL,
    kind            TEXT NOT NULL DEFAULT 'chat',
    root_path       TEXT,
    permission_mode TEXT NOT NULL DEFAULT 'ask',
    settings        TEXT,
    grants          TEXT,
    created_at      INTEGER NOT NULL,
    updated_at      INTEGER NOT NULL
  );

  CREATE TABLE IF NOT EXISTS chats (
    id                TEXT PRIMARY KEY,
    title             TEXT NOT NULL,
    updated_at        INTEGER NOT NULL,
    is_out_of_context INTEGER NOT NULL DEFAULT 0,
    compaction        TEXT,
    workspace_id      TEXT,
    plan              TEXT
  );

  CREATE TABLE IF NOT EXISTS messages (
    row_id   INTEGER PRIMARY KEY AUTOINCREMENT,
    id       TEXT NOT NULL,
    chat_id  TEXT NOT NULL REFERENCES chats(id) ON DELETE CASCADE,
    position INTEGER NOT NULL,
    role     TEXT NOT NULL,
    payload  TEXT NOT NULL,
    UNIQUE (chat_id, id)
  );

  CREATE INDEX IF NOT EXISTS messages_by_chat ON messages(chat_id, position);

  CREATE TABLE IF NOT EXISTS attachments (
    message_row_id INTEGER NOT NULL REFERENCES messages(row_id) ON DELETE CASCADE,
    position       INTEGER NOT NULL,
    name           TEXT NOT NULL,
    type           TEXT NOT NULL,
    blob_hash      TEXT NOT NULL,
    PRIMARY KEY (message_row_id, position)
  );

  CREATE INDEX IF NOT EXISTS attachments_by_blob ON attachments(blob_hash);

  CREATE TABLE IF NOT EXISTS blobs (
    hash  TEXT PRIMARY KEY,
    bytes INTEGER NOT NULL
  );

  CREATE TABLE IF NOT EXISTS video_index (
    hash       TEXT PRIMARY KEY,
    version    INTEGER NOT NULL DEFAULT 0,
    json       TEXT,
    created_at INTEGER NOT NULL
  );

  CREATE TABLE IF NOT EXISTS kv (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
  );

  CREATE TABLE IF NOT EXISTS checkpoints (
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    workspace_id TEXT NOT NULL,
    chat_id      TEXT,
    path         TEXT NOT NULL,
    action       TEXT NOT NULL,
    detail       TEXT,
    before_hash  TEXT,
    after_hash   TEXT,
    created_at   INTEGER NOT NULL
  );

  CREATE INDEX IF NOT EXISTS checkpoints_by_workspace
    ON checkpoints(workspace_id, created_at DESC);

  CREATE TABLE IF NOT EXISTS metrics (
    id              INTEGER PRIMARY KEY AUTOINCREMENT,
    recorded_at     INTEGER NOT NULL,
    workspace_id    TEXT,
    chat_id         TEXT,
    model           TEXT NOT NULL,
    prompt_tokens   INTEGER NOT NULL DEFAULT 0,
    response_tokens INTEGER NOT NULL DEFAULT 0,
    response_ms     REAL NOT NULL DEFAULT 0,
    first_token_ms  REAL,
    load_ms         REAL NOT NULL DEFAULT 0,
    task_ms         REAL NOT NULL DEFAULT 0,
    loops           INTEGER NOT NULL DEFAULT 1,
    tools           TEXT
  );

  CREATE INDEX IF NOT EXISTS metrics_by_time ON metrics(recorded_at DESC);

  CREATE VIRTUAL TABLE IF NOT EXISTS message_search
    USING fts5(chat_id UNINDEXED, message_id UNINDEXED, body);
"#;

/// Creates what the schema lacks and sets up the connection for writing.
pub(crate) fn prepare(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA)?;
    relax_sync(conn)
}

/// Lets a commit return before it reaches the disk. In WAL mode a power cut can then undo the last commits but
/// not damage the file. A rollback journal gives no such promise, so a database that could not enter WAL mode
/// keeps syncing every commit.
fn relax_sync(conn: &Connection) -> rusqlite::Result<()> {
    let mode: String = conn.query_row("PRAGMA journal_mode", [], |row| row.get(0))?;
    if mode.eq_ignore_ascii_case("wal") {
        conn.execute_batch("PRAGMA synchronous = NORMAL")?;
    }
    Ok(())
}

/// Puts every commit so far on disk. Called before deleting anything outside the database that an undone commit
/// would still need. Must run outside a transaction, since SQLite refuses to change `synchronous` inside one.
pub(crate) fn sync_commits(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch("PRAGMA synchronous = FULL")?;
    let synced = commit_a_page(conn);
    relax_sync(conn)?;
    synced
}

/// Commits a change that leaves no trace. A synced commit takes the ones before it along, but SQLite writes
/// nothing for one that changed no page, such as an update to the same value.
fn commit_a_page(conn: &Connection) -> rusqlite::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute(
        "INSERT INTO kv (key, value) VALUES ('sync_commits', '')",
        [],
    )?;
    tx.execute("DELETE FROM kv WHERE key = 'sync_commits'", [])?;
    tx.commit()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use serde_json::json;

    use super::*;
    use crate::{Chat, Storage};

    #[cfg(unix)]
    const FULL: i64 = 2;
    const NORMAL: i64 = 1;

    fn synchronous(conn: &Connection) -> i64 {
        conn.query_row("PRAGMA synchronous", [], |row| row.get(0))
            .expect("synchronous")
    }

    fn store_level(store: &Storage) -> i64 {
        synchronous(&store.lock().expect("open"))
    }

    fn chat(id: &str) -> Chat {
        serde_json::from_value(json!({
            "id": id,
            "title": id,
            "updatedAt": 1000,
            "messages": [{"id": "m1", "role": "user", "content": "hello", "textContent": "hello"}]
        }))
        .expect("a chat")
    }

    #[test]
    fn an_opened_a_reopened_and_a_rebuilt_database_all_sync_at_normal() {
        let dir = tempfile::tempdir().expect("temp dir");
        for _ in 0..2 {
            let store = Storage::open(dir.path()).expect("open");
            assert_eq!(store_level(&store), NORMAL);
        }

        fs::write(dir.path().join("draggy.db"), "not a database").expect("damage");
        let rebuilt = Storage::open(dir.path()).expect("rebuild");
        assert!(rebuilt.set_aside().is_some());
        assert_eq!(store_level(&rebuilt), NORMAL);
    }

    /// The `unix-none` VFS has no shared memory, so SQLite refuses WAL there as it does on some network drives.
    #[cfg(unix)]
    #[test]
    fn a_database_that_cannot_enter_wal_mode_keeps_syncing_every_commit() {
        let dir = tempfile::tempdir().expect("temp dir");
        let conn = Connection::open_with_flags_and_vfs(
            dir.path().join("draggy.db"),
            rusqlite::OpenFlags::default(),
            "unix-none",
        )
        .expect("open");
        prepare(&conn).expect("prepare");

        let mode: String = conn
            .query_row("PRAGMA journal_mode", [], |row| row.get(0))
            .expect("journal mode");
        assert_eq!(mode, "delete");
        assert_eq!(synchronous(&conn), FULL);
        sync_commits(&conn).expect("sync");
        assert_eq!(synchronous(&conn), FULL);
    }

    #[test]
    fn deleting_and_importing_leave_the_connection_at_normal() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Storage::open(dir.path()).expect("open");
        store.save_chat(&chat("gone")).expect("save");
        store.delete_chat("gone").expect("delete");
        assert_eq!(store_level(&store), NORMAL);

        let session = json!({"id": "old", "title": "Old", "messages": []});
        assert_eq!(store.import_sessions(&[session]), 1);
        assert_eq!(store_level(&store), NORMAL);
    }

    /// Nothing is synced unless a commit reaches the journal, so an empty one must grow.
    #[test]
    fn syncing_commits_writes_to_the_journal_and_leaves_no_row() {
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Storage::open(dir.path()).expect("open");
        let conn = store.lock().expect("open");
        let rows = || -> i64 {
            conn.query_row("SELECT COUNT(*) FROM kv", [], |row| row.get(0))
                .expect("count")
        };
        let before = rows();
        conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("checkpoint");
        let journal = dir.path().join("draggy.db-wal");
        assert_eq!(fs::metadata(&journal).expect("journal").len(), 0);

        sync_commits(&conn).expect("sync");

        assert!(fs::metadata(&journal).expect("journal").len() > 0);
        assert_eq!(rows(), before);
    }

    fn assert_whole(dir: &Path, chats: usize, settings: usize) {
        let store = Storage::open(dir).expect("open");
        assert!(store.set_aside().is_none(), "nothing was damaged");
        let stats = store.stats().expect("stats");
        assert_eq!(stats.chats, chats as i64);
        assert_eq!(stats.messages, chats as i64);
        for index in 0..settings {
            assert_eq!(
                store.get_value(&format!("key-{index}")).expect("read"),
                Some(index.to_string())
            );
        }
        let verdict: String = store
            .lock()
            .expect("open")
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .expect("integrity check");
        assert_eq!(verdict, "ok");
    }

    #[test]
    fn a_burst_of_writes_from_several_threads_survives_a_crash_and_a_clean_close() {
        const WRITERS: usize = 4;
        const EACH: usize = 50;
        let dir = tempfile::tempdir().expect("temp dir");
        let store = Storage::open(dir.path()).expect("open");
        std::thread::scope(|scope| {
            for writer in 0..WRITERS {
                let store = &store;
                scope.spawn(move || {
                    for index in (writer * EACH)..((writer + 1) * EACH) {
                        store.save_chat(&chat(&format!("c{index}"))).expect("save");
                        store
                            .set_value(&format!("key-{index}"), &index.to_string())
                            .expect("set");
                    }
                });
            }
        });

        // The files as a killed process leaves them: the last commits are only in the journal.
        let crashed = tempfile::tempdir().expect("temp dir");
        for name in ["draggy.db", "draggy.db-wal"] {
            fs::copy(dir.path().join(name), crashed.path().join(name)).expect("copy");
        }
        assert_whole(crashed.path(), WRITERS * EACH, WRITERS * EACH);

        drop(store);
        assert_whole(dir.path(), WRITERS * EACH, WRITERS * EACH);
    }
}
