//! The library database: sources, files, passages with embeddings, and the keyword index.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, OptionalExtension, Result, params};
use serde_json::{Value, json};

use super::chunk::{Chunk, Fused, Matrix, from_blob, to_search_query};

pub const DEFAULT_WORKSPACE: &str = "default";
pub const DEFAULT_EMBED_MODEL: &str = "nomic-embed-text";
pub const MAX_INDEXED_CHUNKS: i64 = 60000;

/// A folder, once per project that indexed it.
const SOURCE_COLUMNS: &str = "
    id           INTEGER PRIMARY KEY AUTOINCREMENT,
    path         TEXT NOT NULL,
    added_at     INTEGER NOT NULL,
    workspace_id TEXT NOT NULL,
    UNIQUE (path, workspace_id)";

const FILE_COLUMNS: &str = "
    id          INTEGER PRIMARY KEY AUTOINCREMENT,
    source_id   INTEGER NOT NULL REFERENCES library_sources(id) ON DELETE CASCADE,
    path        TEXT NOT NULL,
    mtime       INTEGER NOT NULL,
    size        INTEGER NOT NULL,
    chunks      INTEGER NOT NULL DEFAULT 0,
    indexed_at  INTEGER NOT NULL,
    embed_model TEXT,
    UNIQUE (source_id, path)";

const SCHEMA: &str = "
  CREATE TABLE IF NOT EXISTS library_chunks (
    id        INTEGER PRIMARY KEY AUTOINCREMENT,
    file_id   INTEGER NOT NULL REFERENCES library_files(id) ON DELETE CASCADE,
    position  INTEGER NOT NULL,
    heading   TEXT NOT NULL DEFAULT '',
    text      TEXT NOT NULL,
    embedding BLOB NOT NULL
  );

  CREATE INDEX IF NOT EXISTS chunks_by_file ON library_chunks(file_id);

  CREATE TABLE IF NOT EXISTS library_meta (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL
  );

  CREATE VIRTUAL TABLE IF NOT EXISTS library_search
    USING fts5(text, chunk_id UNINDEXED, source_id UNINDEXED);
";

/// The stored file row the indexer compares a disk file against.
pub struct FileRow {
    pub id: i64,
    pub mtime: i64,
    pub size: i64,
    pub chunks: i64,
    /// The embedding model that made the file's vectors. None for rows an older build wrote.
    pub model: Option<String>,
}

/// A passage found by search, with the cosine score when the vector arm found it.
pub struct Hit {
    pub id: i64,
    pub heading: String,
    pub text: String,
    pub path: String,
    pub source_id: i64,
    pub score: f64,
    /// The line of the file the passage starts on, found after search; 0 when unknown.
    pub line: usize,
}

pub struct Store {
    conn: Connection,
    /// The vectors of one embedding model, built on first search and dropped on every write.
    matrix: Option<(String, Matrix)>,
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_millis() as i64)
}

fn round4(value: f64) -> f64 {
    (value * 10000.0).round() / 10000.0
}

fn basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Deletes a file's keyword rows, then the file (chunks go by cascade).
fn remove_file_rows(conn: &Connection, file_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM library_search WHERE chunk_id IN (SELECT id FROM library_chunks WHERE file_id = ?1)",
        params![file_id],
    )?;
    conn.execute("DELETE FROM library_files WHERE id = ?1", params![file_id])?;
    Ok(())
}

/// Whether a path may still be in the library only once, whichever project it belongs to.
fn keeps_paths_once(conn: &Connection) -> Result<bool> {
    conn.query_row(
        "SELECT EXISTS (
           SELECT 1 FROM pragma_index_list('library_sources') i
           WHERE i.\"unique\" = 1
             AND (SELECT group_concat(name) FROM pragma_index_info(i.name)) = 'path')",
        [],
        |row| row.get(0),
    )
}

/// SQLite cannot drop such a rule, so both tables are made again with every row and id. The kept sequence stops an id
/// from being given out twice.
fn allow_a_path_in_every_project(conn: &Connection) -> Result<()> {
    // Dropping a table deletes the rows that refer to it, unless foreign keys are off.
    conn.execute_batch("PRAGMA foreign_keys = OFF")?;
    let moved = conn.execute_batch(&format!(
        "BEGIN IMMEDIATE;
         CREATE TABLE library_sources_new ({SOURCE_COLUMNS});
         INSERT INTO library_sources_new (id, path, added_at, workspace_id)
           SELECT id, path, added_at, COALESCE(NULLIF(workspace_id, ''), '{DEFAULT_WORKSPACE}') FROM library_sources;
         CREATE TABLE library_files_new ({FILE_COLUMNS});
         INSERT INTO library_files_new (id, source_id, path, mtime, size, chunks, indexed_at, embed_model)
           SELECT id, source_id, path, mtime, size, chunks, indexed_at, embed_model FROM library_files;
         DELETE FROM sqlite_sequence WHERE name IN ('library_sources_new', 'library_files_new');
         INSERT INTO sqlite_sequence (name, seq)
           SELECT name || '_new', seq FROM sqlite_sequence WHERE name IN ('library_sources', 'library_files');
         DROP TABLE library_files;
         DROP TABLE library_sources;
         ALTER TABLE library_sources_new RENAME TO library_sources;
         ALTER TABLE library_files_new RENAME TO library_files;
         COMMIT;"
    ));
    if moved.is_err() && !conn.is_autocommit() {
        conn.execute_batch("ROLLBACK")?;
    }
    conn.execute_batch("PRAGMA foreign_keys = ON")?;
    moved
}

impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        Self::init(Connection::open(path)?)
    }

    #[cfg(test)]
    pub fn open_memory() -> Result<Self> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(conn: Connection) -> Result<Self> {
        conn.execute_batch(&format!(
            "PRAGMA journal_mode = WAL;
             PRAGMA foreign_keys = ON;
             -- Overwrites what a delete frees. Without it the text of removed files stays readable in the file.
             PRAGMA secure_delete = ON;
             CREATE TABLE IF NOT EXISTS library_sources ({SOURCE_COLUMNS});
             CREATE TABLE IF NOT EXISTS library_files ({FILE_COLUMNS});
             {SCHEMA}"
        ))?;
        // Vectors from two embedding models cannot be compared, so each file records the model that made its vectors.
        if conn
            .prepare("SELECT embed_model FROM library_files LIMIT 0")
            .is_err()
        {
            conn.execute_batch("ALTER TABLE library_files ADD COLUMN embed_model TEXT")?;
            conn.execute(
                "UPDATE library_files SET embed_model =
                   COALESCE((SELECT value FROM library_meta WHERE key = 'embed_model'), ?1)",
                params![DEFAULT_EMBED_MODEL],
            )?;
        }
        if keeps_paths_once(&conn)? {
            allow_a_path_in_every_project(&conn)?;
        }
        let store = Self { conn, matrix: None };
        store.conn.execute(
            "DELETE FROM library_search WHERE chunk_id NOT IN (SELECT id FROM library_chunks)",
            [],
        )?;
        store.conn.execute(
            "INSERT INTO library_search (chunk_id, source_id, text)
             SELECT c.id, f.source_id,
                    CASE WHEN c.heading <> '' THEN c.heading || ' ' || c.text ELSE c.text END
             FROM library_chunks c
             JOIN library_files f ON f.id = c.file_id
             WHERE c.id NOT IN (SELECT chunk_id FROM library_search)",
            [],
        )?;
        Ok(store)
    }

    pub fn meta(&self, key: &str) -> Result<Option<String>> {
        self.conn
            .query_row(
                "SELECT value FROM library_meta WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
    }

    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.conn.execute(
            "INSERT INTO library_meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn ensure_source(&self, path: &str, workspace: &str) -> Result<i64> {
        self.conn.execute(
            "INSERT INTO library_sources (path, added_at, workspace_id) VALUES (?1, ?2, ?3)
             ON CONFLICT(path, workspace_id) DO NOTHING",
            params![path, now_ms(), workspace],
        )?;
        self.conn.query_row(
            "SELECT id FROM library_sources WHERE path = ?1 AND workspace_id = ?2",
            params![path, workspace],
            |row| row.get(0),
        )
    }

    pub fn has_source(&self, id: i64) -> Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM library_sources WHERE id = ?1)",
            params![id],
            |row| row.get(0),
        )
    }

    /// The sources of a project. Chat is none, and neither is an empty id, which stands for Chat elsewhere.
    pub fn sources_of_project(&self, project: &str) -> Result<Vec<i64>> {
        if project.is_empty() || project == DEFAULT_WORKSPACE {
            return Ok(Vec::new());
        }
        self.scope_ids(project)
    }

    /// The sources of projects not among `kept`, without Chat's. None when no project is kept, as after a new start.
    pub fn sources_without_project(&self, kept: &[String]) -> Result<Vec<i64>> {
        if kept.iter().all(|id| id == DEFAULT_WORKSPACE) {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT id FROM library_sources
             WHERE workspace_id <> ?1 AND workspace_id NOT IN (SELECT value FROM json_each(?2))",
        )?;
        let ids = stmt.query_map(params![DEFAULT_WORKSPACE, json!(kept).to_string()], |row| {
            row.get(0)
        })?;
        ids.collect()
    }

    pub fn existing_files(&self, source_id: i64) -> Result<HashMap<String, FileRow>> {
        let mut stmt = self.conn.prepare(
            "SELECT id, path, mtime, size, chunks, embed_model FROM library_files WHERE source_id = ?1",
        )?;
        let rows = stmt.query_map(params![source_id], |row| {
            Ok((
                row.get::<_, String>(1)?,
                FileRow {
                    id: row.get(0)?,
                    mtime: row.get(2)?,
                    size: row.get(3)?,
                    chunks: row.get(4)?,
                    model: row.get(5)?,
                },
            ))
        })?;
        rows.collect()
    }

    pub fn total_chunks(&self) -> Result<i64> {
        self.conn
            .query_row("SELECT COUNT(*) FROM library_chunks", [], |row| row.get(0))
    }

    /// Replaces a file's rows with the new passages and their vectors, in one transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn write_file(
        &mut self,
        source_id: i64,
        path: &str,
        mtime: i64,
        size: i64,
        chunks: &[Chunk],
        vectors: &[Vec<f32>],
        model: &str,
        existing: Option<i64>,
    ) -> Result<(i64, Vec<i64>)> {
        let tx = self.conn.transaction()?;
        if let Some(old) = existing {
            remove_file_rows(&tx, old)?;
        }
        tx.execute(
            "INSERT INTO library_files (source_id, path, mtime, size, chunks, indexed_at, embed_model)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![source_id, path, mtime, size, chunks.len() as i64, now_ms(), model],
        )?;
        let file_id = tx.last_insert_rowid();
        let mut ids = Vec::with_capacity(chunks.len());
        for (position, (chunk, vector)) in chunks.iter().zip(vectors).enumerate() {
            tx.execute(
                "INSERT INTO library_chunks (file_id, position, heading, text, embedding)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![
                    file_id,
                    position as i64,
                    chunk.heading,
                    chunk.text,
                    super::chunk::to_blob(vector)
                ],
            )?;
            let chunk_id = tx.last_insert_rowid();
            ids.push(chunk_id);
            // The heading goes in with the body so a passage under "Payment terms" matches those words.
            let searchable = if chunk.heading.is_empty() {
                chunk.text.clone()
            } else {
                format!("{} {}", chunk.heading, chunk.text)
            };
            tx.execute(
                "INSERT INTO library_search (chunk_id, source_id, text) VALUES (?1, ?2, ?3)",
                params![chunk_id, source_id, searchable],
            )?;
        }
        tx.commit()?;
        self.matrix = None;
        Ok((file_id, ids))
    }

    /// A passage's file, heading and text, for a citation.
    pub fn passage(&self, chunk_id: i64) -> Result<Option<(String, String, String)>> {
        self.conn
            .query_row(
                "SELECT f.path, c.heading, c.text
                 FROM library_chunks c JOIN library_files f ON f.id = c.file_id
                 WHERE c.id = ?1",
                params![chunk_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
    }

    pub fn drop_file(&mut self, file_id: i64) -> Result<()> {
        remove_file_rows(&self.conn, file_id)?;
        self.matrix = None;
        Ok(())
    }

    /// The names of a workspace's files that have passages.
    pub fn indexed_names(&self, workspace: &str) -> Result<HashSet<String>> {
        let mut names = HashSet::new();
        for source in self.scope_ids(workspace)? {
            let files = self.existing_files(source)?.into_iter();
            names.extend(
                files
                    .filter(|(_, row)| row.chunks > 0)
                    .map(|(path, _)| basename(&path)),
            );
        }
        Ok(names)
    }

    /// Drops one file of a workspace by its exact name. Returns the ids it had.
    pub fn forget(&mut self, workspace: &str, name: &str) -> Result<Vec<i64>> {
        let mut forgotten = Vec::new();
        for source in self.scope_ids(workspace)? {
            for (path, row) in self.existing_files(source)? {
                if basename(&path) == name {
                    self.drop_file(row.id)?;
                    forgotten.push(row.id);
                }
            }
        }
        Ok(forgotten)
    }

    pub fn list_sources(&self, workspace: Option<&str>) -> Result<Vec<Value>> {
        let filter = match workspace {
            None | Some("") => "",
            Some(_) => "WHERE s.workspace_id = ?1",
        };
        let sql = format!(
            "SELECT s.id, s.path, s.added_at, s.workspace_id,
                    (SELECT COUNT(*) FROM library_files f WHERE f.source_id = s.id) AS files,
                    (SELECT COALESCE(SUM(f.chunks), 0) FROM library_files f WHERE f.source_id = s.id) AS chunks
             FROM library_sources s {filter} ORDER BY s.added_at ASC"
        );
        let mut stmt = self.conn.prepare(&sql)?;
        let map = |row: &rusqlite::Row| -> Result<Value> {
            Ok(json!({
                "id": row.get::<_, i64>(0)?,
                "path": row.get::<_, String>(1)?,
                "addedAt": row.get::<_, i64>(2)?,
                "workspaceId": row.get::<_, String>(3)?,
                "files": row.get::<_, i64>(4)?,
                "chunks": row.get::<_, i64>(5)?,
            }))
        };
        let rows = match workspace {
            None | Some("") => stmt.query_map([], map)?,
            Some(wanted) => stmt.query_map(params![wanted], map)?,
        };
        rows.collect()
    }

    pub fn stats(&self, ceiling: i64) -> Result<Value> {
        let count = |sql: &str| -> Result<i64> { self.conn.query_row(sql, [], |row| row.get(0)) };
        Ok(json!({
            "sources": count("SELECT COUNT(*) FROM library_sources")?,
            "files": count("SELECT COUNT(*) FROM library_files")?,
            "chunks": self.total_chunks()?,
            "embedModel": self.meta("embed_model")?.unwrap_or_else(|| DEFAULT_EMBED_MODEL.to_owned()),
            "ceiling": ceiling,
        }))
    }

    /// Whether any file was indexed with a model other than `model`.
    pub fn has_other_model(&self, model: &str) -> Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM library_files WHERE chunks > 0 AND embed_model IS NOT ?1)",
            params![model],
            |row| row.get(0),
        )
    }

    /// Whether this model indexed no file yet, while another did.
    pub fn first_of_model(&self, model: &str) -> Result<bool> {
        let used = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM library_files WHERE chunks > 0 AND embed_model = ?1)",
            params![model],
            |row| row.get::<_, bool>(0),
        )?;
        Ok(!used && self.has_other_model(model)?)
    }

    /// Marks a file whose vectors reached no store, so the next run indexes it again.
    pub fn forget_model(&mut self, file_id: i64) -> Result<()> {
        self.conn.execute(
            "UPDATE library_files SET embed_model = '' WHERE id = ?1",
            params![file_id],
        )?;
        self.matrix = None;
        Ok(())
    }

    pub fn remove_source(&mut self, id: i64) -> Result<()> {
        self.conn.execute(
            "DELETE FROM library_search WHERE source_id = ?1",
            params![id],
        )?;
        self.conn
            .execute("DELETE FROM library_sources WHERE id = ?1", params![id])?;
        self.matrix = None;
        Ok(())
    }

    pub fn clear(&mut self) -> Result<()> {
        self.conn
            .execute_batch("DELETE FROM library_search; DELETE FROM library_sources;")?;
        self.matrix = None;
        Ok(())
    }

    /// The sources a workspace may search: Chat's own, or a project's own.
    pub fn scope_ids(&self, workspace: &str) -> Result<Vec<i64>> {
        let wanted = if workspace.is_empty() {
            DEFAULT_WORKSPACE
        } else {
            workspace
        };
        let mut stmt = self
            .conn
            .prepare("SELECT id FROM library_sources WHERE workspace_id = ?1")?;
        let ids = stmt.query_map(params![wanted], |row| row.get(0))?;
        ids.collect()
    }

    /// Finds one of the given sources by folder name or path. An ambiguous name matches nothing.
    pub fn resolve_source(&self, name: &str, sources: &[i64]) -> Result<Option<i64>> {
        let wanted = name.trim().to_lowercase();
        if wanted.is_empty() {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare("SELECT id, path FROM library_sources")?;
        let rows: Vec<(i64, String)> = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_>>()?;
        let matches: Vec<i64> = rows
            .into_iter()
            .filter(|(id, path)| {
                let full = path.to_lowercase();
                sources.contains(id)
                    && (full == wanted
                        || basename(&full).contains(&wanted)
                        || full.contains(&wanted))
            })
            .map(|(id, _)| id)
            .collect();
        Ok(if matches.len() == 1 {
            Some(matches[0])
        } else {
            None
        })
    }

    /// The matrix of every vector, built on first use after a write. Rows of another width are skipped.
    /// The vectors `model` made. A query embedded by one model is compared only with passages that model embedded.
    pub fn matrix(&mut self, model: &str) -> Result<&Matrix> {
        if self.matrix.as_ref().is_none_or(|(built, _)| built != model) {
            let built = self.build_matrix(model)?;
            self.matrix = Some((model.to_owned(), built));
        }
        match &self.matrix {
            Some((_, matrix)) => Ok(matrix),
            None => unreachable!("matrix was just built"),
        }
    }

    fn build_matrix(&self, model: &str) -> Result<Matrix> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.embedding, f.source_id
             FROM library_chunks c JOIN library_files f ON f.id = c.file_id
             WHERE f.embed_model = ?1
             ORDER BY c.id",
        )?;
        let rows = stmt.query_map(params![model], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Vec<u8>>(1)?,
                row.get::<_, i64>(2)?,
            ))
        })?;
        let mut matrix = Matrix::default();
        for row in rows {
            let (id, blob, source) = row?;
            let vector = from_blob(&blob);
            if matrix.dim == 0 {
                matrix.dim = vector.len();
            }
            if vector.len() != matrix.dim {
                continue;
            }
            matrix.data.extend_from_slice(&vector);
            matrix.ids.push(id);
            matrix.sources.push(source);
        }
        Ok(matrix)
    }

    /// Keyword hits in the given sources, best first. A query the keyword arm cannot run returns nothing rather than failing.
    pub fn keyword_candidates(&self, term: &str, sources: &[i64], depth: usize) -> Vec<i64> {
        let Some(query) = to_search_query(term) else {
            return Vec::new();
        };
        let depth = depth as i64;
        let found = self.run_keyword(&query, sources, depth);
        found.unwrap_or_default()
    }

    fn run_keyword(&self, query: &str, sources: &[i64], depth: i64) -> Result<Vec<i64>> {
        let mut stmt = self.conn.prepare(
            "SELECT chunk_id FROM library_search
             WHERE library_search MATCH ?1 AND source_id IN (SELECT value FROM json_each(?2))
             ORDER BY rank LIMIT ?3",
        )?;
        let sources = json!(sources).to_string();
        let rows = stmt.query_map(params![query, sources, depth], |row| row.get(0))?;
        rows.collect()
    }

    /// Fetches the passages for fused results, scored as the reader sees them (cosine when known).
    pub fn hydrate(&self, ranked: &[Fused]) -> Result<Vec<Hit>> {
        let mut stmt = self.conn.prepare(
            "SELECT c.id, c.heading, c.text, f.path, f.source_id
             FROM library_chunks c JOIN library_files f ON f.id = c.file_id
             WHERE c.id = ?1",
        )?;
        let mut hits = Vec::new();
        for entry in ranked {
            let row = stmt
                .query_row(params![entry.id], |row| {
                    Ok(Hit {
                        id: row.get(0)?,
                        heading: row.get(1)?,
                        text: row.get(2)?,
                        path: row.get(3)?,
                        source_id: row.get(4)?,
                        score: 0.0,
                        line: 0,
                    })
                })
                .optional()?;
            if let Some(mut hit) = row {
                hit.score = round4(entry.similarity.unwrap_or(entry.score));
                hits.push(hit);
            }
        }
        Ok(hits)
    }
}

impl Hit {
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "heading": self.heading,
            "text": self.text,
            "path": self.path,
            "sourceId": self.source_id,
            "name": basename(&self.path),
            "score": self.score,
            "line": self.line,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_written_file_is_found_by_keyword_and_removed_with_its_source() {
        let mut store = Store::open_memory().expect("open");
        let source = store
            .ensure_source("C:/docs", DEFAULT_WORKSPACE)
            .expect("source");
        let chunks = vec![Chunk {
            heading: "Payment terms".to_owned(),
            text: "Net thirty days.".to_owned(),
        }];
        store
            .write_file(
                source,
                "C:/docs/a.md",
                1,
                10,
                &chunks,
                &[vec![1.0, 0.0]],
                "nomic",
                None,
            )
            .expect("write");
        assert_eq!(store.total_chunks().expect("count"), 1);
        assert!(!store.has_other_model("nomic").expect("other"));
        assert_eq!(store.keyword_candidates("payment", &[source], 5).len(), 1);
        assert_eq!(store.matrix("nomic").expect("matrix").dim, 2);
        store.remove_source(source).expect("remove");
        assert_eq!(store.total_chunks().expect("count"), 0);
        assert!(store.list_sources(None).expect("list").is_empty());
    }

    #[test]
    fn a_changed_or_removed_file_leaves_none_of_its_old_text_in_the_database() {
        let dir = tempfile::tempdir().expect("temp dir");
        let path = dir.path().join("library.db");
        let mut store = Store::open(&path).expect("open");
        let source = store
            .ensure_source("/docs", DEFAULT_WORKSPACE)
            .expect("source");
        let write = |store: &mut Store, name: &str, said: &str, old| {
            let chunk = Chunk {
                heading: String::new(),
                text: format!("{said} ").repeat(500),
            };
            let written = store.write_file(source, name, 1, 1, &[chunk], &[vec![1.0]], "m", old);
            written.expect("write").0
        };
        // How often a text stands in the file, once the journal is folded in.
        let found = |store: &Store, said: &str| {
            store
                .conn
                .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
                .expect("folds in");
            let bytes = std::fs::read(&path).expect("reads");
            let said = said.as_bytes();
            bytes.windows(said.len()).filter(|at| *at == said).count()
        };
        let changed = write(&mut store, "/docs/a.md", "Zebra Quilt Harbour", None);
        let removed = write(&mut store, "/docs/b.md", "Amber Violin Glacier", None);
        write(&mut store, "/docs/c.md", "Copper Meadow Lantern", None);
        assert!(found(&store, "Zebra Quilt Harbour") > 0);

        write(&mut store, "/docs/a.md", "New", Some(changed));
        assert_eq!(found(&store, "Zebra Quilt Harbour"), 0);
        store.drop_file(removed).expect("drop");
        assert_eq!(found(&store, "Amber Violin Glacier"), 0);
        store.remove_source(source).expect("remove");
        assert_eq!(found(&store, "Copper Meadow Lantern"), 0);
    }

    #[test]
    fn a_large_library_does_not_push_out_a_small_one() {
        let mut store = Store::open_memory().expect("open");
        let chat = store
            .ensure_source("/notes/docs", DEFAULT_WORKSPACE)
            .expect("source");
        let project = store.ensure_source("/app/docs", "p").expect("source");
        let mut write = |source: i64, path: &str, vector: Vec<f32>| {
            let chunk = Chunk {
                heading: String::new(),
                text: "release steps".to_owned(),
            };
            store
                .write_file(source, path, 1, 1, &[chunk], &[vector], "m", None)
                .expect("write");
        };
        for note in 0..20 {
            write(chat, &format!("/notes/docs/{note}.md"), vec![1.0, 0.0]);
        }
        write(project, "/app/docs/deploy.md", vec![0.6, 0.8]);

        let allowed = store.scope_ids("p").expect("scope");
        assert_eq!(allowed, [project]);
        let matrix = store.matrix("m").expect("matrix");
        let near = super::super::chunk::rank_chunks(&[1.0, 0.0], matrix, 5, &allowed);
        assert_eq!(near.len(), 1);
        let keyword = store.keyword_candidates("release", &allowed, 5);
        assert_eq!(keyword, [near[0].0]);
        // Both have a folder called "docs", and each finds its own.
        let named = |sources: &[i64]| store.resolve_source("docs", sources).expect("name");
        assert_eq!(named(&allowed), Some(project));
        assert_eq!(named(&[chat]), Some(chat));
        assert_eq!(named(&[chat, project]), None);
    }

    #[test]
    fn search_vectors_come_only_from_the_query_model() {
        let mut store = Store::open_memory().expect("open");
        let source = store
            .ensure_source("C:/docs", DEFAULT_WORKSPACE)
            .expect("source");
        let chunk = |text: &str| Chunk {
            heading: String::new(),
            text: text.to_owned(),
        };
        let mut write = |path: &str, vector: Vec<f32>, model: &str| {
            store
                .write_file(source, path, 1, 1, &[chunk(path)], &[vector], model, None)
                .expect("write");
        };
        write("C:/docs/old.md", vec![1.0, 0.0], "nomic");
        write("C:/docs/new.md", vec![0.0, 1.0], "mxbai");
        assert!(store.has_other_model("mxbai").expect("other"));
        let ids = |store: &mut Store, model: &str| store.matrix(model).expect("matrix").ids.len();
        assert_eq!(ids(&mut store, "mxbai"), 1);
        assert_eq!(ids(&mut store, "nomic"), 1);
        assert_eq!(ids(&mut store, "other"), 0);
    }

    /// The tables from when a path could be in the library only once.
    const OLD_TABLES: &str = "
      CREATE TABLE library_sources (id INTEGER PRIMARY KEY AUTOINCREMENT, path TEXT NOT NULL UNIQUE,
        added_at INTEGER NOT NULL, workspace_id TEXT);
      CREATE TABLE library_files (id INTEGER PRIMARY KEY AUTOINCREMENT,
        source_id INTEGER NOT NULL REFERENCES library_sources(id) ON DELETE CASCADE, path TEXT NOT NULL UNIQUE,
        mtime INTEGER NOT NULL, size INTEGER NOT NULL, chunks INTEGER NOT NULL DEFAULT 0, indexed_at INTEGER NOT NULL);
      CREATE TABLE library_chunks (id INTEGER PRIMARY KEY AUTOINCREMENT,
        file_id INTEGER NOT NULL REFERENCES library_files(id) ON DELETE CASCADE, position INTEGER NOT NULL,
        heading TEXT NOT NULL DEFAULT '', text TEXT NOT NULL, embedding BLOB NOT NULL);
      CREATE INDEX chunks_by_file ON library_chunks(file_id);
      CREATE TABLE library_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
      CREATE VIRTUAL TABLE library_search USING fts5(text, chunk_id UNINDEXED, source_id UNINDEXED);";

    #[test]
    fn an_old_library_keeps_every_row_and_takes_a_folder_in_a_second_project() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file = dir.path().join("library.db");
        let old = Connection::open(&file).expect("open");
        old.execute_batch(OLD_TABLES).expect("old tables");
        // Source 3 and file 9 were deleted, so their ids are used up.
        old.execute_batch(
            "ALTER TABLE library_files ADD COLUMN embed_model TEXT;
             INSERT INTO library_sources VALUES (1, '/docs', 5, NULL), (2, '/app', 6, 'p'), (3, '/gone', 7, 'p');
             INSERT INTO library_files VALUES (4, 1, '/docs/a.md', 11, 12, 1, 13, 'm'), (7, 2, '/app/b.md', 21, 22, 1, 23, 'm'),
               (9, 3, '/gone/c.md', 1, 1, 0, 1, 'm');
             INSERT INTO library_chunks VALUES (5, 4, 0, 'Terms', 'net thirty', x'0000803f'), (8, 7, 0, '', 'release steps', x'0000803f');
             INSERT INTO library_search (text, chunk_id, source_id) VALUES ('Terms net thirty', 5, 1), ('release steps', 8, 2);
             DELETE FROM library_files WHERE id = 9;
             DELETE FROM library_sources WHERE id = 3;",
        )
        .expect("old rows");
        drop(old);

        // The second start finds nothing left to change.
        drop(Store::open(&file).expect("first start"));
        let mut store = Store::open(&file).expect("second start");
        let sources = store.list_sources(None).expect("list");
        let kept: Vec<_> = sources
            .iter()
            .map(|row| {
                (
                    &row["id"],
                    &row["path"],
                    &row["addedAt"],
                    &row["workspaceId"],
                    &row["chunks"],
                )
            })
            .map(|row| json!(row))
            .collect();
        assert_eq!(
            kept,
            [
                json!([1, "/docs", 5, "default", 1]),
                json!([2, "/app", 6, "p", 1])
            ]
        );
        let files = store.existing_files(1).expect("files");
        let row = &files["/docs/a.md"];
        assert_eq!((row.id, row.mtime, row.size, row.chunks), (4, 11, 12, 1));
        assert_eq!(row.model.as_deref(), Some("m"));
        let passage = store.passage(5).expect("passage").expect("kept");
        assert_eq!(passage.2, "net thirty");
        assert_eq!(store.keyword_candidates("release", &[2], 5), [8]);
        assert_eq!(store.matrix("m").expect("matrix").ids, [5, 8]);

        let again = store.ensure_source("/docs", "p").expect("source");
        assert_eq!(again, 4);
        assert_eq!(store.scope_ids("p").expect("scope"), [2, 4]);
        let (file_id, _) = store
            .write_file(again, "/docs/a.md", 11, 12, &[], &[], "m", None)
            .expect("the same file in a second project");
        assert_eq!(file_id, 10);

        store.remove_source(1).expect("remove");
        assert!(store.passage(5).expect("passage").is_none());
        assert_eq!(store.existing_files(again).expect("files").len(), 1);
    }

    #[test]
    fn only_the_folders_of_deleted_projects_are_left_over() {
        let store = Store::open_memory().expect("open");
        let add = |workspace: &str| store.ensure_source("/docs", workspace).expect("source");
        let (_, gone, _) = (add(DEFAULT_WORKSPACE), add("gone"), add("here"));
        let left = |kept: &[&str]| {
            let kept: Vec<String> = kept.iter().map(|id| (*id).to_owned()).collect();
            store.sources_without_project(&kept).expect("left over")
        };
        assert_eq!(left(&[DEFAULT_WORKSPACE, "here"]), [gone]);
        assert!(left(&["here", "gone"]).is_empty());
        let of = |project: &str| store.sources_of_project(project).expect("sources");
        assert_eq!(of("gone"), [gone]);
        assert!(of(DEFAULT_WORKSPACE).is_empty() && of("").is_empty());
        // A new chat database lists Chat alone.
        assert!(left(&[DEFAULT_WORKSPACE]).is_empty());
        assert!(left(&[]).is_empty());
    }

    #[test]
    fn rows_from_before_the_model_column_take_the_stored_model() {
        let conn = Connection::open_in_memory().expect("open");
        conn.execute_batch(OLD_TABLES).expect("old schema");
        conn.execute_batch(
            "INSERT INTO library_sources (path, added_at) VALUES ('C:/docs', 0);
             INSERT INTO library_files (source_id, path, mtime, size, indexed_at) VALUES (1, 'C:/docs/a.md', 1, 1, 0);
             INSERT INTO library_meta (key, value) VALUES ('embed_model', 'mxbai');",
        )
        .expect("old rows");
        let store = Store::init(conn).expect("migrates");
        let files = store.existing_files(1).expect("files");
        assert_eq!(files["C:/docs/a.md"].model.as_deref(), Some("mxbai"));
    }

    #[test]
    fn a_projects_file_is_forgotten_by_its_exact_name() {
        let dir = tempfile::tempdir().expect("tempdir");
        let open = || Store::open(&dir.path().join("library.db")).expect("open");
        let mut store = open();
        let folder = dir.path().join("project-files").join("thesis");
        let names = ["interview.pdf", "my interview.pdf", "notes.md"];
        let mut fill = |root: &Path, workspace: &str| {
            let source = store
                .ensure_source(&root.to_string_lossy(), workspace)
                .expect("source");
            for name in names {
                let chunk = Chunk {
                    heading: String::new(),
                    text: format!("shade in {name}"),
                };
                let path = root.join(name);
                store
                    .write_file(
                        source,
                        &path.to_string_lossy(),
                        1,
                        1,
                        &[chunk],
                        &[vec![1.0]],
                        "m",
                        None,
                    )
                    .expect("write");
            }
        };
        fill(&folder, "thesis");
        fill(&dir.path().join("notes"), DEFAULT_WORKSPACE);
        drop(store);

        // After a restart, so what is asserted is what the file holds.
        let mut store = open();
        let found = |store: &Store, workspace: &str| {
            let scope = store.scope_ids(workspace).expect("scope");
            let hits = store.keyword_candidates("shade", &scope, 10).len();
            assert_eq!(store.indexed_names(workspace).expect("names").len(), hits);
            hits
        };
        for not_a_name in ["", ".", "thesis", "thesis/notes.md", "view.pdf", "Notes.md"] {
            let forgotten = store.forget("thesis", not_a_name).expect("forget");
            assert!(forgotten.is_empty(), "{not_a_name}");
        }
        assert_eq!(found(&store, "thesis"), 3);
        let forgotten = store.forget("thesis", "interview.pdf").expect("forget");
        assert_eq!(forgotten.len(), 1);
        let left = store.indexed_names("thesis").expect("names");
        assert_eq!(
            left,
            HashSet::from(["my interview.pdf".to_owned(), "notes.md".to_owned()])
        );

        drop(store);
        let store = open();
        assert_eq!(found(&store, "thesis"), 2);
        assert_eq!(found(&store, DEFAULT_WORKSPACE), 3);
    }

    #[test]
    fn a_project_scope_does_not_see_chat_sources() {
        let store = Store::open_memory().expect("open");
        store
            .ensure_source("C:/chat", DEFAULT_WORKSPACE)
            .expect("chat");
        store.ensure_source("C:/proj", "project-1").expect("proj");
        assert_eq!(store.scope_ids("project-1").expect("scope").len(), 1);
        assert_eq!(store.scope_ids("default").expect("scope").len(), 1);
    }
}
