//! draggy-storage: chats, blobs, workspaces, checkpoints, statistics and settings in the SQLite file Electron-era builds wrote.
//! Schema changes are additive, so the last Electron release can still open a database this crate wrote.

mod background_check;
mod blobs;
mod chat_writes;
mod chats;
mod checkpoints;
mod columns;
mod draft_files;
mod export;
pub mod held;
mod import;
mod js;
mod kv;
pub use kv::{read_value, try_read_value};
mod metrics;
mod migrate;
pub mod onboarding;
mod queues;
mod recovery;
mod research;
mod research_deletes;
mod research_library;
mod schema;
mod scrub;
mod search_index;
pub mod secrets;
mod videos;
mod workspaces;

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use background_check::BackgroundCheck;
use recovery::Depth;
use rusqlite::Connection;

pub use chat_writes::{ChatMetaPatch, MessagesSave, PlacedMessage, TurnStateSave};
pub use chats::{Attachment, Chat, ChatSummary, ListedChat, Message, SearchHit, Stats};
pub use checkpoints::{Checkpoint, CheckpointInput};
pub use draft_files::{DraftFile, KeptFile, KeptFiles};
pub use export::{SESSION_FORMAT, SESSION_VERSION, SessionExport, sha256_hex};
pub use import::SessionImportError;
pub use metrics::{Metric, MetricGroup, MetricInput, MetricSummary, MetricUnit};
pub use queues::StoredQueueItem;
pub use research::{
    NoteSave, ResearchEventRow, RunHeaderSave, RunHit, RunSave, RunSummary, SavedRun, SourceSave,
    hash_text, retention_days, to_match,
};
pub use research_library::LIBRARY_COPIED_KEY;
pub use schema::SCHEMA_VERSION;
pub use videos::{StoredVideoIndex, VIDEO_REF_PREFIX, video_hash_of};
pub use workspaces::{DEFAULT_WORKSPACE_ID, Workspace, WorkspaceKind, read_projects};

/// A failed call. The two refusals keep their exact messages.
#[derive(Debug, thiserror::Error)]
pub enum StorageError {
    #[error("database error: {0}")]
    Sql(#[from] rusqlite::Error),
    #[error("file error: {0}")]
    Io(#[from] std::io::Error),
    #[error("The attachment \"{name}\" could not be read: {error}")]
    AttachmentUnread { name: String, error: std::io::Error },
    #[error("archive error: {0}")]
    Zip(#[from] zip::result::ZipError),
    #[error("stored JSON could not be read: {0}")]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    SessionImport(#[from] SessionImportError),
    #[error("A workspace needs an id.")]
    WorkspaceIdMissing,
    #[error("The default workspace cannot be removed.")]
    DefaultWorkspace,
    #[error("A turn needs a model.")]
    MetricModelMissing,
    #[error("A message needs a role.")]
    MessageRoleMissing,
    #[error("A message role must be text or a number.")]
    MessageRoleInvalid,
    #[error("A chat needs a list of messages.")]
    MessagesMissing,
    /// The reference's refusal once the database is closed; the window sees it as a refused or empty answer.
    #[error("The chat database is not open.")]
    Closed,
    #[error(
        "the chat database has schema version {found}, newer than the {known} this build reads"
    )]
    NewerSchema { found: f64, known: i64 },
}

impl StorageError {
    /// Whether SQLite itself found the file damaged. Only this sets a database aside; a lock, a refused
    /// write or a full disk leaves it where it is.
    pub fn is_damage(&self) -> bool {
        matches!(
            self,
            Self::Sql(rusqlite::Error::SqliteFailure(failure, _))
                if matches!(failure.code, rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase)
        )
    }
}

/// How long an open waits for another writer to let go of the database, rusqlite's own default.
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// An open database. Methods take `&self`; calls are serialised on one connection, except for a long delete.
pub struct Storage {
    // Before the connection, so a drop stops the check first and the last close still folds the journal in.
    background_check: Mutex<Option<BackgroundCheck>>,
    conn: Mutex<Connection>,
    /// Held by every write, and always taken before `conn`.
    writing: Mutex<()>,
    db_path: PathBuf,
    blob_dir: PathBuf,
    closed: AtomicBool,
    set_aside: Option<PathBuf>,
    gone_chats: research_deletes::GoneChats,
}

/// An existing database after the open steps, before the usability verdict decides whether to keep it.
struct Opened {
    conn: Connection,
    schema_before: Option<f64>,
    usable: bool,
}

impl Storage {
    /// The data folder, which holds `draggy.db`.
    pub fn folder(&self) -> &Path {
        self.blob_dir.parent().unwrap_or(&self.blob_dir)
    }

    /// Opens `draggy.db` under `user_data`, creating it if needed. A file SQLite finds damaged is set aside
    /// as `draggy.db.corrupt-<time>` and a fresh one is started with whatever could be rescued from it.
    /// Any other failure, and a schema newer than this build, is returned with the file left as it was.
    pub fn open(user_data: &Path) -> Result<Self, StorageError> {
        Self::open_and_check_after(user_data, background_check::DELAY)
    }

    /// Opens after a check of the tables alone, then checks the whole file once `delay` has passed. The whole
    /// file is checked first instead when the last run did not end cleanly or had found damage.
    fn open_and_check_after(user_data: &Path, delay: Duration) -> Result<Self, StorageError> {
        Self::open_waiting(user_data, delay, BUSY_TIMEOUT)
    }

    /// `open_and_check_after`, giving up on a database another writer holds after `busy_timeout`.
    fn open_waiting(
        user_data: &Path,
        delay: Duration,
        busy_timeout: Duration,
    ) -> Result<Self, StorageError> {
        let db_path = user_data.join("draggy.db");
        let blob_dir = user_data.join("blobs");
        std::fs::create_dir_all(&blob_dir)?;

        let finished = recovery::finish(&db_path)?;
        let depth = background_check::depth_needed(&db_path);
        let (mut conn, schema_before, set_aside) = match open_existing(
            &db_path,
            depth,
            busy_timeout,
        ) {
            Ok(Opened {
                conn,
                schema_before,
                usable: true,
            }) => (conn, schema_before, finished),
            Ok(Opened { conn, .. }) => {
                drop(conn);
                let (conn, kept) = recovery::rebuild(&db_path)?;
                (conn, None, Some(kept))
            }
            Err(error) if error.is_damage() => {
                tracing::warn!(target: "storage.open", error = %error, "the database is damaged");
                let (conn, kept) = recovery::rebuild(&db_path)?;
                (conn, None, Some(kept))
            }
            Err(error) => {
                tracing::error!(target: "storage.open", error = %error, "could not open the database; it is left as it is");
                return Err(error);
            }
        };

        background_check::clear_mark(&db_path);
        scrub::overwrite_deleted(&conn, true)?;

        let migrated = set_aside.is_none()
            && schema_before.is_some_and(|version| version < SCHEMA_VERSION as f64);
        // After either path: a new file has no rows, and a rebuilt one lacks the default workspace if its table was lost.
        if let Err(error) = workspaces::ensure_default(&conn) {
            tracing::error!(target: "storage.open", error = %error, "could not prepare the default workspace");
        }
        if let Err(error) = search_index::ensure_content_index(&conn) {
            tracing::error!(target: "storage.open", error = %error, "could not index the search rows by message");
        }
        if let Err(error) = search_index::finish_all(&mut conn) {
            tracing::error!(target: "storage.open", error = %error, "could not index the messages a crash left out");
        }
        let version = migrate::schema_version(&conn).unwrap_or_else(|error| {
            tracing::warn!(target: "storage.open", error = %error, "could not read the schema version");
            None
        });
        tracing::info!(target: "storage.open", schema_version = ?version, migrated, "storage opened");

        if let Err(error) = blobs::remove_unfinished(&blob_dir) {
            tracing::warn!(target: "storage.open", error = %error, "could not look for unfinished copies");
        }

        let background_check = if depth == Depth::Tables && set_aside.is_none() {
            BackgroundCheck::start(&db_path, delay)
                .inspect_err(|error| {
                    tracing::warn!(target: "storage.open", error = %error, "could not start the background check");
                })
                .ok()
        } else {
            None
        };

        Ok(Self {
            background_check: Mutex::new(background_check),
            conn: Mutex::new(conn),
            writing: Mutex::default(),
            db_path,
            blob_dir,
            closed: AtomicBool::new(false),
            set_aside,
            gone_chats: research_deletes::GoneChats::since_now(),
        })
    }

    /// Where the damaged database was moved when this open had to start a fresh one.
    pub fn set_aside(&self) -> Option<&Path> {
        self.set_aside.as_deref()
    }

    /// Closes the database and releases its file. Every later call is refused with `StorageError::Closed`,
    /// since a save from the window can still arrive once quitting has begun.
    pub fn close(&self) {
        drop(
            self.background_check
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take(),
        );
        let _writing = self.writing();
        let mut conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(placeholder) = Connection::open_in_memory() {
            drop(std::mem::replace(&mut *conn, placeholder));
        }
    }

    /// Whether `close` has run. Calls made after it never reach the connection.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::SeqCst)
    }

    /// Refuses a call once closed, before any argument is checked, as the reference's closed answer comes first.
    fn ensure_open(&self) -> Result<(), StorageError> {
        self.lock().map(drop)
    }

    /// The connection, refused once closed. The flag is read under the lock, so a call that waited on a
    /// closing one cannot reach the placeholder connection that replaces it.
    fn lock(&self) -> Result<MutexGuard<'_, Connection>, StorageError> {
        let conn = self.conn.lock().unwrap_or_else(PoisonError::into_inner);
        if self.closed.load(Ordering::SeqCst) {
            return Err(StorageError::Closed);
        }
        Ok(conn)
    }

    /// Runs one write on the connection. A failure is logged once with its operation, then returned, as the
    /// reference's write wrapper logs and rethrows.
    fn write<T>(
        &self,
        op: &str,
        run: impl FnOnce(&mut Connection) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let _writing = self.writing();
        let mut conn = self.lock()?;
        logged(op, run(&mut conn))
    }

    /// Runs a write that can take seconds on a connection of its own. Reads go on meanwhile and see nothing of it
    /// before it is committed; other writes wait.
    fn write_beside<T>(
        &self,
        op: &str,
        run: impl FnOnce(&mut Connection) -> Result<T, StorageError>,
    ) -> Result<T, StorageError> {
        let writing = self.writing();
        self.ensure_open()?;
        let mut conn = Connection::open(&self.db_path)?;
        conn.busy_timeout(BUSY_TIMEOUT)?;
        conn.execute_batch("PRAGMA foreign_keys = ON; PRAGMA wal_autocheckpoint = 0")?;
        scrub::overwrite_deleted(&conn, true)?;
        let result = logged(op, run(&mut conn));
        drop(writing);
        // Folding a large write into the file takes as long as the write itself, so nobody waits for that.
        if let Err(error) = conn.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |_| Ok(())) {
            tracing::warn!(target: "storage.write", op, error = %error, "the journal is folded in later");
        }
        result
    }

    fn writing(&self) -> MutexGuard<'_, ()> {
        self.writing.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn logged<T>(op: &str, result: Result<T, StorageError>) -> Result<T, StorageError> {
    if let Err(error) = &result {
        tracing::error!(target: "storage.write", op, code = error_code(error), error = %error, "write failed");
    }
    result
}

/// The SQLite code behind a failed statement, or nothing for a failure that is not from SQLite.
fn error_code(error: &StorageError) -> String {
    match error {
        StorageError::Sql(rusqlite::Error::SqliteFailure(failure, _)) => {
            format!("{:?}", failure.code)
        }
        _ => String::new(),
    }
}

fn open_existing(
    db_path: &Path,
    depth: Depth,
    busy_timeout: Duration,
) -> Result<Opened, StorageError> {
    let mut conn = Connection::open(db_path)?;
    conn.busy_timeout(busy_timeout)?;
    // Read before the schema statements touch the file. An error here (no kv table yet) is met again below.
    if let Ok(Some(found)) = migrate::schema_version(&conn)
        && found > SCHEMA_VERSION as f64
    {
        return Err(StorageError::NewerSchema {
            found,
            known: SCHEMA_VERSION,
        });
    }
    conn.execute_batch(schema::SCHEMA)?;
    let schema_before = migrate::schema_version(&conn)?;
    migrate::migrate(&mut conn)?;
    migrate::ensure_columns(&conn)?;
    let usable = recovery::is_usable(&conn, depth)?;
    Ok(Opened {
        conn,
        schema_before,
        usable,
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_database_another_writer_holds_during_an_upgrade_is_left_in_place() {
        let dir = tempfile::tempdir().expect("temp dir");
        let chat: Chat = serde_json::from_value(json!({
            "id": "keep",
            "title": "Chat keep",
            "updatedAt": 1000,
            "messages": [{"id": "m1", "role": "user", "content": "important message"}]
        }))
        .expect("a chat deserialises");
        let store = Storage::open(dir.path()).expect("open");
        store.save_chat(&chat).expect("save");
        drop(store);
        let holder = Connection::open(dir.path().join("draggy.db")).expect("holder");
        holder
            .execute_batch("ALTER TABLE chats DROP COLUMN plan")
            .expect("drop a column a later build added");
        holder
            .execute_batch(
                "BEGIN IMMEDIATE; UPDATE kv SET value = value WHERE key = 'schema_version'",
            )
            .expect("hold the write lock");

        let refused = Storage::open_waiting(
            dir.path(),
            background_check::DELAY,
            Duration::from_millis(250),
        )
        .err()
        .expect("the locked open is refused");

        assert!(!refused.is_damage(), "a lock is not damage: {refused}");
        let set_aside = std::fs::read_dir(dir.path())
            .expect("read the folder")
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .any(|name| name.contains(".corrupt-"));
        assert!(!set_aside, "nothing set aside");
        holder
            .execute_batch("COMMIT")
            .expect("the holder still commits");
        let store = Storage::open(dir.path()).expect("opens once the lock is gone");
        assert_eq!(store.load_chats().expect("chats load").len(), 1);
    }

    #[test]
    fn a_save_during_a_delete_that_outlasts_the_busy_wait_still_lands() {
        let dir = tempfile::tempdir().expect("temp dir");
        let wait = Duration::from_millis(50);
        let storage =
            Storage::open_waiting(dir.path(), background_check::DELAY, wait).expect("open");
        storage.set_value("a", "old").expect("saves");
        let (started, running) = std::sync::mpsc::channel();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                storage.write_beside("test", |conn| {
                    let tx = conn.transaction()?;
                    tx.execute("DELETE FROM kv WHERE key = 'a'", [])?;
                    started.send(()).expect("the test waits");
                    std::thread::sleep(wait * 6);
                    Ok(tx.commit()?)
                })
            });
            running.recv().expect("starts");
            let read = storage.get_value("a").expect("reads meanwhile");
            assert_eq!(read.as_deref(), Some("old"), "before the commit");
            storage.set_value("b", "new").expect("waits its turn");
        });
        assert_eq!(storage.get_value("a").expect("reads"), None);
        assert_eq!(
            storage.get_value("b").expect("reads").as_deref(),
            Some("new")
        );
    }
}
