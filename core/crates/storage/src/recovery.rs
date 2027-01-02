//! Checks a database before it is trusted, and rebuilds one that is damaged. The damaged file is kept aside.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, ErrorCode, OptionalExtension};

use crate::js::{iso_timestamp, now_millis, utf16_prefix};
use crate::research_library::LIBRARY_COPIED_KEY;
use crate::{SCHEMA_VERSION, StorageError, chats, draft_files, migrate, queues, research, schema};

/// The page structure of every real table, the search index's inner tables included, and of the schema itself.
/// Naming `sqlite_schema` also checks the free pages, which naming any other table leaves out.
const DAMAGED_TABLE: &str = "WITH checked (name) AS (
      SELECT 'sqlite_schema'
      UNION ALL SELECT name FROM main.sqlite_schema WHERE type = 'table' AND rootpage > 0)
    SELECT quick_check FROM checked, pragma_quick_check(checked.name) WHERE quick_check <> 'ok' LIMIT 1";

/// The same walk over the whole file, which also compares the search index with every message's text.
const DAMAGED_FILE: &str =
    "SELECT quick_check FROM pragma_quick_check WHERE quick_check <> 'ok' LIMIT 1";

/// How much of the file a check covers. The whole file takes several times longer, as FTS5 splits all text again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Depth {
    Tables,
    WholeFile,
}

/// A quick integrity walk, then the reads that fail on a damaged index or key-value table.
/// Without these every save would fail for good, with nothing shown to the user. False only for damage
/// SQLite reports; a lock or an I/O failure is returned as an error, since it says nothing about the file.
pub(crate) fn is_usable(conn: &Connection, depth: Depth) -> Result<bool, StorageError> {
    if !pages_are_sound(conn, depth)? {
        return Ok(false);
    }

    let probes = [
        "SELECT value FROM kv WHERE key = 'schema_version'",
        "SELECT COUNT(*) FROM chats",
    ];
    for probe in probes {
        let outcome: rusqlite::Result<Option<()>> =
            conn.query_row(probe, [], |_| Ok(())).optional();
        if let Err(error) = outcome {
            return damaged(error.into());
        }
    }
    search_index_is_usable(conn)
}

/// The integrity walk alone. False for damage, with other failures returned as in `is_usable`.
pub(crate) fn pages_are_sound(conn: &Connection, depth: Depth) -> Result<bool, StorageError> {
    let check = match depth {
        Depth::Tables => DAMAGED_TABLE,
        Depth::WholeFile => DAMAGED_FILE,
    };
    let verdict = conn
        .query_row(check, [], |row| row.get::<_, String>(0))
        .optional();
    match verdict.map_err(StorageError::from) {
        Ok(None) => Ok(true),
        Ok(Some(verdict)) => {
            tracing::warn!(target: "storage.recover", verdict = %utf16_prefix(&verdict, 200), "quick_check reported a problem");
            Ok(false)
        }
        Err(error) => damaged(error),
    }
}

/// Reads every entry of the search index, whose damage the page checks cannot see and would fail later saves.
fn search_index_is_usable(conn: &Connection) -> Result<bool, StorageError> {
    // Preparing opens the index. One this build cannot open at all is an error, not damage.
    if let Err(error) = conn.prepare("SELECT rowid FROM message_search") {
        return damaged(error.into());
    }
    // The ranked search reads what the term list does not: the term lookup, the totals and one message's row.
    // An index without terms is searched for an empty phrase, since a search for NULL is an error.
    let read = conn.execute_batch(
        "CREATE VIRTUAL TABLE temp.search_terms USING fts5vocab(main, message_search, row);
         SELECT COUNT(*) FROM temp.search_terms;
         SELECT rank, chat_id FROM message_search WHERE message_search MATCH
           '\"' || COALESCE((SELECT term FROM temp.search_terms LIMIT 1), '') || '\"' LIMIT 1;
         DROP TABLE temp.search_terms;",
    );
    match read {
        // An inner table that is gone fails as a plain SQL error, without a damage code.
        Err(error) if error.sqlite_error_code() == Some(ErrorCode::Unknown) => {
            tracing::warn!(target: "storage.recover", error = %error, "the search index is not usable");
            Ok(false)
        }
        Err(error) => damaged(error.into()),
        Ok(()) => Ok(true),
    }
}

/// A database file and the journal files beside it.
const JOURNALED: [&str; 3] = ["", "-wal", "-shm"];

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
    (LIBRARY_COPIED_KEY, "research_runs"),
];

/// Passes over a step that failed because of what the damaged file holds. A full disk or a lock says nothing about
/// the file, so it is returned and the rebuild stops there.
fn pass_over(error: impl Into<StorageError>, table: &str, step: &str) -> Result<(), StorageError> {
    use rusqlite::ErrorCode as Code;
    let error = error.into();
    if let StorageError::Sql(rusqlite::Error::SqliteFailure(failure, _)) = &error
        && matches!(
            failure.code,
            Code::DiskFull
                | Code::SystemIoFailure
                | Code::ReadOnly
                | Code::CannotOpen
                | Code::PermissionDenied
                | Code::DatabaseBusy
                | Code::DatabaseLocked
                | Code::OutOfMemory
        )
    {
        return Err(error);
    }
    tracing::warn!(target: "storage.recover", table, step, error = %error, "a rebuild step was passed over");
    Ok(())
}

/// Copies what the damaged file still holds into `conn`: every table, by the columns both files have, and the id
/// counters. A table that cannot be read is left empty with a warning. Returns the row count across the tables.
fn salvage(conn: &Connection, damaged: &Path) -> Result<usize, StorageError> {
    // A row whose parent was lost would fail its whole table's copy; `settle_orphans` sees to those afterwards.
    conn.execute_batch("PRAGMA foreign_keys = OFF")?;
    let path = damaged.to_string_lossy();
    if let Err(error) = conn.execute("ATTACH DATABASE ?1 AS damaged", [path.as_ref()]) {
        pass_over(error, "", "attach")?;
        return Ok(0);
    }
    // Research, queue and draft tables are made on first use, so only a file that had them gets them back.
    for (table, schema) in [
        ("research_runs", research::RESEARCH_SCHEMA),
        ("chat_queues", queues::QUEUE_SCHEMA),
        ("draft_files", draft_files::DRAFT_SCHEMA),
    ] {
        let made = had(conn, table).and_then(|had| match had {
            true => conn.execute_batch(schema),
            false => Ok(()),
        });
        if let Err(error) = made {
            pass_over(error, table, "prepare")?;
        }
    }

    let mut rescued = 0;
    let mut copied = HashSet::new();
    for table in copied_tables(conn)? {
        match copy_table(conn, &table) {
            Ok((total, whole)) => {
                rescued += total;
                // Part of the settings can lack a pass marker, so only whole settings say which passes ran. Runs that
                // did not all come back are copied from library.db again, or they would pass for deleted ones there.
                if whole || (total > 0 && table != "kv" && table != "research_runs") {
                    copied.insert(table);
                }
            }
            Err(error) => pass_over(error, &table, "copy")?,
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
            pass_over(error, "kv", key)?;
        }
    }
    // A chat whose project was lost goes to the default workspace, which adopts every chat that names none.
    let homeless = "UPDATE main.chats SET workspace_id = NULL
          WHERE workspace_id NOT IN (SELECT id FROM main.workspaces)";
    conn.execute_batch(homeless)?;
    settle_orphans(conn)?;
    // Saved chats and other tables name rows by id, so new rows count on from the old file's counters.
    let counters = "DELETE FROM main.sqlite_sequence WHERE name IN (SELECT name FROM damaged.sqlite_sequence);
        INSERT INTO main.sqlite_sequence (name, seq) SELECT name, MAX(seq) FROM damaged.sqlite_sequence
          WHERE name IN (SELECT name FROM main.sqlite_master WHERE type = 'table') GROUP BY name";
    if let Err(error) = conn.execute_batch(counters) {
        pass_over(error, "sqlite_sequence", "counters")?;
    }
    if let Err(error) = chats::reindex(conn) {
        pass_over(error, "message_search", "index")?;
    }

    if let Err(error) = conn.execute_batch("DETACH DATABASE damaged") {
        tracing::debug!(target: "storage.recover", error = %error, "detach after rescue failed");
    }
    Ok(rescued)
}

/// Gives messages whose chat was lost a chat again, named after their first words, and drops any other row that
/// points at one that did not come back.
fn settle_orphans(conn: &Connection) -> Result<(), StorageError> {
    conn.execute(
        "INSERT INTO main.chats (id, title, updated_at)
           SELECT m.chat_id,
             COALESCE((SELECT NULLIF(TRIM(SUBSTR(json_extract(f.payload, '$.content'), 1, 60)), '')
               FROM main.messages f WHERE f.chat_id = m.chat_id AND f.role = 'user' AND json_valid(f.payload)
               ORDER BY f.position LIMIT 1), 'Recovered chat'), ?1
           FROM main.messages m WHERE m.chat_id NOT IN (SELECT id FROM main.chats) GROUP BY m.chat_id",
        [now_millis()],
    )?;
    conn.execute_batch(
        "DELETE FROM main.attachments WHERE message_row_id NOT IN (SELECT row_id FROM main.messages)",
    )?;
    if table_exists(conn, "main", "research_runs")? {
        conn.execute_batch(
            "UPDATE main.research_sources SET snapshot_hash = NULL
               WHERE snapshot_hash NOT IN (SELECT hash FROM main.research_snapshots);
             UPDATE main.research_events SET snapshot_hash = NULL
               WHERE snapshot_hash NOT IN (SELECT hash FROM main.research_snapshots);
             DELETE FROM main.research_sources WHERE run_id NOT IN (SELECT id FROM main.research_runs);
             DELETE FROM main.research_notes WHERE run_id NOT IN (SELECT id FROM main.research_runs);
             DELETE FROM main.research_events WHERE run_id NOT IN (SELECT id FROM main.research_runs);",
        )?;
    }
    Ok(())
}

fn had(conn: &Connection, table: &str) -> rusqlite::Result<bool> {
    table_exists(conn, "damaged", table)
}

fn table_exists(conn: &Connection, schema: &str, table: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        &format!(
            "SELECT EXISTS (SELECT 1 FROM {schema}.sqlite_master WHERE type = 'table' AND name = ?1)"
        ),
        [table],
        |row| row.get(0),
    )
}

/// The fresh file's tables in the order they were made, so a parent is filled before rows that point at it.
/// SQLite's own tables and a search index's inner tables are left out; the message index is rebuilt instead.
fn copied_tables(conn: &Connection) -> rusqlite::Result<Vec<String>> {
    conn.prepare(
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
        })
}

/// The most copies tried in one damaged table, so a file that is mostly unreadable ends too.
const SALVAGE_TRIES: usize = 100_000;

/// Copies a damaged table by row number, halving a stretch that fails until only its unreadable rows are left out.
/// Each copy is its own transaction: one failed read inside a longer one makes every later write in it fail.
fn copy_readable_rows(conn: &Connection, table: &str, copy: &str) -> Result<(), StorageError> {
    let read = |sql: &str| {
        conn.query_row(sql, [], |row| row.get::<_, Option<i64>>(0))
            .ok()
            .flatten()
    };
    let first = read(&format!("SELECT MIN(rowid) FROM damaged.\"{table}\"")).unwrap_or(0);
    let last = read(&format!("SELECT MAX(rowid) FROM damaged.\"{table}\""))
        .or_else(|| {
            read(&format!(
                "SELECT MAX(seq) FROM damaged.sqlite_sequence WHERE name = '{table}'"
            ))
        })
        .unwrap_or(i64::from(u32::MAX));
    let mut copying = conn.prepare(&format!("{copy} AND rowid BETWEEN ?1 AND ?2"))?;
    // A range reads one row past its end, so a single row is asked for by itself.
    let mut copying_one = conn.prepare(&format!("{copy} AND rowid = ?1"))?;
    let mut stretches = vec![(first, last)];
    let mut skipped = 0_u64;
    for _ in 0..SALVAGE_TRIES {
        let Some((from, to)) = stretches.pop() else {
            break;
        };
        let copied = if from == to {
            copying_one.execute([from])
        } else {
            copying.execute([from, to])
        };
        match copied.map_err(StorageError::from) {
            Ok(_) => {}
            Err(error) if !error.is_damage() => return Err(error),
            Err(_) if from >= to => skipped += 1,
            Err(_) => {
                let middle = from + (to - from) / 2;
                stretches.push((middle + 1, to));
                stretches.push((from, middle));
            }
        }
    }
    tracing::warn!(target: "storage.recover", table, skipped, untried = stretches.len(), "copied the rows that can still be read");
    Ok(())
}

/// Copies the columns both files have. Returns the rows the table holds after the copy, and whether none were left out.
fn copy_table(conn: &Connection, table: &str) -> Result<(usize, bool), StorageError> {
    let columns = |schema: &str| -> rusqlite::Result<Vec<String>> {
        let mut statement = conn.prepare(&format!(
            "SELECT name FROM pragma_table_info('{table}', '{schema}')"
        ))?;
        statement.query_map([], |row| row.get(0))?.collect()
    };
    let old = columns("damaged")?;
    if old.is_empty() {
        return Ok((0, true));
    }
    let shared = columns("main")?
        .into_iter()
        .filter(|column| old.contains(column))
        .map(|column| format!("\"{column}\""))
        .collect::<Vec<_>>()
        .join(", ");
    let skipped = if table == "kv" {
        let keys = PASS_MARKERS.map(|(key, _)| key);
        format!("key NOT IN ('{}')", keys.join("', '"))
    } else {
        "1".to_owned()
    };
    // NOT INDEXED reads the rows themselves, so a damaged index costs none of them.
    let copy = format!(
        "INSERT OR IGNORE INTO main.\"{table}\" ({shared}) SELECT {shared} FROM damaged.\"{table}\" NOT INDEXED WHERE {skipped}"
    );
    let whole = match conn.execute(&copy, []).map_err(StorageError::from) {
        Ok(_) => true,
        Err(error) if error.is_damage() => {
            tracing::warn!(target: "storage.recover", table, error = %error, "part of a table cannot be read");
            copy_readable_rows(conn, table, &copy)?;
            false
        }
        Err(error) => return Err(error),
    };
    let total: i64 = conn.query_row(
        &format!("SELECT COUNT(*) FROM main.\"{table}\""),
        [],
        |row| row.get(0),
    )?;
    Ok((usize::try_from(total).unwrap_or(0), whole))
}

/// Builds a fresh database beside the damaged one, fills it with what can be rescued, and only then moves the damaged
/// file aside and the new one into its place, so stopping part way loses nothing. On an error the damaged file is left
/// where it is. Returns the new connection and where the damaged file now is. The caller drops its connection first.
pub(crate) fn rebuild(db_path: &Path) -> Result<(Connection, PathBuf), StorageError> {
    let unfinished = with_suffix(db_path, UNFINISHED);
    let finished = with_suffix(db_path, FINISHED);
    remove_database(&unfinished)?;
    remove_database(&finished)?;
    let rescued = match build(&unfinished, db_path) {
        Ok(rescued) => rescued,
        Err(error) => {
            tracing::error!(target: "storage.recover", error = %error, "the rebuild stopped; the damaged database is left as it is");
            if let Err(left) = remove_database(&unfinished) {
                tracing::warn!(target: "storage.recover", error = %left, "could not remove the unfinished database");
            }
            return Err(error);
        }
    };
    move_database(&unfinished, &finished)?;

    let quarantine = free_quarantine(
        db_path,
        &iso_timestamp(now_millis()).replace([':', '.'], "-"),
    );
    move_database(db_path, &quarantine)?;
    tracing::warn!(target: "storage.recover", file = %file_name(&quarantine), "quarantined the damaged database");
    if let Err(error) = move_database(&finished, db_path) {
        move_database(&quarantine, db_path)?;
        return Err(error);
    }

    let conn = Connection::open(db_path)?;
    conn.execute_batch(schema::SCHEMA)?;
    tracing::info!(target: "storage.recover", rescued, "rebuilt the database");
    Ok((conn, quarantine))
}

/// A rebuild still being filled, and one that only has to be moved into place.
const UNFINISHED: &str = ".rebuilding";
const FINISHED: &str = ".rebuilt";

/// Moves a finished rebuild into place when Draggy stopped between setting the damaged file aside and doing so.
/// Returns where the damaged file is, or None when there was nothing to finish.
pub(crate) fn finish(db_path: &Path) -> Result<Option<PathBuf>, StorageError> {
    let finished = with_suffix(db_path, FINISHED);
    if db_path.exists() || !finished.exists() {
        return Ok(None);
    }
    let prefix = format!("{}.corrupt-", file_name(db_path));
    let folder = db_path.parent().unwrap_or(Path::new("."));
    let kept = fs::read_dir(folder)?
        .filter_map(|entry| Some(entry.ok()?.path()))
        .filter(|path| {
            let name = file_name(path);
            name.starts_with(&prefix) && !name.ends_with("-wal") && !name.ends_with("-shm")
        })
        .max_by_key(|path| file_name(path));
    // The stop can fall between the damaged file and its journal, which must not be read into the new one.
    let journal = |path: &Path| {
        JOURNALED[1..]
            .iter()
            .any(|suffix| with_suffix(path, suffix).exists())
    };
    if journal(db_path) {
        let aside = match &kept {
            Some(kept) if !journal(kept) => kept.clone(),
            _ => free_quarantine(db_path, "journal"),
        };
        move_database(db_path, &aside)?;
    }
    move_database(&finished, db_path)?;
    tracing::warn!(target: "storage.recover", "moved a finished rebuild into place");
    Ok(kept)
}

/// Makes a database at `fresh` and fills it from the damaged one. It is closed again, so its journal is written in.
fn build(fresh: &Path, damaged: &Path) -> Result<usize, StorageError> {
    let conn = Connection::open(fresh)?;
    conn.execute_batch(schema::SCHEMA)?;
    migrate::ensure_columns(&conn)?;
    let rescued = if damaged.exists() {
        salvage(&conn, damaged)?
    } else {
        0
    };
    if let Err(error) = migrate::record_schema_version(&conn, SCHEMA_VERSION) {
        pass_over(error, "kv", "schema version")?;
    }
    conn.close().map_err(|(_, error)| error)?;
    Ok(rescued)
}

fn remove_database(path: &Path) -> Result<(), StorageError> {
    for suffix in JOURNALED {
        match fs::remove_file(with_suffix(path, suffix)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

/// `draggy.db.corrupt-<stamp>`, numbered when that name or its journal is taken, so an earlier one is never replaced.
pub(crate) fn free_quarantine(db_path: &Path, stamp: &str) -> PathBuf {
    let mut name = with_suffix(db_path, &format!(".corrupt-{stamp}"));
    let mut n = 0;
    while JOURNALED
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
fn move_database(old: &Path, new: &Path) -> Result<(), StorageError> {
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new();
    for suffix in JOURNALED {
        let (from, to) = (with_suffix(old, suffix), with_suffix(new, suffix));
        if !from.exists() {
            continue;
        }
        if let Err(error) = fs::rename(&from, &to) {
            for (from, to) in moved.iter().rev() {
                if let Err(undo) = fs::rename(to, from) {
                    tracing::error!(target: "storage.recover", file = %file_name(to), error = %undo, "could not move a file back");
                }
            }
            tracing::error!(target: "storage.recover", file = %file_name(&from), error = %error, "could not move a database; it is left as it is");
            return Err(error.into());
        }
        moved.push((from, to));
    }
    Ok(())
}

/// `path` with `suffix` appended to the file name, keeping the bytes of a non-UTF-8 name intact.
pub(crate) fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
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

    #[test]
    fn a_journal_left_behind_goes_with_its_damaged_file() {
        let dir = tempfile::tempdir().expect("temp dir");
        let at = |name: &str| dir.path().join(name);
        fs::write(at("draggy.db.corrupt-t"), "damaged").expect("write");
        fs::write(at("draggy.db-wal"), "old journal").expect("write");
        fs::write(at("draggy.db.rebuilt"), "rebuilt").expect("write");

        let kept = finish(&at("draggy.db")).expect("finish");

        assert_eq!(kept, Some(at("draggy.db.corrupt-t")));
        assert_eq!(fs::read(at("draggy.db")).expect("read"), b"rebuilt");
        assert!(!at("draggy.db-wal").exists());
        assert_eq!(
            fs::read(at("draggy.db.corrupt-t-wal")).expect("read"),
            b"old journal"
        );
    }

    #[test]
    fn a_full_disk_or_a_lock_stops_the_rebuild_and_damage_does_not() {
        use rusqlite::ffi;
        let failed = |code| rusqlite::Error::SqliteFailure(ffi::Error::new(code), None);
        for code in [
            ffi::SQLITE_FULL,
            ffi::SQLITE_BUSY,
            ffi::SQLITE_IOERR,
            ffi::SQLITE_CANTOPEN,
        ] {
            assert!(pass_over(failed(code), "chats", "copy").is_err(), "{code}");
        }
        for code in [
            ffi::SQLITE_CORRUPT,
            ffi::SQLITE_CONSTRAINT,
            ffi::SQLITE_ERROR,
        ] {
            assert!(pass_over(failed(code), "chats", "copy").is_ok(), "{code}");
        }
    }

    #[test]
    fn a_rebuild_that_fails_leaves_the_file_as_it_was() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db = dir.path().join("draggy.db");
        // A folder cannot be opened as a database, which says nothing about what it holds.
        fs::create_dir(&db).expect("folder");
        fs::write(db.join("kept.txt"), "kept").expect("write");

        assert!(rebuild(&db).is_err());

        assert_eq!(fs::read(db.join("kept.txt")).expect("read"), b"kept");
        let left: Vec<_> = fs::read_dir(dir.path()).expect("list").collect();
        assert_eq!(left.len(), 1, "{left:?}");
    }
}
