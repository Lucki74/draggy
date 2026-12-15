//! Checks a database before it is trusted, and rebuilds one that is damaged. The damaged file is kept aside.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};

use crate::js::{iso_timestamp, now_millis, utf16_prefix};
use crate::{SCHEMA_VERSION, StorageError, migrate, schema};

/// A quick integrity walk, then the three reads that fail on a damaged index or key-value table.
/// Without these every save would fail for good, with nothing shown to the user. False only for damage
/// SQLite reports; a lock or an I/O failure is returned as an error, since it says nothing about the file.
pub(crate) fn is_usable(conn: &Connection) -> Result<bool, StorageError> {
    // quick_check walks the page structure, which a bare SELECT does not, so it sees damage a probe would miss.
    let verdict = conn.query_row("PRAGMA quick_check(1)", [], |row| row.get::<_, String>(0));
    match verdict.map_err(StorageError::from) {
        Ok(verdict) if verdict.eq_ignore_ascii_case("ok") => {}
        Ok(verdict) => {
            tracing::warn!(target: "storage.recover", verdict = %utf16_prefix(&verdict, 200), "quick_check reported a problem");
            return Ok(false);
        }
        Err(error) => return damaged(error),
    }

    let probes = [
        "SELECT value FROM kv WHERE key = 'schema_version'",
        "SELECT COUNT(*) FROM message_search",
        "SELECT COUNT(*) FROM chats",
    ];
    for probe in probes {
        let outcome: rusqlite::Result<Option<()>> =
            conn.query_row(probe, [], |_| Ok(())).optional();
        if let Err(error) = outcome {
            return damaged(error.into());
        }
    }
    Ok(true)
}

fn damaged(error: StorageError) -> Result<bool, StorageError> {
    if !error.is_damage() {
        return Err(error);
    }
    tracing::warn!(target: "storage.recover", error = %error, "database is not usable");
    Ok(false)
}

/// The tables a rescue copies, with the columns it copies. Chats skip the workspace column, which a
/// damaged database may predate, so every rescued chat lands in the default workspace.
const RESCUED: [(&str, &str); 6] = [
    (
        "workspaces",
        "id, name, kind, root_path, permission_mode, settings, created_at, updated_at",
    ),
    ("chats", "id, title, updated_at, is_out_of_context"),
    // TS quirk: attachments keep their old message_row_id, which only matches when no message row was skipped.
    ("messages", "id, chat_id, position, role, payload"),
    (
        "attachments",
        "message_row_id, position, name, type, blob_hash",
    ),
    ("blobs", "hash, bytes"),
    (
        "checkpoints",
        "id, workspace_id, chat_id, path, action, detail, before_hash, after_hash, created_at",
    ),
];

/// Copies what the damaged file still holds into `conn`. Returns the row count across the copied tables.
// TS quirk: the search index is not copied or rebuilt, so rescued chats stay unsearchable until saved again.
pub(crate) fn salvage(conn: &Connection, damaged: &Path) -> usize {
    let path = damaged.to_string_lossy();
    if let Err(error) = conn.execute("ATTACH DATABASE ?1 AS damaged", [path.as_ref()]) {
        tracing::warn!(target: "storage.recover", error = %error, "could not attach the damaged database");
        return 0;
    }

    let mut rescued = 0;
    for (table, columns) in RESCUED {
        let copy = format!(
            "INSERT OR IGNORE INTO {table} ({columns}) SELECT {columns} FROM damaged.{table}"
        );
        let count = conn.execute_batch(&copy).and_then(|()| {
            conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
        });
        match count {
            Ok(total) => rescued += usize::try_from(total).unwrap_or(0),
            Err(error) => {
                tracing::warn!(target: "storage.recover", table, error = %error, "could not rescue a table")
            }
        }
    }

    // A saved step keeps an undone change's id, so new checkpoints count on from the old file's counter.
    let counter = "DELETE FROM main.sqlite_sequence WHERE name = 'checkpoints'
          AND EXISTS (SELECT 1 FROM damaged.sqlite_sequence WHERE name = 'checkpoints');
        INSERT INTO main.sqlite_sequence (name, seq)
          SELECT name, seq FROM damaged.sqlite_sequence WHERE name = 'checkpoints'";
    if let Err(error) = conn.execute_batch(counter) {
        tracing::warn!(target: "storage.recover", error = %error, "could not carry the checkpoint counter");
    }

    if let Err(error) = conn.execute_batch("DETACH DATABASE damaged") {
        tracing::debug!(target: "storage.recover", error = %error, "detach after rescue failed");
    }
    rescued
}

/// Moves the damaged file and its journal aside, starts a fresh database, and copies in what it can rescue.
/// Returns the new connection and where the damaged file now is. The caller must drop its own connection first.
pub(crate) fn rebuild(db_path: &Path) -> Result<(Connection, PathBuf), StorageError> {
    let quarantine = free_quarantine(
        db_path,
        &iso_timestamp(now_millis()).replace([':', '.'], "-"),
    );
    move_aside(db_path, &quarantine)?;
    tracing::warn!(target: "storage.recover", file = %file_name(&quarantine), "quarantined the damaged database");

    let conn = Connection::open(db_path)?;
    conn.execute_batch(schema::SCHEMA)?;
    migrate::ensure_columns(&conn)?;
    let rescued = if quarantine.exists() {
        salvage(&conn, &quarantine)
    } else {
        0
    };
    if let Err(error) = migrate::record_schema_version(&conn, SCHEMA_VERSION) {
        tracing::debug!(target: "storage.recover", error = %error, "fresh database already at the current schema");
    }
    tracing::info!(target: "storage.recover", rescued, "rebuilt the database");
    Ok((conn, quarantine))
}

/// `draggy.db.corrupt-<stamp>`, numbered when that name or its journal is taken, so an earlier one is never replaced.
pub(crate) fn free_quarantine(db_path: &Path, stamp: &str) -> PathBuf {
    let mut name = with_suffix(db_path, &format!(".corrupt-{stamp}"));
    let mut n = 0;
    while ["", "-wal", "-shm"]
        .iter()
        .any(|suffix| with_suffix(&name, suffix).exists())
    {
        n += 1;
        name = with_suffix(db_path, &format!(".corrupt-{stamp}-{n}"));
    }
    name
}

/// Renames the database and its `-wal` and `-shm` together. If one cannot move, those already moved go
/// back and the error is returned: a fresh file beside a stale journal would read the journal's pages.
fn move_aside(db_path: &Path, quarantine: &Path) -> Result<(), StorageError> {
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for suffix in ["", "-wal", "-shm"] {
        let (from, to) = (
            with_suffix(db_path, suffix),
            with_suffix(quarantine, suffix),
        );
        if !from.exists() {
            continue;
        }
        if let Err(error) = fs::rename(&from, &to) {
            for (from, to) in moved.iter().rev() {
                if let Err(undo) = fs::rename(to, from) {
                    tracing::error!(target: "storage.recover", file = %file_name(to), error = %undo, "could not move a set-aside file back");
                }
            }
            tracing::error!(target: "storage.recover", file = %file_name(&from), error = %error, "could not set the damaged database aside; it is left as it is");
            return Err(error.into());
        }
        moved.push((from, to));
    }
    Ok(())
}

/// `path` with `suffix` appended to the file name, keeping the bytes of a non-UTF-8 name intact.
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quarantine_name_never_replaces_an_earlier_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = dir.path().join("draggy.db");
        fs::write(dir.path().join("draggy.db.corrupt-t"), "first").expect("write");
        fs::write(dir.path().join("draggy.db.corrupt-t-1-wal"), "journal").expect("write");

        assert_eq!(
            free_quarantine(&db, "t"),
            dir.path().join("draggy.db.corrupt-t-2")
        );
        assert_eq!(
            free_quarantine(&db, "u"),
            dir.path().join("draggy.db.corrupt-u")
        );
    }
}
