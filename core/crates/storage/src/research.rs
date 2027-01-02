//! The research library: runs with their sources, page snapshots and notes, and the event ledger of runs in progress.
//! Table and column names match what Electron-era builds wrote, so a library is portable.

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::{Storage, StorageError};

const DAY_MS: i64 = 24 * 60 * 60 * 1000;

/// Created on first use, not at open, so opening a database leaves the shared schema as it is.
pub(crate) const RESEARCH_SCHEMA: &str = r#"
  CREATE TABLE IF NOT EXISTS research_runs (
    id             TEXT PRIMARY KEY,
    workspace_id   TEXT,
    chat_id        TEXT,
    question       TEXT NOT NULL,
    depth          TEXT NOT NULL,
    status         TEXT NOT NULL,
    plan_json      TEXT NOT NULL,
    started_at     INTEGER NOT NULL,
    ended_at       INTEGER,
    budget_used    REAL NOT NULL DEFAULT 0,
    hosts_json     TEXT NOT NULL DEFAULT '[]',
    report_ref     TEXT
  );

  CREATE TABLE IF NOT EXISTS research_snapshots (
    hash          TEXT PRIMARY KEY,
    markdown      TEXT NOT NULL,
    metadata_json TEXT NOT NULL DEFAULT '{}'
  );

  CREATE TABLE IF NOT EXISTS research_sources (
    id            TEXT NOT NULL,
    run_id        TEXT NOT NULL REFERENCES research_runs(id) ON DELETE CASCADE,
    url           TEXT NOT NULL,
    canonical_url TEXT NOT NULL,
    title         TEXT NOT NULL DEFAULT '',
    site          TEXT,
    author        TEXT,
    published     TEXT,
    fetched_at    INTEGER,
    status        TEXT NOT NULL,
    snapshot_hash TEXT REFERENCES research_snapshots(hash),
    PRIMARY KEY (run_id, id)
  );

  CREATE TABLE IF NOT EXISTS research_notes (
    id           TEXT NOT NULL,
    run_id       TEXT NOT NULL REFERENCES research_runs(id) ON DELETE CASCADE,
    sub_question INTEGER NOT NULL,
    claim        TEXT NOT NULL,
    quote        TEXT NOT NULL,
    source_id    TEXT NOT NULL,
    confidence   TEXT NOT NULL,
    verified     INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (run_id, id)
  );

  CREATE INDEX IF NOT EXISTS research_sources_by_snapshot
    ON research_sources(snapshot_hash) WHERE snapshot_hash IS NOT NULL;

  CREATE INDEX IF NOT EXISTS research_runs_by_start ON research_runs(started_at DESC);

  CREATE VIRTUAL TABLE IF NOT EXISTS research_search
    USING fts5(text, run_id UNINDEXED, kind UNINDEXED, ref UNINDEXED);

  CREATE TABLE IF NOT EXISTS research_events (
    seq           INTEGER PRIMARY KEY AUTOINCREMENT,
    run_id        TEXT NOT NULL REFERENCES research_runs(id) ON DELETE CASCADE,
    ts_ms         INTEGER NOT NULL,
    kind          TEXT NOT NULL,
    payload_json  TEXT NOT NULL,
    snapshot_hash TEXT REFERENCES research_snapshots(hash)
  );
  CREATE INDEX IF NOT EXISTS research_events_by_run
    ON research_events(run_id, seq ASC);
  CREATE INDEX IF NOT EXISTS research_events_by_snapshot
    ON research_events(snapshot_hash) WHERE snapshot_hash IS NOT NULL;
"#;

pub(crate) fn ensure_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(RESEARCH_SCHEMA)
}

/// Reads check this instead of creating the tables, so looking at a library never writes to the file.
pub(crate) fn table_exists(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1)",
        [name],
        |row| row.get(0),
    )
}

/// A source to save. `text` becomes a snapshot; without it `snapshot_hash` is kept as given.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceSave {
    pub id: String,
    pub url: String,
    pub canonical_url: String,
    pub title: String,
    pub site: Option<String>,
    pub author: Option<String>,
    pub published: Option<String>,
    pub fetched_at: Option<i64>,
    pub status: String,
    pub text: Option<String>,
    pub metadata_json: Option<String>,
    pub snapshot_hash: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct NoteSave {
    pub id: String,
    pub sub_question: i64,
    pub claim: String,
    pub quote: String,
    pub source_id: String,
    pub confidence: String,
    pub verified: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunSave {
    pub id: String,
    pub workspace_id: Option<String>,
    pub chat_id: Option<String>,
    pub question: String,
    pub depth: String,
    pub status: String,
    pub plan_json: String,
    /// Sub-question texts, indexed for search next to the question.
    pub sub_questions: Vec<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub budget_used: f64,
    pub hosts_json: String,
    pub report_ref: Option<String>,
    pub sources: Vec<SourceSave>,
    pub notes: Vec<NoteSave>,
}

/// The `research_runs` row of a run still in progress, written before its first event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct RunHeaderSave {
    pub id: String,
    pub workspace_id: Option<String>,
    pub chat_id: Option<String>,
    pub question: String,
    pub depth: String,
    pub status: String,
    pub plan_json: String,
    pub started_at: i64,
}

/// One row of a run's event ledger, in the order it was appended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResearchEventRow {
    pub seq: i64,
    pub run_id: String,
    pub ts_ms: i64,
    pub kind: String,
    pub payload_json: String,
    pub snapshot_hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct RunSummary {
    pub id: String,
    pub workspace_id: Option<String>,
    pub chat_id: Option<String>,
    pub question: String,
    pub depth: String,
    pub status: String,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub source_count: i64,
    pub note_count: i64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct SavedRun {
    pub summary: RunSummary,
    pub plan_json: String,
    pub budget_used: f64,
    pub hosts_json: String,
    pub report_ref: Option<String>,
    pub sources: Vec<SourceSave>,
    pub notes: Vec<NoteSave>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunHit {
    pub run_id: String,
    /// `run`, `source` or `note`.
    pub kind: String,
    pub reference: String,
    pub snippet: String,
}

/// SHA-256 of the page text, hex, the key a snapshot is stored under.
pub fn hash_text(text: &str) -> String {
    hex::encode(Sha256::digest(text.as_bytes()))
}

/// Words become quoted FTS5 terms, so user text with operators or quotes cannot break the query.
pub fn to_match(query: &str) -> String {
    query
        .split_whitespace()
        .map(|word| word.replace('"', ""))
        .filter(|word| !word.is_empty())
        .map(|word| format!("\"{word}\""))
        .collect::<Vec<_>>()
        .join(" OR ")
}

/// Days a retention setting keeps runs for: `90` and `30`; anything else keeps them forever.
pub fn retention_days(setting: &str) -> Option<u32> {
    match setting {
        "90" => Some(90),
        "30" => Some(30),
        _ => None,
    }
}

fn save_snapshot(conn: &Connection, text: &str, metadata: &str) -> Result<String, StorageError> {
    let hash = hash_text(text);
    conn.execute(
        "INSERT OR IGNORE INTO research_snapshots (hash, markdown, metadata_json) VALUES (?1, ?2, ?3)",
        params![hash, text, metadata],
    )?;
    Ok(hash)
}

fn remove_run_rows(conn: &Connection, id: &str) -> rusqlite::Result<()> {
    for sql in [
        "DELETE FROM research_search WHERE run_id = ?1",
        "DELETE FROM research_notes WHERE run_id = ?1",
        "DELETE FROM research_sources WHERE run_id = ?1",
        "DELETE FROM research_events WHERE run_id = ?1",
        "DELETE FROM research_runs WHERE id = ?1",
    ] {
        conn.execute(sql, [id])?;
    }
    Ok(())
}

/// Snapshots nothing points at any more, left behind by removed runs.
pub(crate) fn prune_snapshots(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "DELETE FROM research_snapshots WHERE hash NOT IN (
           SELECT snapshot_hash FROM research_sources WHERE snapshot_hash IS NOT NULL
           UNION SELECT snapshot_hash FROM research_events WHERE snapshot_hash IS NOT NULL)",
        [],
    )?;
    Ok(())
}

/// Replaces a run's library rows but keeps its row in place, since deleting it would cascade to the event ledger.
fn insert_run(conn: &Connection, run: &RunSave) -> Result<(), StorageError> {
    for sql in [
        "DELETE FROM research_search WHERE run_id = ?1",
        "DELETE FROM research_notes WHERE run_id = ?1",
        "DELETE FROM research_sources WHERE run_id = ?1",
    ] {
        conn.execute(sql, [&run.id])?;
    }
    conn.execute(
        "INSERT INTO research_runs
         (id, workspace_id, chat_id, question, depth, status, plan_json, started_at, ended_at, budget_used, hosts_json, report_ref)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(id) DO UPDATE SET
           workspace_id = excluded.workspace_id, chat_id = excluded.chat_id, question = excluded.question,
           depth = excluded.depth, status = excluded.status, plan_json = excluded.plan_json,
           started_at = excluded.started_at, ended_at = excluded.ended_at, budget_used = excluded.budget_used,
           hosts_json = excluded.hosts_json, report_ref = excluded.report_ref",
        params![
            run.id,
            run.workspace_id,
            run.chat_id,
            run.question,
            run.depth,
            run.status,
            run.plan_json,
            run.started_at,
            run.ended_at,
            run.budget_used,
            run.hosts_json,
            run.report_ref
        ],
    )?;
    let add_search = |text: &str, kind: &str, reference: &str| {
        conn.execute(
            "INSERT INTO research_search (text, run_id, kind, ref) VALUES (?1, ?2, ?3, ?4)",
            params![text, run.id, kind, reference],
        )
    };
    add_search(
        &format!("{}\n{}", run.question, run.sub_questions.join("\n")),
        "run",
        &run.id,
    )?;
    for source in &run.sources {
        let hash = match source.text.as_deref().filter(|text| !text.is_empty()) {
            Some(text) => Some(save_snapshot(
                conn,
                text,
                source.metadata_json.as_deref().unwrap_or("{}"),
            )?),
            None => source.snapshot_hash.clone(),
        };
        conn.execute(
            "INSERT INTO research_sources
             (id, run_id, url, canonical_url, title, site, author, published, fetched_at, status, snapshot_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
            params![
                source.id,
                run.id,
                source.url,
                source.canonical_url,
                source.title,
                source.site,
                source.author,
                source.published,
                source.fetched_at,
                source.status,
                hash
            ],
        )?;
        if let Some(text) = source.text.as_deref().filter(|text| !text.is_empty()) {
            add_search(text, "source", &source.id)?;
        }
    }
    for note in &run.notes {
        conn.execute(
            "INSERT INTO research_notes (id, run_id, sub_question, claim, quote, source_id, confidence, verified)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                note.id,
                run.id,
                note.sub_question,
                note.claim,
                note.quote,
                note.source_id,
                note.confidence,
                i64::from(note.verified)
            ],
        )?;
        add_search(&format!("{}\n{}", note.claim, note.quote), "note", &note.id)?;
    }
    Ok(())
}

const SUMMARY_SQL: &str = "SELECT r.id, r.workspace_id, r.chat_id, r.question, r.depth, r.status, r.started_at, r.ended_at,
  (SELECT COUNT(*) FROM research_sources s WHERE s.run_id = r.id AND s.status = 'read'),
  (SELECT COUNT(*) FROM research_notes n WHERE n.run_id = r.id)
  FROM research_runs r";

fn summary_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RunSummary> {
    Ok(RunSummary {
        id: row.get(0)?,
        workspace_id: row.get(1)?,
        chat_id: row.get(2)?,
        question: row.get(3)?,
        depth: row.get(4)?,
        status: row.get(5)?,
        started_at: row.get(6)?,
        ended_at: row.get(7)?,
        source_count: row.get(8)?,
        note_count: row.get(9)?,
    })
}

impl Storage {
    /// Saves a whole run in one transaction, replacing an earlier save of the same run. Nothing is saved once the
    /// run's chat was deleted, so a run still ending can't come back.
    pub fn save_research_run(&self, run: &RunSave) -> Result<(), StorageError> {
        self.write("saveResearchRun", |conn| {
            ensure_schema(conn)?;
            if self.gone_chats.holds(conn, run.chat_id.as_deref())? {
                return Ok(());
            }
            let tx = conn.transaction()?;
            insert_run(&tx, run)?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn research_snapshot(&self, hash: &str) -> Result<Option<(String, String)>, StorageError> {
        let conn = self.lock()?;
        if !table_exists(&conn, "research_snapshots")? {
            return Ok(None);
        }
        Ok(conn
            .query_row(
                "SELECT markdown, metadata_json FROM research_snapshots WHERE hash = ?1",
                [hash],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    /// Runs newest first, for one workspace or all.
    pub fn list_research_runs(
        &self,
        workspace_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunSummary>, StorageError> {
        self.list_runs("1", workspace_id, limit)
    }

    /// Runs that stopped before settling, newest first: what a restart can offer to resume.
    pub fn list_resumable_research_runs(
        &self,
        workspace_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunSummary>, StorageError> {
        self.list_runs(
            "r.status IN ('planning', 'gathering', 'verifying', 'writing')",
            workspace_id,
            limit,
        )
    }

    fn list_runs(
        &self,
        condition: &str,
        workspace_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunSummary>, StorageError> {
        let conn = self.lock()?;
        if !table_exists(&conn, "research_runs")? {
            return Ok(Vec::new());
        }
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let rows = conn
            .prepare(&format!(
                "{SUMMARY_SQL} WHERE {condition} AND (?1 IS NULL OR r.workspace_id = ?1) ORDER BY r.started_at DESC LIMIT ?2"
            ))?
            .query_map(params![workspace_id, limit], summary_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Writes the run row a ledger hangs from, keeping whatever the library already saved for it.
    pub fn upsert_research_run_header(&self, header: &RunHeaderSave) -> Result<(), StorageError> {
        self.write("upsertResearchRunHeader", |conn| {
            ensure_schema(conn)?;
            if self.gone_chats.holds(conn, header.chat_id.as_deref())? {
                return Ok(());
            }
            conn.execute(
                "INSERT INTO research_runs (id, workspace_id, chat_id, question, depth, status, plan_json, started_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT(id) DO UPDATE SET
                   workspace_id = excluded.workspace_id, chat_id = excluded.chat_id, question = excluded.question,
                   depth = excluded.depth, status = excluded.status, plan_json = excluded.plan_json,
                   started_at = excluded.started_at",
                params![
                    header.id,
                    header.workspace_id,
                    header.chat_id,
                    header.question,
                    header.depth,
                    header.status,
                    header.plan_json,
                    header.started_at
                ],
            )?;
            Ok(())
        })
    }

    /// Stores a page text under its hash and returns the hash. Saving the same text again is a no-op.
    pub fn save_research_snapshot(
        &self,
        text: &str,
        metadata_json: &str,
    ) -> Result<String, StorageError> {
        self.write("saveResearchSnapshot", |conn| {
            ensure_schema(conn)?;
            save_snapshot(conn, text, metadata_json)
        })
    }

    /// Appends one event in a transaction with its page snapshot and the run's status, and returns its `seq`.
    /// `snapshot` is page text and metadata JSON; `status_update` is the new status and end time.
    pub fn append_research_event(
        &self,
        run_id: &str,
        ts_ms: i64,
        kind: &str,
        payload_json: &str,
        snapshot: Option<(&str, &str)>,
        status_update: Option<(&str, Option<i64>)>,
    ) -> Result<i64, StorageError> {
        self.write("appendResearchEvent", |conn| {
            ensure_schema(conn)?;
            let tx = conn.transaction()?;
            let hash = match snapshot {
                Some((text, metadata)) => Some(save_snapshot(&tx, text, metadata)?),
                None => None,
            };
            tx.execute(
                "INSERT INTO research_events (run_id, ts_ms, kind, payload_json, snapshot_hash)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![run_id, ts_ms, kind, payload_json, hash],
            )?;
            let seq = tx.last_insert_rowid();
            if let Some((status, ended_at)) = status_update {
                tx.execute(
                    "UPDATE research_runs SET status = ?2, ended_at = ?3 WHERE id = ?1",
                    params![run_id, status, ended_at],
                )?;
            }
            tx.commit()?;
            Ok(seq)
        })
    }

    /// A run's events in append order, optionally only those after `after_seq`.
    pub fn load_research_events(
        &self,
        run_id: &str,
        after_seq: Option<i64>,
    ) -> Result<Vec<ResearchEventRow>, StorageError> {
        let conn = self.lock()?;
        if !table_exists(&conn, "research_events")? {
            return Ok(Vec::new());
        }
        let rows = conn
            .prepare(
                "SELECT seq, run_id, ts_ms, kind, payload_json, snapshot_hash FROM research_events
                 WHERE run_id = ?1 AND seq > ?2 ORDER BY seq ASC",
            )?
            .query_map(params![run_id, after_seq.unwrap_or(0)], |row| {
                Ok(ResearchEventRow {
                    seq: row.get(0)?,
                    run_id: row.get(1)?,
                    ts_ms: row.get(2)?,
                    kind: row.get(3)?,
                    payload_json: row.get(4)?,
                    snapshot_hash: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    pub fn get_research_run(&self, id: &str) -> Result<Option<SavedRun>, StorageError> {
        let conn = self.lock()?;
        if !table_exists(&conn, "research_runs")? {
            return Ok(None);
        }
        let Some(summary) = conn
            .query_row(&format!("{SUMMARY_SQL} WHERE r.id = ?1"), [id], summary_row)
            .optional()?
        else {
            return Ok(None);
        };
        let (plan_json, budget_used, hosts_json, report_ref) = conn.query_row(
            "SELECT plan_json, budget_used, hosts_json, report_ref FROM research_runs WHERE id = ?1",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        let sources = conn
            .prepare(
                "SELECT id, url, canonical_url, title, site, author, published, fetched_at, status, snapshot_hash
                 FROM research_sources WHERE run_id = ?1 ORDER BY rowid",
            )?
            .query_map([id], |row| {
                Ok(SourceSave {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    canonical_url: row.get(2)?,
                    title: row.get(3)?,
                    site: row.get(4)?,
                    author: row.get(5)?,
                    published: row.get(6)?,
                    fetched_at: row.get(7)?,
                    status: row.get(8)?,
                    snapshot_hash: row.get(9)?,
                    ..SourceSave::default()
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let notes = conn
            .prepare(
                "SELECT id, sub_question, claim, quote, source_id, confidence, verified
                 FROM research_notes WHERE run_id = ?1 ORDER BY rowid",
            )?
            .query_map([id], |row| {
                Ok(NoteSave {
                    id: row.get(0)?,
                    sub_question: row.get(1)?,
                    claim: row.get(2)?,
                    quote: row.get(3)?,
                    source_id: row.get(4)?,
                    confidence: row.get(5)?,
                    verified: row.get::<_, i64>(6)? == 1,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(Some(SavedRun {
            summary,
            plan_json,
            budget_used,
            hosts_json,
            report_ref,
            sources,
            notes,
        }))
    }

    pub fn remove_research_run(&self, id: &str) -> Result<(), StorageError> {
        self.write("removeResearchRun", |conn| {
            ensure_schema(conn)?;
            let tx = conn.transaction()?;
            remove_run_rows(&tx, id)?;
            prune_snapshots(&tx)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Full-text search over run questions, notes and saved pages, best matches first.
    pub fn search_research(
        &self,
        query: &str,
        run_id: Option<&str>,
        limit: usize,
    ) -> Result<Vec<RunHit>, StorageError> {
        let matched = to_match(query);
        if matched.is_empty() {
            return Ok(Vec::new());
        }
        let conn = self.lock()?;
        if !table_exists(&conn, "research_search")? {
            return Ok(Vec::new());
        }
        let limit = i64::try_from(limit).unwrap_or(i64::MAX);
        let map = |row: &rusqlite::Row<'_>| {
            Ok(RunHit {
                run_id: row.get(0)?,
                kind: row.get(1)?,
                reference: row.get(2)?,
                snippet: row.get(3)?,
            })
        };
        let base = "SELECT run_id, kind, ref, snippet(research_search, 0, '', '', '\u{2026}', 24) FROM research_search WHERE research_search MATCH ?1";
        let hits = match run_id {
            Some(id) => conn
                .prepare(&format!("{base} AND run_id = ?2 ORDER BY rank LIMIT ?3"))?
                .query_map(params![matched, id, limit], map)?
                .collect::<Result<Vec<_>, _>>()?,
            None => conn
                .prepare(&format!("{base} ORDER BY rank LIMIT ?2"))?
                .query_map(params![matched, limit], map)?
                .collect::<Result<Vec<_>, _>>()?,
        };
        Ok(hits)
    }

    /// Drops runs older than the retention days, then their orphaned snapshots. Returns how many runs went.
    pub fn apply_research_retention(
        &self,
        days: Option<u32>,
        now_ms: i64,
    ) -> Result<usize, StorageError> {
        let Some(days) = days.filter(|days| *days > 0) else {
            return Ok(0);
        };
        self.write("applyResearchRetention", |conn| {
            let cutoff = now_ms - i64::from(days) * DAY_MS;
            ensure_schema(conn)?;
            let tx = conn.transaction()?;
            let old = tx
                .prepare("SELECT id FROM research_runs WHERE started_at < ?1")?
                .query_map([cutoff], |row| row.get::<_, String>(0))?
                .collect::<Result<Vec<_>, _>>()?;
            for id in &old {
                remove_run_rows(&tx, id)?;
            }
            prune_snapshots(&tx)?;
            tx.commit()?;
            Ok(old.len())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn store() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open(dir.path()).expect("open");
        (dir, storage)
    }

    fn run(id: &str, started: i64, text: &str) -> RunSave {
        RunSave {
            id: id.into(),
            question: "Why is the sky blue".into(),
            depth: "quick".into(),
            status: "done".into(),
            plan_json: "{}".into(),
            sub_questions: vec!["scattering".into()],
            started_at: started,
            hosts_json: "[]".into(),
            sources: vec![SourceSave {
                id: "s1".into(),
                url: "https://a.test/x".into(),
                canonical_url: "a.test/x".into(),
                status: "read".into(),
                text: Some(text.into()),
                ..SourceSave::default()
            }],
            notes: vec![NoteSave {
                id: "n1".into(),
                sub_question: 1,
                claim: "Rayleigh scattering".into(),
                quote: "Short waves scatter more".into(),
                source_id: "s1".into(),
                confidence: "confirmed".into(),
                verified: true,
            }],
            ..RunSave::default()
        }
    }

    #[test]
    fn saves_and_reads_back_with_a_snapshot_hash() {
        let (_dir, storage) = store();
        storage
            .save_research_run(&run("r1", 10, "page text"))
            .unwrap();
        let saved = storage.get_research_run("r1").unwrap().expect("run");
        assert_eq!(saved.summary.source_count, 1);
        assert_eq!(saved.notes[0].claim, "Rayleigh scattering");
        let hash = saved.sources[0].snapshot_hash.clone().expect("hash");
        assert_eq!(hash, hash_text("page text"));
        assert_eq!(
            storage.research_snapshot(&hash).unwrap().unwrap().0,
            "page text"
        );
    }

    #[test]
    fn search_finds_notes_and_survives_operators() {
        let (_dir, storage) = store();
        storage
            .save_research_run(&run("r1", 10, "page text"))
            .unwrap();
        let hits = storage
            .search_research("scattering AND \"", Some("r1"), 5)
            .unwrap();
        assert!(
            hits.iter()
                .any(|hit| hit.kind == "note" && hit.reference == "n1")
        );
    }

    #[test]
    fn retention_drops_old_runs_and_orphan_snapshots() {
        let (_dir, storage) = store();
        let now = 100 * DAY_MS;
        storage
            .save_research_run(&run("old", now - 40 * DAY_MS, "old page"))
            .unwrap();
        storage
            .save_research_run(&run("new", now - DAY_MS, "new page"))
            .unwrap();
        assert_eq!(storage.apply_research_retention(None, now).unwrap(), 0);
        assert_eq!(storage.apply_research_retention(Some(30), now).unwrap(), 1);
        assert!(storage.get_research_run("old").unwrap().is_none());
        assert!(
            storage
                .research_snapshot(&hash_text("old page"))
                .unwrap()
                .is_none()
        );
        assert!(
            storage
                .research_snapshot(&hash_text("new page"))
                .unwrap()
                .is_some()
        );
    }

    /// A chat in a project, whose reply shows the research runs named.
    fn chat(storage: &Storage, id: &str, workspace: &str, shows: &[&str]) {
        let steps: Vec<_> = shows
            .iter()
            .map(|run| serde_json::json!({"type": "research_run", "researchRun": {"id": run}}))
            .collect();
        let chat = serde_json::from_value(serde_json::json!({
            "id": id, "title": id, "updatedAt": 1, "workspaceId": workspace,
            "messages": [{"id": "m", "role": "assistant", "content": "Report", "steps": steps}],
        }))
        .expect("a chat");
        storage.save_chat(&chat).expect("saves");
    }

    fn run_of(storage: &Storage, id: &str, chat_id: Option<&str>) {
        run_at(storage, id, chat_id, 10);
    }

    /// A run started since the database was opened.
    fn run_now(storage: &Storage, id: &str, chat_id: &str) {
        run_at(storage, id, Some(chat_id), i64::MAX);
    }

    fn run_at(storage: &Storage, id: &str, chat_id: Option<&str>, started: i64) {
        let saved = RunSave {
            chat_id: chat_id.map(Into::into),
            ..run(id, started, &format!("page of {id}"))
        };
        storage.save_research_run(&saved).expect("saves");
        storage
            .append_research_event(
                id,
                11,
                "pageRead",
                "{}",
                Some((&format!("raw {id}"), "{}")),
                None,
            )
            .expect("appends");
    }

    /// Every run any research table still holds something of, with orphaned page texts by their text.
    fn left(storage: &Storage) -> Vec<String> {
        let conn = storage.lock().expect("open");
        conn.prepare(
            "SELECT id FROM research_runs UNION SELECT run_id FROM research_sources
             UNION SELECT run_id FROM research_notes UNION SELECT run_id FROM research_events
             UNION SELECT run_id FROM research_search
             UNION SELECT replace(replace(markdown, 'page of ', ''), 'raw ', '') FROM research_snapshots
             ORDER BY 1",
        )
        .expect("prepares")
        .query_map([], |row| row.get(0))
        .expect("reads")
        .collect::<Result<_, _>>()
        .expect("rows")
    }

    #[test]
    fn deleting_a_chat_takes_its_research_and_leaves_the_rest() {
        let (_dir, storage) = store();
        chat(&storage, "a", "default", &["r-a"]);
        chat(&storage, "b", "default", &["r-b"]);
        run_of(&storage, "r-a", Some("a"));
        run_of(&storage, "r-b", Some("b"));
        run_of(&storage, "r-none", None);
        storage.delete_chat("a").expect("deletes");
        assert_eq!(left(&storage), ["r-b", "r-none"]);
    }

    #[test]
    fn research_a_fork_still_shows_stays_until_the_fork_goes_too() {
        let (_dir, storage) = store();
        chat(&storage, "a", "default", &["r-1", "r-10"]);
        chat(&storage, "fork", "default", &["r-10"]);
        run_of(&storage, "r-1", Some("a"));
        run_of(&storage, "r-10", Some("a"));
        storage.delete_chat("a").expect("deletes");
        assert_eq!(left(&storage), ["r-10"]);
        storage.delete_chat("fork").expect("deletes");
        assert!(left(&storage).is_empty());
    }

    #[test]
    fn a_run_of_a_chat_not_on_disk_yet_survives_the_delete_of_another() {
        let (_dir, storage) = store();
        chat(&storage, "a", "default", &["r-a"]);
        run_of(&storage, "r-a", Some("a"));
        run_now(&storage, "r-new", "not-saved-yet");
        storage.delete_chat("a").expect("deletes");
        assert_eq!(left(&storage), ["r-new"]);
        storage.delete_chat("not-saved-yet").expect("deletes");
        assert!(left(&storage).is_empty());
    }

    #[test]
    fn leftovers_of_chats_deleted_earlier_go_but_not_what_a_fork_shows() {
        let (_dir, storage) = store();
        chat(&storage, "fork", "default", &["r-shown"]);
        chat(&storage, "b", "default", &["r-b"]);
        run_of(&storage, "r-b", Some("b"));
        run_of(&storage, "r-shown", Some("deleted-earlier"));
        for n in 0..7 {
            run_of(&storage, &format!("r-old-{n}"), Some("deleted-earlier"));
        }
        run_now(&storage, "r-new", "not-saved-yet");
        storage.drop_research_leftovers().expect("sweeps");
        assert_eq!(left(&storage), ["r-b", "r-new", "r-shown"]);
        storage.delete_chat("fork").expect("deletes");
        assert_eq!(left(&storage), ["r-b", "r-new"]);
    }

    #[test]
    fn clearing_the_chats_clears_all_research() {
        let (_dir, storage) = store();
        chat(&storage, "a", "default", &["r-a"]);
        run_of(&storage, "r-a", Some("a"));
        run_of(&storage, "r-none", None);
        run_now(&storage, "r-new", "not-saved-yet");
        storage.clear_chats().expect("clears");
        assert!(left(&storage).is_empty());
    }

    #[test]
    fn deleting_a_project_takes_the_research_of_its_chats() {
        let (_dir, storage) = store();
        let project =
            serde_json::from_value(serde_json::json!({"id": "p", "name": "P", "kind": "project"}))
                .expect("a project");
        storage.save_workspace(&project).expect("saves");
        chat(&storage, "a", "p", &["r-a", "r-shared"]);
        chat(&storage, "a-fork", "p", &["r-a"]);
        chat(&storage, "b", "default", &["r-b", "r-shared"]);
        run_of(&storage, "r-shared", Some("a"));
        run_of(&storage, "r-a", Some("a"));
        run_of(&storage, "r-b", Some("b"));
        let unsaved = RunSave {
            workspace_id: Some("p".into()),
            chat_id: Some("not-saved-yet".into()),
            ..run("r-new", i64::MAX, "page of r-new")
        };
        storage.save_research_run(&unsaved).expect("saves");
        assert_eq!(storage.delete_workspace("p").expect("deletes"), 2);
        assert_eq!(left(&storage), ["r-b", "r-shared"]);
        storage.delete_chat("b").expect("deletes");
        assert!(left(&storage).is_empty());
    }

    #[test]
    fn a_delete_that_fails_on_the_research_keeps_the_chat() {
        let (_dir, storage) = store();
        chat(&storage, "a", "default", &["r-a"]);
        run_of(&storage, "r-a", Some("a"));
        storage
            .lock()
            .expect("open")
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE DELETE ON research_runs BEGIN SELECT RAISE(ABORT, 'no'); END;",
            )
            .expect("a trigger");
        assert!(storage.delete_chat("a").is_err());
        assert!(storage.clear_chats().is_err());
        assert_eq!(storage.load_chat_summaries().expect("lists").len(), 1);
        assert_eq!(left(&storage), ["r-a"]);
    }

    fn header(id: &str, status: &str, started: i64) -> RunHeaderSave {
        RunHeaderSave {
            id: id.into(),
            question: "Why is the sky blue".into(),
            depth: "quick".into(),
            status: status.into(),
            plan_json: "{}".into(),
            started_at: started,
            ..RunHeaderSave::default()
        }
    }

    fn kinds(storage: &Storage, id: &str) -> Vec<String> {
        storage
            .load_research_events(id, None)
            .unwrap()
            .into_iter()
            .map(|event| event.kind)
            .collect()
    }

    #[test]
    fn appended_events_come_back_in_order_and_after_a_seq() {
        let (_dir, storage) = store();
        storage
            .upsert_research_run_header(&header("r1", "planning", 5))
            .unwrap();
        let first = storage
            .append_research_event("r1", 6, "runStarted", "{}", None, None)
            .unwrap();
        let second = storage
            .append_research_event(
                "r1",
                7,
                "sourceSettled",
                "{\"url\":\"x\"}",
                Some(("page body", "{}")),
                None,
            )
            .unwrap();
        assert!(second > first);
        let events = storage.load_research_events("r1", None).unwrap();
        assert_eq!(events.len(), 2);
        assert_eq!(
            events[1].snapshot_hash.as_deref(),
            Some(hash_text("page body").as_str())
        );
        assert_eq!(events[1].payload_json, "{\"url\":\"x\"}");
        let later = storage.load_research_events("r1", Some(first)).unwrap();
        assert_eq!(later.len(), 1);
        assert_eq!(later[0].seq, second);
        assert_eq!(
            storage
                .research_snapshot(&hash_text("page body"))
                .unwrap()
                .unwrap()
                .0,
            "page body"
        );
    }

    #[test]
    fn a_status_update_moves_the_run_row_with_its_event() {
        let (_dir, storage) = store();
        storage
            .upsert_research_run_header(&header("r1", "planning", 5))
            .unwrap();
        storage
            .append_research_event("r1", 9, "runSettled", "{}", None, Some(("done", Some(9))))
            .unwrap();
        let saved = storage.get_research_run("r1").unwrap().expect("run");
        assert_eq!(saved.summary.status, "done");
        assert_eq!(saved.summary.ended_at, Some(9));
    }

    #[test]
    fn saving_the_library_record_keeps_the_event_ledger() {
        let (_dir, storage) = store();
        storage
            .upsert_research_run_header(&header("r1", "gathering", 10))
            .unwrap();
        storage
            .append_research_event("r1", 11, "runStarted", "{}", None, None)
            .unwrap();
        storage
            .save_research_run(&run("r1", 10, "page text"))
            .unwrap();
        storage
            .save_research_run(&run("r1", 10, "page text"))
            .unwrap();
        assert_eq!(kinds(&storage, "r1"), ["runStarted"]);
        let saved = storage.get_research_run("r1").unwrap().expect("run");
        assert_eq!(saved.summary.status, "done");
        assert_eq!(saved.sources.len(), 1);
        assert_eq!(saved.notes.len(), 1);
    }

    #[test]
    fn removing_a_run_removes_its_events() {
        let (_dir, storage) = store();
        storage
            .upsert_research_run_header(&header("r1", "gathering", 10))
            .unwrap();
        storage
            .append_research_event(
                "r1",
                11,
                "sourceSettled",
                "{}",
                Some(("ledger page", "{}")),
                None,
            )
            .unwrap();
        storage.remove_research_run("r1").unwrap();
        assert!(kinds(&storage, "r1").is_empty());
        assert!(
            storage
                .research_snapshot(&hash_text("ledger page"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn pruning_keeps_snapshots_only_the_ledger_points_at() {
        let (_dir, storage) = store();
        storage
            .upsert_research_run_header(&header("live", "gathering", 10))
            .unwrap();
        storage
            .append_research_event(
                "live",
                11,
                "sourceSettled",
                "{}",
                Some(("ledger page", "{}")),
                None,
            )
            .unwrap();
        storage
            .save_research_run(&run("gone", 10, "other page"))
            .unwrap();
        storage.remove_research_run("gone").unwrap();
        assert!(
            storage
                .research_snapshot(&hash_text("ledger page"))
                .unwrap()
                .is_some()
        );
        assert!(
            storage
                .research_snapshot(&hash_text("other page"))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn resumable_runs_are_the_unsettled_ones_newest_first() {
        let (_dir, storage) = store();
        storage
            .upsert_research_run_header(&header("old", "gathering", 10))
            .unwrap();
        storage
            .upsert_research_run_header(&header("new", "writing", 20))
            .unwrap();
        storage
            .upsert_research_run_header(&header("planned", "planning", 15))
            .unwrap();
        storage
            .save_research_run(&run("done", 30, "page text"))
            .unwrap();
        let mut cancelled = header("cancelled", "cancelled", 40);
        cancelled.workspace_id = Some("w1".into());
        storage.upsert_research_run_header(&cancelled).unwrap();
        let ids: Vec<String> = storage
            .list_resumable_research_runs(None, 10)
            .unwrap()
            .into_iter()
            .map(|summary| summary.id)
            .collect();
        assert_eq!(ids, ["new", "planned", "old"]);
        assert!(
            storage
                .list_resumable_research_runs(Some("w1"), 10)
                .unwrap()
                .is_empty()
        );
        assert_eq!(storage.list_research_runs(None, 10).unwrap().len(), 5);
    }

    #[test]
    fn reads_on_a_fresh_database_create_no_tables() {
        let (_dir, storage) = store();
        assert!(storage.list_research_runs(None, 5).unwrap().is_empty());
        assert!(
            storage
                .list_resumable_research_runs(None, 5)
                .unwrap()
                .is_empty()
        );
        assert!(storage.get_research_run("r1").unwrap().is_none());
        assert!(storage.research_snapshot("abc").unwrap().is_none());
        assert!(storage.load_research_events("r1", None).unwrap().is_empty());
        assert!(storage.search_research("sky", None, 5).unwrap().is_empty());
        let conn = storage.lock().unwrap();
        for table in [
            "research_runs",
            "research_events",
            "research_snapshots",
            "research_search",
        ] {
            assert!(!table_exists(&conn, table).unwrap(), "{table}");
        }
    }
}
