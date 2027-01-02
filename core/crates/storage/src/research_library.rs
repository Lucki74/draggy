//! Keeps the old copy of the research in library.db in step with deletes. Electron-era builds wrote it there, beside
//! the document index, and it stays as the copy a lost draggy.db is filled from again.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::research::table_exists;
use crate::research_deletes::{BATCH, PAUSE};
use crate::{Storage, StorageError};

/// Set once the runs of library.db were copied, to the time of the copy.
pub const LIBRARY_COPIED_KEY: &str = "research_library_migrated_v1";

/// How long to wait while the document index is being written, before leaving the rest to the next sweep.
const BUSY: Duration = Duration::from_secs(2);

impl Storage {
    /// Removes from library.db the runs that were copied from it and are gone here since, returning how many. Doing
    /// it again is harmless, so a sweep that stopped part-way is finished by the next one.
    pub fn drop_deleted_library_research(&self, user_data: &Path) -> Result<usize, StorageError> {
        // Read before the ids: once it is set, every run of library.db has been copied. A rebuild that lost runs
        // drops it, and one that lost the settings leaves no time.
        let copied_ms = self
            .get_value(LIBRARY_COPIED_KEY)?
            .and_then(|time| time.parse::<i64>().ok());
        let (Some(copied_ms), Some(here)) = (copied_ms, self.research_run_ids()?) else {
            return Ok(0);
        };
        let path = user_data.join("library.db");
        if !path.exists() {
            return Ok(0);
        }
        let mut conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(BUSY)?;
        crate::scrub::overwrite_deleted(&conn, true)?;
        if !table_exists(&conn, "research_runs")? {
            return Ok(0);
        }
        let deleted = deleted_runs(&conn, copied_ms, &here)?;
        for batch in deleted.chunks(BATCH) {
            // Lets the document index write in between.
            std::thread::sleep(PAUSE);
            drop_batch(&mut conn, batch)?;
        }
        Ok(deleted.len())
    }

    /// The ids of all saved runs, or None when there is no table to read them from.
    fn research_run_ids(&self) -> Result<Option<HashSet<String>>, StorageError> {
        let conn = self.lock()?;
        if !table_exists(&conn, "research_runs")? {
            return Ok(None);
        }
        let mut statement = conn.prepare("SELECT id FROM research_runs")?;
        let ids = statement.query_map([], |row| row.get(0))?;
        Ok(Some(ids.collect::<rusqlite::Result<_>>()?))
    }
}

struct Deleted {
    id: String,
    search_rows: Vec<i64>,
}

/// The runs copied from here that are not among `here`. One the old app started or finished after the copy was never
/// copied as it is now, so it is left alone.
fn deleted_runs(
    conn: &Connection,
    copied_ms: i64,
    here: &HashSet<String>,
) -> Result<Vec<Deleted>, StorageError> {
    let mut runs = conn.prepare(
        "SELECT id FROM research_runs WHERE started_at < ?1 AND COALESCE(ended_at, 0) < ?1",
    )?;
    let ids = runs.query_map([copied_ms], |row| row.get::<_, String>(0))?;
    let mut deleted = Vec::new();
    for id in ids {
        let id = id?;
        if !here.contains(&id) {
            deleted.push(Deleted {
                id,
                search_rows: Vec::new(),
            });
        }
    }
    if deleted.is_empty() || !table_exists(conn, "research_search")? {
        return Ok(deleted);
    }
    let places: HashMap<String, usize> = deleted
        .iter()
        .enumerate()
        .map(|(place, run)| (run.id.clone(), place))
        .collect();
    // Finding them reads the whole table, so it is done before anything is locked.
    let mut search = conn.prepare("SELECT rowid, run_id FROM research_search")?;
    let mut rows = search.query([])?;
    while let Some(row) = rows.next()? {
        if let Some(place) = places.get(&row.get::<_, String>(1)?) {
            deleted[*place].search_rows.push(row.get(0)?);
        }
    }
    Ok(deleted)
}

fn drop_batch(conn: &mut Connection, batch: &[Deleted]) -> Result<(), StorageError> {
    let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for run in batch {
        for row in &run.search_rows {
            tx.prepare_cached("DELETE FROM research_search WHERE rowid = ?1")?
                .execute([row])?;
        }
        for sql in [
            "DELETE FROM research_notes WHERE run_id = ?1",
            "DELETE FROM research_sources WHERE run_id = ?1",
            "DELETE FROM research_runs WHERE id = ?1",
        ] {
            tx.prepare_cached(sql)?.execute([&run.id])?;
        }
    }
    tx.execute(
        "DELETE FROM research_snapshots WHERE hash NOT IN
           (SELECT snapshot_hash FROM research_sources WHERE snapshot_hash IS NOT NULL)",
        [],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::RunSave;

    const COPIED: i64 = 1_000;

    /// The tables Electron-era builds made, with the document index beside them.
    const LIBRARY: &str = "
      PRAGMA journal_mode = WAL;
      CREATE TABLE library_chunks (id INTEGER PRIMARY KEY, text TEXT NOT NULL);
      CREATE VIRTUAL TABLE library_search USING fts5(text, chunk_id UNINDEXED, source_id UNINDEXED);
      INSERT INTO library_chunks VALUES (1, 'a document');
      INSERT INTO library_search VALUES ('a document', 1, 1);
      CREATE TABLE research_runs (id TEXT PRIMARY KEY, workspace_id TEXT, chat_id TEXT, question TEXT NOT NULL,
        depth TEXT NOT NULL, status TEXT NOT NULL, plan_json TEXT NOT NULL, started_at INTEGER NOT NULL,
        ended_at INTEGER, budget_used REAL NOT NULL DEFAULT 0, hosts_json TEXT NOT NULL DEFAULT '[]', report_ref TEXT);
      CREATE TABLE research_snapshots (hash TEXT PRIMARY KEY, markdown TEXT NOT NULL,
        metadata_json TEXT NOT NULL DEFAULT '{}');
      CREATE TABLE research_sources (id TEXT NOT NULL, run_id TEXT NOT NULL REFERENCES research_runs(id),
        url TEXT NOT NULL, canonical_url TEXT NOT NULL, title TEXT NOT NULL DEFAULT '', site TEXT, author TEXT,
        published TEXT, fetched_at INTEGER, status TEXT NOT NULL, snapshot_hash TEXT REFERENCES research_snapshots(hash),
        PRIMARY KEY (run_id, id));
      CREATE TABLE research_notes (id TEXT NOT NULL, run_id TEXT NOT NULL REFERENCES research_runs(id),
        sub_question INTEGER NOT NULL, claim TEXT NOT NULL, quote TEXT NOT NULL, source_id TEXT NOT NULL,
        confidence TEXT NOT NULL, verified INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (run_id, id));
      CREATE VIRTUAL TABLE research_search USING fts5(text, run_id UNINDEXED, kind UNINDEXED, ref UNINDEXED);
      INSERT INTO research_snapshots (hash, markdown) VALUES ('shared', 'a page two runs read');";

    /// A library.db with these runs, each with a page of its own and one they all share.
    fn library(dir: &Path, runs: &[(&str, i64, Option<i64>)]) -> Connection {
        let conn = Connection::open(dir.join("library.db")).expect("library");
        conn.execute_batch(LIBRARY).expect("tables");
        for (id, started, ended) in runs {
            conn.execute(
                "INSERT INTO research_runs (id, question, depth, status, plan_json, started_at, ended_at)
                 VALUES (?1, 'why', 'deep', 'done', '{}', ?2, ?3)",
                rusqlite::params![id, started, ended],
            )
            .expect("run");
            for sql in [
                "INSERT INTO research_snapshots (hash, markdown) VALUES ('page-' || ?1, 'a page')",
                "INSERT INTO research_sources (id, run_id, url, canonical_url, status, snapshot_hash)
                   VALUES ('s1', ?1, 'u', 'u', 'read', 'page-' || ?1), ('s2', ?1, 'v', 'v', 'read', 'shared')",
                "INSERT INTO research_notes (id, run_id, sub_question, claim, quote, source_id, confidence)
                   VALUES ('n1', ?1, 1, 'c', 'q', 's1', 'confirmed')",
                "INSERT INTO research_search (text, run_id, kind, ref) VALUES ('why', ?1, 'run', ?1), ('a page', ?1, 'source', 's1')",
            ] {
                conn.execute(sql, [id]).expect("rows");
            }
        }
        conn
    }

    /// Every run, page, source, note and search row left, by the run or page it belongs to.
    fn left(library: &Connection) -> Vec<String> {
        library
            .prepare(
                "SELECT id FROM research_runs UNION ALL SELECT hash FROM research_snapshots
                 UNION ALL SELECT 'source ' || run_id FROM research_sources
                 UNION ALL SELECT 'note ' || run_id FROM research_notes
                 UNION ALL SELECT 'search ' || run_id FROM research_search ORDER BY 1",
            )
            .expect("prepare")
            .query_map([], |row| row.get(0))
            .expect("read")
            .collect::<rusqlite::Result<_>>()
            .expect("rows")
    }

    fn runs(library: &Connection) -> Vec<String> {
        left(library)
            .into_iter()
            .filter(|row| row.starts_with("run-"))
            .collect()
    }

    /// A draggy.db that copied the library at `COPIED` and still has these runs.
    fn draggy(dir: &Path, runs: &[&str]) -> Storage {
        let storage = Storage::open(dir).expect("open");
        for id in runs {
            storage
                .save_research_run(&RunSave {
                    id: (*id).into(),
                    question: "why".into(),
                    depth: "deep".into(),
                    status: "done".into(),
                    plan_json: "{}".into(),
                    hosts_json: "[]".into(),
                    ..RunSave::default()
                })
                .expect("save");
        }
        storage
            .set_value(LIBRARY_COPIED_KEY, &COPIED.to_string())
            .expect("flag");
        storage
    }

    #[test]
    fn a_deleted_run_goes_with_all_it_had_and_nothing_else_does() {
        let dir = tempfile::tempdir().expect("temp dir");
        let library = library(dir.path(), &[("run-a", 5, Some(9)), ("run-b", 6, None)]);
        let storage = draggy(dir.path(), &["run-b"]);
        let dropped = storage.drop_deleted_library_research(dir.path());
        assert_eq!(dropped.expect("drops"), 1);
        assert_eq!(
            left(&library),
            [
                "note run-b",
                "page-run-b",
                "run-b",
                "search run-b",
                "search run-b",
                "shared",
                "source run-b",
                "source run-b"
            ]
        );
        let documents =
            "SELECT (SELECT COUNT(*) FROM library_chunks) + (SELECT COUNT(*) FROM library_search)";
        let documents: i64 = library
            .query_row(documents, [], |row| row.get(0))
            .expect("count");
        assert_eq!(documents, 2, "the document index stays");
        library
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("folds the journal in");
        let bytes = std::fs::read(dir.path().join("library.db")).expect("reads");
        let holds = |text: &[u8]| bytes.windows(text.len()).any(|at| at == text);
        assert!(holds(b"page-run-b"));
        assert!(!holds(b"page-run-a"), "its text is overwritten");
        let again = storage.drop_deleted_library_research(dir.path());
        assert_eq!(again.expect("runs again"), 0);
    }

    #[test]
    fn a_run_the_old_app_made_or_finished_after_the_copy_stays() {
        let dir = tempfile::tempdir().expect("temp dir");
        let library = library(
            dir.path(),
            &[
                ("run-copied", 5, Some(9)),
                ("run-finished-later", 5, Some(COPIED + 1)),
                ("run-later", COPIED + 1, None),
            ],
        );
        let storage = draggy(dir.path(), &["run-other"]);
        storage
            .drop_deleted_library_research(dir.path())
            .expect("drops");
        assert_eq!(runs(&library), ["run-finished-later", "run-later"]);
    }

    #[test]
    fn nothing_goes_while_the_copy_is_not_known_to_be_whole() {
        let dir = tempfile::tempdir().expect("temp dir");
        let library = library(dir.path(), &[("run-a", 5, Some(9))]);
        let storage = draggy(dir.path(), &["run-other"]);
        // "done" is what a rebuild that lost the settings writes.
        for flag in [None, Some("done")] {
            Connection::open(dir.path().join("draggy.db"))
                .and_then(|conn| {
                    conn.execute("DELETE FROM kv WHERE key = ?1", [LIBRARY_COPIED_KEY])
                })
                .expect("no flag");
            if let Some(value) = flag {
                storage.set_value(LIBRARY_COPIED_KEY, value).expect("flag");
            }
            let dropped = storage.drop_deleted_library_research(dir.path());
            assert_eq!(dropped.expect("leaves it"), 0, "{flag:?}");
        }
        assert_eq!(runs(&library), ["run-a"]);
    }

    #[test]
    fn nothing_goes_when_the_ids_cannot_be_read() {
        let dir = tempfile::tempdir().expect("temp dir");
        let library = library(dir.path(), &[("run-a", 5, Some(9))]);
        let storage = draggy(dir.path(), &[]);
        let dropped = storage.drop_deleted_library_research(dir.path());
        assert_eq!(dropped.expect("no table to read"), 0);
        Connection::open(dir.path().join("draggy.db"))
            .and_then(|conn| conn.execute_batch("CREATE TABLE research_runs (other TEXT)"))
            .expect("a table without ids");
        assert!(storage.drop_deleted_library_research(dir.path()).is_err());
        assert_eq!(runs(&library), ["run-a"]);
    }

    #[test]
    fn a_busy_document_index_leaves_it_to_the_next_sweep() {
        let dir = tempfile::tempdir().expect("temp dir");
        let library = library(dir.path(), &[("run-a", 5, Some(9))]);
        let storage = draggy(dir.path(), &["run-other"]);
        library.execute_batch("BEGIN IMMEDIATE").expect("indexing");
        assert!(storage.drop_deleted_library_research(dir.path()).is_err());
        library.execute_batch("COMMIT").expect("indexed");
        assert_eq!(runs(&library), ["run-a"]);
        let dropped = storage.drop_deleted_library_research(dir.path());
        assert_eq!(dropped.expect("drops"), 1);
        assert!(runs(&library).is_empty());
    }

    #[test]
    fn a_sweep_that_stopped_part_way_is_finished_by_the_next() {
        let dir = tempfile::tempdir().expect("temp dir");
        let ids: Vec<String> = (0..=BATCH).map(|n| format!("run-{n}")).collect();
        let all: Vec<_> = ids.iter().map(|id| (id.as_str(), 5, Some(9))).collect();
        let library = library(dir.path(), &all);
        let storage = draggy(dir.path(), &["run-other"]);
        let last = ids.last().expect("a run");
        library
            .execute_batch(&format!(
                "CREATE TRIGGER stop BEFORE DELETE ON research_runs WHEN OLD.id = '{last}'
                 BEGIN SELECT RAISE(ABORT, 'stopped'); END"
            ))
            .expect("trigger");
        assert!(storage.drop_deleted_library_research(dir.path()).is_err());
        assert_eq!(runs(&library), [last.as_str()]);
        assert!(left(&library).contains(&format!("source {last}")), "whole");
        library.execute_batch("DROP TRIGGER stop").expect("goes on");
        let dropped = storage.drop_deleted_library_research(dir.path());
        assert_eq!(dropped.expect("drops"), 1);
        assert!(left(&library).is_empty());
    }
}
