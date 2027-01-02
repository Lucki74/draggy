//! The index: every file's definitions, the names it uses and its text in chunks, kept in SQLite. A file is read
//! again only when its size or modification time moved, and the file watcher can name the files that changed so a
//! refresh does not walk the tree.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use draggy_tools::ignored::walk;
use draggy_tools::plain_file;
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};

use crate::lang;

/// Directories that hold dependencies or build output, skipped even when no ignore file names them.
const SKIP_DIRS: &[&str] = &[
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "out",
    "__pycache__",
    ".git",
    ".venv",
    "venv",
    ".next",
    ".turbo",
    "coverage",
];
const GENERATED: &[&str] = &[
    ".min.js",
    ".min.css",
    ".d.ts",
    ".generated.",
    ".map",
    ".lock",
    "-lock.json",
    "-lock.yaml",
];
/// Files above this are skipped: they are data or bundles, not code anyone reads.
const MAX_BYTES: u64 = 512 * 1024;
/// A line this long means minified or generated text.
const MAX_LINE: usize = 2000;
/// A sanity bound for a folder that is a whole disk.
const MAX_FILES: usize = 100_000;
/// Lines per chunk of text for the content search.
pub(crate) const CHUNK_LINES: usize = 40;
/// A full walk catches changes the watcher missed, at most this often.
const WALK_EVERY: Duration = Duration::from_secs(600);

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("index: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("index: {0}")]
    Io(#[from] std::io::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

/// One definition as stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub path: String,
    pub name: String,
    pub kind: String,
    pub line: u32,
    /// The source line of the definition, trimmed.
    pub signature: String,
}

/// What a refresh did.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Refresh {
    pub indexed: usize,
    pub removed: usize,
    pub files: usize,
}

#[derive(Default)]
struct State {
    walked: Option<Instant>,
    dirty: HashSet<String>,
}

pub struct RepoIndex {
    root: PathBuf,
    /// Draggy's own data folder when it lies inside the root, relative to it. Nothing in it is read.
    kept_out: Option<String>,
    pub(crate) conn: Mutex<Connection>,
    state: Mutex<State>,
}

impl RepoIndex {
    /// Opens or creates the index of `root` in the database file `db`.
    pub fn open(root: &Path, db: &Path) -> Result<Self> {
        if let Some(parent) = db.parent() {
            fs::create_dir_all(parent)?;
        }
        Self::with(root, Connection::open(db)?)
    }

    /// An index that lives in memory, for tests and one-off sessions.
    pub fn in_memory(root: &Path) -> Result<Self> {
        Self::with(root, Connection::open_in_memory()?)
    }

    fn with(root: &Path, mut conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS files (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL, size INTEGER NOT NULL,
                 defs_from INTEGER, defs_to INTEGER, chunks_from INTEGER, chunks_to INTEGER);
             CREATE TABLE IF NOT EXISTS defs (path TEXT NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL,
                 line INTEGER NOT NULL, sig TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS defs_path ON defs(path);
             CREATE INDEX IF NOT EXISTS defs_name ON defs(name);
             CREATE TABLE IF NOT EXISTS refs (path TEXT NOT NULL, name TEXT NOT NULL, count INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS refs_path ON refs(path);
             CREATE VIRTUAL TABLE IF NOT EXISTS defs_fts USING fts5(words, path UNINDEXED, line UNINDEXED);
             CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(text, words, path UNINDEXED, line UNINDEXED);",
        )?;
        add_row_ranges(&mut conn)?;
        Ok(Self {
            root: root.to_path_buf(),
            kept_out: None,
            conn: Mutex::new(conn),
            state: Mutex::new(State::default()),
        })
    }

    /// Leaves `folder` and everything in it out of the index.
    pub fn without(mut self, folder: &Path) -> Self {
        self.kept_out = self.relative(&crate::dunce_canonical(folder));
        self
    }

    fn keeps_out(&self, path: &str) -> bool {
        self.kept_out
            .as_deref()
            .is_some_and(|out| Path::new(path).starts_with(out))
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Notes files the watcher saw change, as absolute paths or paths relative to the root. The next query reads them
    /// again instead of walking the tree.
    pub fn mark_dirty<I, P>(&self, paths: I)
    where
        I: IntoIterator<Item = P>,
        P: AsRef<Path>,
    {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        for path in paths {
            // The walk never enters these folders, so nothing in them can be indexed.
            if let Some(relative) = self.relative(path.as_ref())
                && !in_skipped_dir(&relative)
            {
                state.dirty.insert(relative);
            }
        }
    }

    fn relative(&self, path: &Path) -> Option<String> {
        let relative = if path.is_absolute() {
            path.strip_prefix(&self.root).ok()?
        } else {
            path
        };
        let text = relative.to_string_lossy().replace('\\', "/");
        let text = text.trim_start_matches("./").to_owned();
        (!text.is_empty()).then_some(text)
    }

    /// Brings the index up to date: a full walk the first time and every ten minutes, otherwise only the files the
    /// watcher named.
    pub fn ensure_fresh(&self) -> Result<()> {
        let (walk, dirty) = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let walk = state.walked.is_none_or(|at| at.elapsed() >= WALK_EVERY);
            (walk, std::mem::take(&mut state.dirty))
        };
        if walk {
            self.refresh()?;
        } else if !dirty.is_empty() {
            self.update(dirty)?;
        }
        Ok(())
    }

    /// Walks the whole tree and reads every file whose size or modification time moved.
    pub fn refresh(&self) -> Result<Refresh> {
        let found = self.walk();
        let known: HashMap<String, (i64, i64)> = {
            let conn = self
                .conn
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            let mut statement = conn.prepare("SELECT path, mtime, size FROM files")?;
            statement
                .query_map([], |row| {
                    Ok((row.get::<_, String>(0)?, (row.get(1)?, row.get(2)?)))
                })?
                .collect::<rusqlite::Result<_>>()?
        };
        let changed: Vec<&String> = found
            .iter()
            .filter(|(path, stamp)| known.get(*path) != Some(stamp))
            .map(|(path, _)| path)
            .collect();
        let gone: Vec<&String> = known
            .keys()
            .filter(|path| !found.contains_key(*path))
            .collect();
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let transaction = conn.transaction()?;
        for path in &gone {
            forget(&transaction, path)?;
        }
        let mut indexed = 0;
        for path in &changed {
            let (mtime, size) = found[*path];
            if index_file(&transaction, &self.root, path, mtime, size)? {
                indexed += 1;
            }
        }
        transaction.commit()?;
        drop(conn);
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        state.walked = Some(Instant::now());
        state.dirty.clear();
        Ok(Refresh {
            indexed,
            removed: gone.len(),
            files: found.len(),
        })
    }

    /// Reads again the files the watcher named, and drops the ones that are gone.
    fn update(&self, dirty: HashSet<String>) -> Result<()> {
        let mut conn = self
            .conn
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let transaction = conn.transaction()?;
        for path in dirty {
            match stamp(&self.root, &path).filter(|_| wanted(&path) && !self.keeps_out(&path)) {
                Some((mtime, size)) => {
                    let known: Option<(i64, i64)> = transaction
                        .query_row(
                            "SELECT mtime, size FROM files WHERE path = ?1",
                            [&path],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()?;
                    if known != Some((mtime, size)) {
                        index_file(&transaction, &self.root, &path, mtime, size)?;
                    }
                }
                _ => {
                    // A folder that went away takes its files with it.
                    forget(&transaction, &path)?;
                    // `0` follows `/` in ASCII, so this range is every path that starts with `folder/`.
                    let folder = path.trim_end_matches('/');
                    let inside: Vec<String> = transaction
                        .prepare_cached("SELECT path FROM files WHERE path >= ?1 AND path < ?2")?
                        .query_map([format!("{folder}/"), format!("{folder}0")], |row| {
                            row.get(0)
                        })?
                        .collect::<rusqlite::Result<_>>()?;
                    for path in inside {
                        if plain_file::below(&self.root, Path::new(&path)).is_none() {
                            forget(&transaction, &path)?;
                        }
                    }
                }
            }
        }
        transaction.commit()?;
        Ok(())
    }

    fn walk(&self) -> HashMap<String, (i64, i64)> {
        let mut found = HashMap::new();
        let walker = walk(&self.root, |entry| {
            let name = entry.file_name().to_str();
            let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
            !(is_dir && name.is_some_and(|name| SKIP_DIRS.contains(&name)))
        });
        for entry in walker.flatten() {
            if found.len() >= MAX_FILES {
                tracing::warn!(root = %self.root.display(), "repo map stops at {MAX_FILES} files");
                break;
            }
            if !entry.file_type().is_some_and(|kind| kind.is_file()) {
                continue;
            }
            let Some(path) = self.relative(entry.path()) else {
                continue;
            };
            if !wanted(&path) || self.keeps_out(&path) {
                continue;
            }
            if let Some(stamp) = stamp(&self.root, &path) {
                found.insert(path, stamp);
            }
        }
        found
    }

    /// Definitions whose name contains `query`, case ignored, at most `limit`.
    pub fn find(&self, query: &str, limit: usize) -> Result<Vec<Symbol>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let pattern = format!(
            "%{}%",
            query
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut statement = conn.prepare(
            "SELECT path, name, kind, line, sig FROM defs WHERE name LIKE ?1 ESCAPE '\\'
             ORDER BY (lower(name) = lower(?2)) DESC, length(name), path, line LIMIT ?3",
        )?;
        let rows = statement
            .query_map(params![pattern, query, limit as i64], symbol)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    /// Indexed files whose path contains `query`, case ignored, at most `limit`.
    pub fn find_files(&self, query: &str, limit: usize) -> Result<Vec<String>> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let pattern = format!(
            "%{}%",
            query
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        );
        let mut statement = conn
            .prepare("SELECT path FROM files WHERE path LIKE ?1 ESCAPE '\\' ORDER BY length(path), path LIMIT ?2")?;
        let rows = statement.query_map(params![pattern, limit as i64], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<Vec<String>>>()?)
    }

    /// How many files and definitions the index holds.
    pub fn counts(&self) -> Result<(usize, usize)> {
        let conn = self
            .conn
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        let files: i64 = conn.query_row("SELECT count(*) FROM files", [], |row| row.get(0))?;
        let defs: i64 = conn.query_row("SELECT count(*) FROM defs", [], |row| row.get(0))?;
        Ok((files as usize, defs as usize))
    }
}

pub(crate) fn symbol(row: &rusqlite::Row<'_>) -> rusqlite::Result<Symbol> {
    Ok(Symbol {
        path: row.get(0)?,
        name: row.get(1)?,
        kind: row.get(2)?,
        line: row.get(3)?,
        signature: row.get(4)?,
    })
}

fn in_skipped_dir(path: &str) -> bool {
    path.split('/').any(|part| SKIP_DIRS.contains(&part))
}

/// Whether a path is worth reading at all, by its name.
fn wanted(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    if in_skipped_dir(path) || GENERATED.iter().any(|mark| name.contains(mark)) {
        return false;
    }
    lang::grammar_of(path).is_some() || text_like(name)
}

/// Text files outside the parsed languages that the content search still reads.
fn text_like(name: &str) -> bool {
    let Some((_, extension)) = name.rsplit_once('.') else {
        return matches!(name, "Makefile" | "Dockerfile" | "Justfile");
    };
    matches!(
        extension.to_ascii_lowercase().as_str(),
        "md" | "mdx"
            | "txt"
            | "toml"
            | "yaml"
            | "yml"
            | "json"
            | "html"
            | "css"
            | "scss"
            | "sql"
            | "sh"
            | "ps1"
            | "vue"
            | "svelte"
            | "proto"
            | "graphql"
            | "xml"
            | "gradle"
            | "cmake"
            | "ini"
            | "cfg"
    )
}

/// None for a link as well, and for what lies in a linked folder: the walk does not follow one either.
fn stamp(root: &Path, path: &str) -> Option<(i64, i64)> {
    let metadata = plain_file::below(root, Path::new(path))?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    let mtime = metadata
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .map(|time| time.as_millis() as i64)
        .unwrap_or(0);
    Some((mtime, metadata.len() as i64))
}

/// Gives an index from an older version the row ranges `forget` deletes by, in one pass over its search tables.
fn add_row_ranges(conn: &mut Connection) -> Result<()> {
    let ranged = |conn: &Connection| {
        conn.query_row(
            "SELECT count(*) FROM pragma_table_info('files') WHERE name = 'chunks_to'",
            [],
            |row| row.get::<_, i64>(0),
        )
        .map(|columns| columns > 0)
    };
    if ranged(conn)? {
        return Ok(());
    }
    // Checked again under the write lock: another process may be opening the same index.
    let transaction = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
    if !ranged(&transaction)? {
        transaction.execute_batch(
            "ALTER TABLE files ADD COLUMN defs_from INTEGER;
             ALTER TABLE files ADD COLUMN defs_to INTEGER;
             ALTER TABLE files ADD COLUMN chunks_from INTEGER;
             ALTER TABLE files ADD COLUMN chunks_to INTEGER;
             UPDATE files SET defs_from = 0, defs_to = 0, chunks_from = 0, chunks_to = 0;
             UPDATE files SET defs_from = found.first, defs_to = found.last + 1
                 FROM (SELECT path, min(rowid) AS first, max(rowid) AS last FROM defs_fts GROUP BY path) AS found
                 WHERE files.path = found.path;
             UPDATE files SET chunks_from = found.first, chunks_to = found.last + 1
                 FROM (SELECT path, min(rowid) AS first, max(rowid) AS last FROM chunks_fts GROUP BY path) AS found
                 WHERE files.path = found.path;",
        )?;
    }
    transaction.commit()?;
    Ok(())
}

/// Drops everything the index holds of one file. Every indexed file has a row in `files`, so without one there is
/// nothing to drop.
fn forget(transaction: &rusqlite::Transaction<'_>, path: &str) -> Result<()> {
    type Rows = Option<Range<i64>>;
    let range = |row: &rusqlite::Row<'_>, from: usize| -> rusqlite::Result<Rows> {
        let bounds: (Option<i64>, Option<i64>) = (row.get(from)?, row.get(from + 1)?);
        Ok(bounds.0.zip(bounds.1).map(|(from, to)| from..to))
    };
    let known: Option<(Rows, Rows)> = transaction
        .prepare_cached(
            "SELECT defs_from, defs_to, chunks_from, chunks_to FROM files WHERE path = ?1",
        )?
        .query_row([path], |row| Ok((range(row, 0)?, range(row, 2)?)))
        .optional()?;
    let Some((defs, chunks)) = known else {
        return Ok(());
    };
    for (table, rows) in [("defs_fts", defs), ("chunks_fts", chunks)] {
        // FTS5 has no index on `path`. Only a row an older version wrote lacks its range and needs the scan.
        match rows {
            Some(rows) => transaction
                .prepare_cached(&format!(
                    "DELETE FROM {table} WHERE rowid >= ?1 AND rowid < ?2"
                ))?
                .execute([rows.start, rows.end])?,
            None => transaction.execute(&format!("DELETE FROM {table} WHERE path = ?1"), [path])?,
        };
    }
    for table in ["files", "defs", "refs"] {
        transaction
            .prepare_cached(&format!("DELETE FROM {table} WHERE path = ?1"))?
            .execute([path])?;
    }
    Ok(())
}

/// Grows the range of rows a file owns by the row just written. One transaction writes them, so they are consecutive.
fn own(rows: &mut Range<i64>, rowid: i64) {
    if rows.is_empty() {
        rows.start = rowid;
    }
    rows.end = rowid + 1;
}

/// Reads one file into the index. A file that turns out to be binary or minified is recorded with no content, so it
/// is not read again until it changes. Returns whether anything was indexed.
fn index_file(
    transaction: &rusqlite::Transaction<'_>,
    root: &Path,
    path: &str,
    mtime: i64,
    size: i64,
) -> Result<bool> {
    forget(transaction, path)?;
    transaction
        .prepare_cached(
            "INSERT INTO files (path, mtime, size, defs_from, defs_to, chunks_from, chunks_to)
             VALUES (?1, ?2, ?3, 0, 0, 0, 0)",
        )?
        .execute(params![path, mtime, size])?;
    let Ok(bytes) = plain_file::read_below(root, Path::new(path), MAX_BYTES) else {
        return Ok(false);
    };
    if bytes.iter().take(8192).any(|byte| *byte == 0) {
        return Ok(false);
    }
    let text = String::from_utf8_lossy(&bytes);
    let lines: Vec<&str> = text.lines().collect();
    if lines.iter().any(|line| line.len() > MAX_LINE) {
        return Ok(false);
    }
    let tags = lang::extract(path, &text);
    let mut uses: HashMap<&str, i64> = HashMap::new();
    let (mut def_rows, mut chunk_rows) = (0..0, 0..0);
    {
        let mut def = transaction.prepare_cached(
            "INSERT INTO defs (path, name, kind, line, sig) VALUES (?1, ?2, ?3, ?4, ?5)",
        )?;
        let mut words = transaction
            .prepare_cached("INSERT INTO defs_fts (words, path, line) VALUES (?1, ?2, ?3)")?;
        let mut seen = HashSet::new();
        for tag in &tags {
            if !tag.definition {
                *uses.entry(tag.name.as_str()).or_default() += 1;
                continue;
            }
            if !seen.insert((tag.name.as_str(), tag.line)) {
                continue;
            }
            let signature = lines
                .get(tag.line as usize - 1)
                .map(|line| clip(line.trim(), 160))
                .unwrap_or_default();
            def.execute(params![path, tag.name, tag.kind, tag.line, signature])?;
            words.execute(params![
                format!("{} {}", tag.name, split_words(&tag.name)),
                path,
                tag.line
            ])?;
            own(&mut def_rows, transaction.last_insert_rowid());
        }
        let mut reference = transaction
            .prepare_cached("INSERT INTO refs (path, name, count) VALUES (?1, ?2, ?3)")?;
        for (name, count) in &uses {
            reference.execute(params![path, name, count])?;
        }
        let mut chunk = transaction.prepare_cached(
            "INSERT INTO chunks_fts (text, words, path, line) VALUES (?1, ?2, ?3, ?4)",
        )?;
        for (index, window) in lines.chunks(CHUNK_LINES).enumerate() {
            let body = window.join("\n");
            if body.trim().is_empty() {
                continue;
            }
            chunk.execute(params![
                body,
                split_words(&body),
                path,
                (index * CHUNK_LINES + 1) as i64
            ])?;
            own(&mut chunk_rows, transaction.last_insert_rowid());
        }
    }
    transaction
        .prepare_cached(
            "UPDATE files SET defs_from = ?2, defs_to = ?3, chunks_from = ?4, chunks_to = ?5 WHERE path = ?1",
        )?
        .execute(params![
            path,
            def_rows.start,
            def_rows.end,
            chunk_rows.start,
            chunk_rows.end
        ])?;
    Ok(true)
}

pub(crate) fn clip(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_owned();
    }
    let mut out: String = text.chars().take(max).collect();
    out.push('…');
    out
}

/// The parts of camelCase and snake_case identifiers in `text`, lower case, so `useSessionStore` is found by
/// `session store`. Only identifiers that split are listed.
pub(crate) fn split_words(text: &str) -> String {
    let mut out = Vec::new();
    for word in text.split(|c: char| !c.is_alphanumeric() && c != '_') {
        let parts = identifier_parts(word);
        if parts.len() > 1 {
            out.extend(parts);
        }
    }
    out.join(" ")
}

pub(crate) fn identifier_parts(word: &str) -> Vec<String> {
    let mut parts = Vec::new();
    for piece in word.split('_').filter(|piece| !piece.is_empty()) {
        let chars: Vec<char> = piece.chars().collect();
        let mut start = 0;
        for index in 1..chars.len() {
            let boundary = (chars[index].is_uppercase() && chars[index - 1].is_lowercase())
                || (chars[index].is_uppercase()
                    && chars[index - 1].is_uppercase()
                    && chars.get(index + 1).is_some_and(|next| next.is_lowercase()))
                || (chars[index].is_ascii_digit() != chars[index - 1].is_ascii_digit());
            if boundary {
                parts.push(
                    chars[start..index]
                        .iter()
                        .collect::<String>()
                        .to_lowercase(),
                );
                start = index;
            }
        }
        parts.push(chars[start..].iter().collect::<String>().to_lowercase());
    }
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identifiers_split_into_words() {
        assert_eq!(
            identifier_parts("useSessionStore"),
            ["use", "session", "store"]
        );
        assert_eq!(identifier_parts("HTTPServer"), ["http", "server"]);
        assert_eq!(
            identifier_parts("load_v2_config"),
            ["load", "v", "2", "config"]
        );
        assert_eq!(split_words("fn run() { parseHeader(x) }"), "parse header");
    }

    #[test]
    fn names_filter_out_bundles_and_dependencies() {
        assert!(wanted("src/main.rs"));
        assert!(wanted("README.md"));
        assert!(!wanted("node_modules/a/index.js"));
        assert!(!wanted("dist/app.min.js"));
        assert!(!wanted("types/index.d.ts"));
        assert!(!wanted("assets/logo.png"));
    }

    fn write(root: &Path, path: &str, text: &str) {
        let full = root.join(path);
        fs::create_dir_all(full.parent().unwrap()).unwrap();
        fs::write(full, text).unwrap();
    }

    fn code(name: &str) -> String {
        format!("pub fn {name}() {{\n    helper_call();\n}}\n").repeat(30)
    }

    fn project() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for (path, name) in [
            ("foo/one.rs", "first_thing"),
            ("foo/deep/two.rs", "second_thing"),
            ("foobar/three.rs", "third_thing"),
            ("foo.d/four.rs", "fourth_thing"),
            ("foo0/five.rs", "fifth_thing"),
            ("f_o/six.rs", "sixth_thing"),
        ] {
            write(dir.path(), path, &code(name));
        }
        write(
            dir.path(),
            "notes.md",
            "The refund window is thirty days.\n",
        );
        write(dir.path(), "empty.txt", "");
        write(dir.path(), "binary.txt", "\0\0");
        dir
    }

    /// Every row of the five tables, sorted, without the row ids the order of indexing decides.
    fn tables(index: &RepoIndex) -> Vec<String> {
        let conn = index.conn.lock().unwrap();
        let mut rows = Vec::new();
        for (table, columns) in [
            ("files", "path, mtime, size"),
            ("defs", "path, name, kind, line, sig"),
            ("refs", "path, name, count"),
            ("defs_fts", "path, line, words"),
            ("chunks_fts", "path, line, text, words"),
        ] {
            let mut statement = conn
                .prepare(&format!("SELECT json_array({columns}) FROM {table}"))
                .unwrap();
            rows.extend(
                statement
                    .query_map([], |row| {
                        Ok(format!("{table} {}", row.get::<_, String>(0)?))
                    })
                    .unwrap()
                    .map(|row| row.unwrap()),
            );
        }
        rows.sort();
        rows
    }

    /// The index holds what a new one of the same tree would, and its search tables are sound.
    fn assert_like_new(index: &RepoIndex) {
        let new = RepoIndex::in_memory(index.root()).unwrap();
        new.refresh().unwrap();
        assert_eq!(tables(index), tables(&new));
        let conn = index.conn.lock().unwrap();
        conn.execute_batch(
            "INSERT INTO defs_fts(defs_fts) VALUES ('integrity-check');
             INSERT INTO chunks_fts(chunks_fts) VALUES ('integrity-check');",
        )
        .unwrap();
    }

    fn update(index: &RepoIndex, paths: &[&str]) {
        index.mark_dirty(paths);
        index.ensure_fresh().unwrap();
    }

    fn search_paths(index: &RepoIndex, query: &str) -> Vec<String> {
        let hits = index.search(query, 20, None).unwrap();
        hits.into_iter().map(|hit| hit.path).collect()
    }

    #[test]
    fn a_first_index_fills_every_table_and_a_second_walk_changes_nothing() {
        let dir = project();
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        assert_eq!(index.refresh().unwrap().files, 9);
        let first = tables(&index);
        for table in ["files ", "defs ", "refs ", "defs_fts ", "chunks_fts "] {
            assert!(first.iter().any(|row| row.starts_with(table)), "{table}");
        }
        assert_eq!(index.refresh().unwrap().indexed, 0);
        assert_eq!(tables(&index), first);
    }

    #[test]
    fn an_edit_replaces_only_its_own_rows() {
        let dir = project();
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        index.refresh().unwrap();
        // Shorter, longer, without content and back, so the rows move each time.
        for text in [
            "pub fn renamed_thing() {}\n".to_owned(),
            code("renamed_thing").repeat(3),
            "\0".to_owned(),
            code("renamed_thing"),
        ] {
            write(dir.path(), "foo/one.rs", &text);
            update(&index, &["foo/one.rs"]);
            assert_like_new(&index);
        }
        assert!(index.find("first_thing", 5).unwrap().is_empty());
        assert!(search_paths(&index, "first").is_empty());
        assert_eq!(search_paths(&index, "renamed_thing")[0], "foo/one.rs");
    }

    #[test]
    fn ignored_paths_leave_the_index_alone_and_do_not_wait_for_a_query() {
        let dir = project();
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        index.refresh().unwrap();
        let before = tables(&index);
        for path in [
            "node_modules/dep/index.js",
            ".git/index",
            "target/debug/main.rs",
            "foo/node_modules/dep/index.js",
        ] {
            write(dir.path(), path, "function hidden() {}\n");
            index.mark_dirty([path]);
            index.mark_dirty([dir.path().join(path)]);
        }
        assert!(index.state.lock().unwrap().dirty.is_empty());
        update(&index, &["logo.png", "never/was/here.rs", "types/a.d.ts"]);
        assert_eq!(tables(&index), before);

        // Only whole folder names are skipped.
        write(dir.path(), "targets/seven.rs", &code("seventh_thing"));
        update(&index, &["targets/seven.rs"]);
        assert_eq!(index.find("seventh_thing", 1).unwrap().len(), 1);
        assert_like_new(&index);
    }

    #[test]
    fn a_folder_renamed_to_an_ignored_name_leaves_the_index() {
        let dir = project();
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        index.refresh().unwrap();
        fs::rename(dir.path().join("foo"), dir.path().join("build")).unwrap();
        update(&index, &["foo", "build", "build/one.rs"]);
        assert!(index.find("first_thing", 5).unwrap().is_empty());
        assert_like_new(&index);
    }

    #[test]
    fn rows_from_a_folder_ignored_since_go_with_the_first_query() {
        let dir = project();
        let db = dir.path().join(".cache/map.db");
        let index = RepoIndex::open(dir.path(), &db).unwrap();
        index.refresh().unwrap();
        // As a version that did not skip this folder yet would have left it.
        index
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE files SET path = 'vendor/one.rs' WHERE path = 'foo/one.rs';
                 UPDATE defs SET path = 'vendor/one.rs' WHERE path = 'foo/one.rs';
                 UPDATE refs SET path = 'vendor/one.rs' WHERE path = 'foo/one.rs';
                 UPDATE defs_fts SET path = 'vendor/one.rs' WHERE path = 'foo/one.rs';
                 UPDATE chunks_fts SET path = 'vendor/one.rs' WHERE path = 'foo/one.rs';",
            )
            .unwrap();
        drop(index);
        write(dir.path(), ".gitignore", "foobar/\n");
        let again = RepoIndex::open(dir.path(), &db).unwrap();
        update(&again, &["vendor/one.rs"]);
        assert!(again.find_files("vendor", 5).unwrap().is_empty());
        assert!(again.find_files("foobar", 5).unwrap().is_empty());
        assert_like_new(&again);
    }

    #[test]
    fn a_deleted_folder_takes_only_its_own_files() {
        let dir = project();
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        index.refresh().unwrap();
        // A folder that still stands keeps its files, whatever the watcher says of it.
        update(&index, &["foo"]);
        assert_like_new(&index);

        // A neighbour deleted without an event stays until it is named, or the range was too wide.
        fs::remove_dir_all(dir.path().join("foo")).unwrap();
        fs::remove_dir_all(dir.path().join("foo0")).unwrap();
        update(&index, &["foo/"]);
        assert_eq!(
            index.find_files(".rs", 10).unwrap(),
            [
                "f_o/six.rs",
                "foo0/five.rs",
                "foo.d/four.rs",
                "foobar/three.rs"
            ]
        );
        update(&index, &["foo0"]);
        fs::remove_file(dir.path().join("notes.md")).unwrap();
        update(&index, &["notes.md"]);
        assert!(search_paths(&index, "refund window").is_empty());
        assert_like_new(&index);
    }

    /// The walk leaves links out, so a changed one must not get in either.
    #[cfg(unix)]
    #[test]
    fn a_link_is_not_read_whoever_names_it() {
        let dir = project();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "far.rs", &code("far_thing"));
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        index.refresh().unwrap();
        let link = |to: &Path, name: &str| {
            std::os::unix::fs::symlink(to, dir.path().join(name)).unwrap();
        };
        link(&outside.path().join("far.rs"), "link.rs");
        link(outside.path(), "folder");
        update(&index, &["link.rs", "folder", "folder/far.rs"]);
        assert!(index.find("far_thing", 5).unwrap().is_empty());
        assert_like_new(&index);

        // A file that a link takes the place of leaves the index.
        fs::remove_file(dir.path().join("foo/one.rs")).unwrap();
        link(&outside.path().join("far.rs"), "foo/one.rs");
        update(&index, &["foo/one.rs"]);
        assert!(index.find("first_thing", 5).unwrap().is_empty());
        assert_like_new(&index);
    }

    /// The walk names a file first and it is read later, so its folder may be a link by then.
    #[cfg(unix)]
    #[test]
    fn a_folder_that_becomes_a_link_before_the_read_is_not_followed() {
        let dir = project();
        let outside = tempfile::tempdir().unwrap();
        write(outside.path(), "one.rs", &code("far_thing"));
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        let (mtime, size) = stamp(&index.root, "foo/one.rs").unwrap();
        fs::rename(dir.path().join("foo"), dir.path().join("moved")).unwrap();
        std::os::unix::fs::symlink(outside.path(), dir.path().join("foo")).unwrap();
        {
            let mut conn = index.conn.lock().unwrap();
            let transaction = conn.transaction().unwrap();
            let read = index_file(&transaction, &index.root, "foo/one.rs", mtime, size);
            assert!(!read.unwrap());
            transaction.commit().unwrap();
        }
        assert!(index.find("far_thing", 5).unwrap().is_empty());
    }

    #[test]
    fn an_index_from_an_older_version_keeps_its_rows() {
        let dir = project();
        let db = dir.path().join(".cache/map.db");
        let index = RepoIndex::open(dir.path(), &db).unwrap();
        index.refresh().unwrap();
        let before = tables(&index);
        drop(index);
        let old = Connection::open(&db).unwrap();
        for column in ["defs_from", "defs_to", "chunks_from", "chunks_to"] {
            old.execute_batch(&format!("ALTER TABLE files DROP COLUMN {column}"))
                .unwrap();
        }
        drop(old);

        let index = RepoIndex::open(dir.path(), &db).unwrap();
        assert_eq!(tables(&index), before);
        assert_eq!(index.refresh().unwrap().indexed, 0);
        let unranged: i64 = index
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT count(*) FROM files WHERE defs_from IS NULL OR defs_to IS NULL
                     OR chunks_from IS NULL OR chunks_to IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(unranged, 0);
        write(dir.path(), "foo/one.rs", "pub fn renamed_thing() {}\n");
        write(dir.path(), "empty.txt", "no longer empty\n");
        fs::remove_dir_all(dir.path().join("foobar")).unwrap();
        update(&index, &["foo/one.rs", "empty.txt", "foobar"]);
        assert_like_new(&index);
    }

    #[test]
    fn a_row_an_older_version_wrote_since_is_replaced_whole() {
        let dir = project();
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        index.refresh().unwrap();
        // An older version names only the first three columns, so the ranges it leaves are null.
        index
            .conn
            .lock()
            .unwrap()
            .execute_batch(
                "UPDATE files SET defs_from = NULL, defs_to = NULL, chunks_from = NULL, chunks_to = NULL
                 WHERE path IN ('foo/one.rs', 'foobar/three.rs')",
            )
            .unwrap();
        write(dir.path(), "foo/one.rs", "pub fn renamed_thing() {}\n");
        fs::remove_file(dir.path().join("foobar/three.rs")).unwrap();
        update(&index, &["foo/one.rs", "foobar/three.rs"]);
        assert_like_new(&index);
    }
}
