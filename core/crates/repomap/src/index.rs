//! The index: every file's definitions, the names it uses and its text in chunks, kept in SQLite. A file is read
//! again only when its size or modification time moved, and the file watcher can name the files that changed so a
//! refresh does not walk the tree.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, UNIX_EPOCH};

use ignore::WalkBuilder;
use rusqlite::{Connection, OptionalExtension, params};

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

    fn with(root: &Path, conn: Connection) -> Result<Self> {
        conn.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=NORMAL;
             CREATE TABLE IF NOT EXISTS files (path TEXT PRIMARY KEY, mtime INTEGER NOT NULL, size INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS defs (path TEXT NOT NULL, name TEXT NOT NULL, kind TEXT NOT NULL,
                 line INTEGER NOT NULL, sig TEXT NOT NULL);
             CREATE INDEX IF NOT EXISTS defs_path ON defs(path);
             CREATE INDEX IF NOT EXISTS defs_name ON defs(name);
             CREATE TABLE IF NOT EXISTS refs (path TEXT NOT NULL, name TEXT NOT NULL, count INTEGER NOT NULL);
             CREATE INDEX IF NOT EXISTS refs_path ON refs(path);
             CREATE VIRTUAL TABLE IF NOT EXISTS defs_fts USING fts5(words, path UNINDEXED, line UNINDEXED);
             CREATE VIRTUAL TABLE IF NOT EXISTS chunks_fts USING fts5(text, words, path UNINDEXED, line UNINDEXED);",
        )?;
        Ok(Self {
            root: root.to_path_buf(),
            kept_out: None,
            conn: Mutex::new(conn),
            state: Mutex::new(State::default()),
        })
    }

    /// Leaves `folder` and everything in it out of the index.
    pub fn without(mut self, folder: &Path) -> Self {
        let folder = std::fs::canonicalize(folder).unwrap_or_else(|_| folder.to_path_buf());
        self.kept_out = self.relative(&folder);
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
            if let Some(relative) = self.relative(path.as_ref()) {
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
            let full = self.root.join(&path);
            match stamp(&full).filter(|_| wanted(&path) && !self.keeps_out(&path)) {
                Some((mtime, size)) if full.is_file() => {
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
                    let prefix = format!("{}/%", path.trim_end_matches('/'));
                    let inside: Vec<String> = transaction
                        .prepare("SELECT path FROM files WHERE path LIKE ?1")?
                        .query_map([&prefix], |row| row.get(0))?
                        .collect::<rusqlite::Result<_>>()?;
                    for path in inside {
                        if !self.root.join(&path).exists() {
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
        let walker = WalkBuilder::new(&self.root)
            .hidden(true)
            .git_ignore(true)
            .git_exclude(true)
            .require_git(false)
            .filter_entry(|entry| {
                let skipped = entry.file_type().is_some_and(|kind| kind.is_dir())
                    && entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| SKIP_DIRS.contains(&name));
                !skipped
            })
            .build();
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
            if let Some(stamp) = stamp(entry.path()) {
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

/// Whether a path is worth reading at all, by its name.
fn wanted(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    if path.split('/').any(|part| SKIP_DIRS.contains(&part))
        || GENERATED.iter().any(|mark| name.contains(mark))
    {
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

fn stamp(path: &Path) -> Option<(i64, i64)> {
    let metadata = fs::metadata(path).ok()?;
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

fn forget(transaction: &rusqlite::Transaction<'_>, path: &str) -> Result<()> {
    for table in ["files", "defs", "refs", "defs_fts", "chunks_fts"] {
        transaction.execute(&format!("DELETE FROM {table} WHERE path = ?1"), [path])?;
    }
    Ok(())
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
    transaction.execute(
        "INSERT INTO files (path, mtime, size) VALUES (?1, ?2, ?3)",
        params![path, mtime, size],
    )?;
    let Ok(bytes) = fs::read(root.join(path)) else {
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
        }
    }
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
}
