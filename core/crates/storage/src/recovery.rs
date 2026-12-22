//! Checks a database before it is trusted, and rebuilds one that is damaged. The damaged file is kept aside.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension};

use crate::js::{iso_timestamp, now_millis, utf16_prefix};
use crate::{SCHEMA_VERSION, StorageError, chats, migrate, queues, research, schema};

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

/// Settings keys that record a one-off pass, with the table it fills. Each is kept only when that table came back,
/// so the pass runs again when it did not. The library copy skips runs already present, so only their table counts.
/// If the settings table itself was lost, a table that came back marks its pass as done, or it would fill it twice.
const PASS_MARKERS: [(&str, &str); 2] = [
    ("metrics_backfilled", "metrics"),
    ("research_library_migrated_v1", "research_runs"),
];

/// Copies what the damaged file still holds into `conn`: every table, by the columns both files have, and the id
/// counters. A table that cannot be read is left empty with a warning. Returns the row count across the tables.
pub(crate) fn salvage(conn: &Connection, damaged: &Path) -> usize {
    let path = damaged.to_string_lossy();
    if let Err(error) = conn.execute("ATTACH DATABASE ?1 AS damaged", [path.as_ref()]) {
        tracing::warn!(target: "storage.recover", error = %error, "could not attach the damaged database");
        return 0;
    }
    // Research and queue tables are made on first use, so only a file that had them gets them back.
    for (table, schema) in [
        ("research_runs", research::RESEARCH_SCHEMA),
        ("chat_queues", queues::QUEUE_SCHEMA),
    ] {
        let made = had(conn, table).and_then(|had| match had {
            true => conn.execute_batch(schema),
            false => Ok(()),
        });
        if let Err(error) = made {
            tracing::warn!(target: "storage.recover", table, error = %error, "could not prepare a table");
        }
    }

    let mut rescued = 0;
    let mut copied = HashSet::new();
    for table in copied_tables(conn) {
        match copy_table(conn, &table) {
            Ok(total) => {
                rescued += total;
                copied.insert(table);
            }
            Err(error) => {
                tracing::warn!(target: "storage.recover", table, error = %error, "could not rescue a table")
            }
        }
    }
    for (key, table) in PASS_MARKERS {
        // A table the old file never had held nothing that could be lost.
        let had = had(conn, table).unwrap_or(true);
        if had && !copied.contains(table) {
            continue;
        }
        let kept = if copied.contains("kv") {
            conn.execute(
                "INSERT OR IGNORE INTO main.kv (key, value) SELECT key, value FROM damaged.kv WHERE key = ?1",
                [key],
            )
        } else if had {
            conn.execute(
                "INSERT OR IGNORE INTO main.kv (key, value) VALUES (?1, 'done')",
                [key],
            )
        } else {
            continue;
        };
        if let Err(error) = kept {
            tracing::warn!(target: "storage.recover", key, error = %error, "could not rescue a setting");
        }
    }
    // A chat whose project was lost goes to the default workspace, which adopts every chat that names none.
    let homeless = "UPDATE main.chats SET workspace_id = NULL
          WHERE workspace_id NOT IN (SELECT id FROM main.workspaces)";
    if let Err(error) = conn.execute_batch(homeless) {
        tracing::warn!(target: "storage.recover", error = %error, "could not move chats out of a lost project");
    }
    // Saved chats and other tables name rows by id, so new rows count on from the old file's counters.
    let counters = "DELETE FROM main.sqlite_sequence WHERE name IN (SELECT name FROM damaged.sqlite_sequence);
        INSERT INTO main.sqlite_sequence (name, seq) SELECT name, MAX(seq) FROM damaged.sqlite_sequence
          WHERE name IN (SELECT name FROM main.sqlite_master WHERE type = 'table') GROUP BY name";
    if let Err(error) = conn.execute_batch(counters) {
        tracing::warn!(target: "storage.recover", error = %error, "could not carry the id counters");
    }
    if let Err(error) = chats::reindex(conn) {
        tracing::warn!(target: "storage.recover", error = %error, "could not rebuild the search index");
    }

    if let Err(error) = conn.execute_batch("DETACH DATABASE damaged") {
        tracing::debug!(target: "storage.recover", error = %error, "detach after rescue failed");
    }
    rescued
}

fn had(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM damaged.sqlite_master WHERE type = 'table' AND name = ?1)",
        [table],
        |row| row.get(0),
    )
}

/// The fresh file's tables in the order they were made, so a parent is filled before rows that point at it.
/// SQLite's own tables and a search index's inner tables are left out; the message index is rebuilt instead.
fn copied_tables(conn: &Connection) -> Vec<String> {
    let listed = conn
        .prepare(
            "SELECT name FROM main.sqlite_master t WHERE type = 'table'
               AND name NOT LIKE 'sqlite\\_%' ESCAPE '\\' AND name <> 'message_search'
               AND NOT EXISTS (SELECT 1 FROM main.sqlite_master v WHERE v.type = 'table'
                 AND v.sql LIKE 'CREATE VIRTUAL TABLE%' AND t.name LIKE v.name || '\\_%' ESCAPE '\\')
             ORDER BY rowid",
        )
        .and_then(|mut statement| {
            statement
                .query_map([], |row| row.get(0))?
                .collect::<rusqlite::Result<Vec<String>>>()
        });
    listed.unwrap_or_else(|error| {
        tracing::warn!(target: "storage.recover", error = %error, "could not list the tables");
        Vec::new()
    })
}

/// Copies the columns both files have. Returns the rows the table holds after the copy.
fn copy_table(conn: &Connection, table: &str) -> rusqlite::Result<usize> {
    let columns = |schema: &str| -> rusqlite::Result<Vec<String>> {
        let mut statement = conn.prepare(&format!(
            "SELECT name FROM pragma_table_info('{table}', '{schema}')"
        ))?;
        statement.query_map([], |row| row.get(0))?.collect()
    };
    let old = columns("damaged")?;
    if old.is_empty() {
        return Ok(0);
    }
    let shared = columns("main")?
        .into_iter()
        .filter(|column| old.contains(column))
        .map(|column| format!("\"{column}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let skipped = if table == "kv" {
        let keys = PASS_MARKERS.map(|(key, _)| key);
        format!(" WHERE key NOT IN ('{}')", keys.join("', '"))
    } else {
        String::new()
    };
    conn.execute_batch(&format!(
        "INSERT OR IGNORE INTO main.\"{table}\" ({shared}) SELECT {shared} FROM damaged.\"{table}\"{skipped}"
    ))?;
    conn.query_row(
        &format!("SELECT COUNT(*) FROM main.\"{table}\""),
        [],
        |row| row.get::<_, i64>(0),
    )
    .map(|total| usize::try_from(total).unwrap_or(0))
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
