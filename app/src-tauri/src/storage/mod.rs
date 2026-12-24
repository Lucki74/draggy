//! The chat database and what lives beside it, opened once at startup and shared through `AppState`.

pub mod backfill;
pub mod checkpoints;
pub mod onboarding;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use draggy_diagnostics::Diagnostics;
use draggy_storage::{Storage, StorageError};
use rusqlite::{Connection, ErrorCode, OpenFlags};
use serde_json::{Value, json};

/// A chat folder id: ASCII word characters and dashes.
pub fn is_chat_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

pub struct Db {
    storage: Option<Arc<Storage>>,
    data_dir: PathBuf,
    show_setup: AtomicBool,
    notice: Option<Value>,
}

impl Db {
    /// Opens the database, recovers unrecorded metric turns and decides whether setup shows. A database
    /// that will not open is logged, left as it is, and every call is then refused.
    pub fn open(data_dir: &Path, diag: &Diagnostics) -> Self {
        let file = data_dir.join("draggy.db");
        let (storage, notice) = match Storage::open(data_dir) {
            Ok(storage) => {
                let notice = storage.set_aside().map(|kept| {
                    diag.warn("storage", "chat database was damaged and set aside", None);
                    let key = if messages_lost(kept, &file) {
                        "chatsSetAsideLost"
                    } else {
                        "chatsSetAside"
                    };
                    notice(key, json!({ "file": kept.display().to_string() }))
                });
                (Some(Arc::new(storage)), notice)
            }
            Err(error) => {
                diag.error(
                    "storage",
                    &format!("chat database failed to open: {error}"),
                    None,
                );
                (None, Some(refusal(&error, &file)))
            }
        };
        if let Some(storage) = &storage {
            backfill::backfill_metrics(storage, data_dir, diag);
        }
        let show = storage
            .as_deref()
            .is_some_and(|storage| onboarding::decide(storage, data_dir, diag));
        Self {
            storage,
            data_dir: data_dir.to_path_buf(),
            show_setup: AtomicBool::new(show),
            notice,
        }
    }

    /// What the window must tell the user about this launch's database, as a translation key and its values.
    pub fn notice(&self) -> Option<Value> {
        self.notice.clone()
    }

    /// The open database, or None when it never opened or has been closed.
    pub fn handle(&self) -> Option<Arc<Storage>> {
        self.storage
            .as_ref()
            .filter(|storage| !storage.is_closed())
            .cloned()
    }

    pub fn close(&self) {
        if let Some(storage) = &self.storage {
            storage.close();
        }
    }

    pub fn data_dir(&self) -> &Path {
        &self.data_dir
    }

    pub fn chats_root(&self) -> PathBuf {
        self.data_dir.join("chats")
    }

    /// The folder for one chat's files, or None for an id that could escape the chats folder.
    pub fn chat_dir(&self, id: &str) -> Option<PathBuf> {
        is_chat_id(id).then(|| self.chats_root().join(id))
    }

    pub fn show_setup(&self) -> bool {
        self.show_setup.load(Ordering::SeqCst)
    }

    pub fn set_show_setup(&self, show: bool) {
        self.show_setup.store(show, Ordering::SeqCst);
    }
}

/// Whether the damaged file holds chats or messages the rebuilt one lacks, or ones that can no longer be read.
fn messages_lost(damaged: &Path, rebuilt: &Path) -> bool {
    let rows = |file: &Path| -> rusqlite::Result<(i64, i64)> {
        let conn = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        // Reads the rows themselves: an index can still count rows whose page is gone.
        conn.query_row(
            "SELECT (SELECT COUNT(*) FROM chats NOT INDEXED WHERE LENGTH(title) >= 0),
                    (SELECT COUNT(*) FROM messages NOT INDEXED WHERE LENGTH(payload) >= 0)",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    };
    match (rows(damaged), rows(rebuilt)) {
        (Ok(old), Ok(new)) => old.0 > new.0 || old.1 > new.1,
        _ => true,
    }
}

fn notice(key: &str, values: Value) -> Value {
    json!({ "key": key, "values": values })
}

/// Names the cause of a refused open. Each of these leaves the file in place, so the notice says so.
fn refusal(error: &StorageError, file: &Path) -> Value {
    use std::io::ErrorKind;
    let sqlite = match error {
        StorageError::Sql(rusqlite::Error::SqliteFailure(failure, _)) => Some(failure.code),
        _ => None,
    };
    let io = match error {
        StorageError::Io(io) => Some(io.kind()),
        _ => None,
    };
    let file = json!({ "file": file.display().to_string() });
    match error {
        StorageError::NewerSchema { found, known } => notice(
            "chatsNewerVersion",
            json!({ "found": found.to_string(), "known": known.to_string() }),
        ),
        _ if matches!(
            sqlite,
            Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
        ) =>
        {
            notice("chatsLocked", file)
        }
        _ if sqlite == Some(ErrorCode::DiskFull) || io == Some(ErrorKind::StorageFull) => {
            notice("chatsDiskFull", file)
        }
        _ if matches!(
            sqlite,
            Some(ErrorCode::ReadOnly | ErrorCode::PermissionDenied | ErrorCode::CannotOpen)
        ) || matches!(
            io,
            Some(ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem)
        ) =>
        {
            notice("chatsNoAccess", file)
        }
        _ => notice("chatsNotLoaded", json!({ "reason": error.to_string() })),
    }
}

#[cfg(test)]
pub(crate) fn test_diag(dir: &Path) -> Diagnostics {
    Diagnostics::open(
        dir.join("logs"),
        draggy_diagnostics::Config::from_env(|_| None, "test", 1, true, None),
        Arc::new(draggy_diagnostics::SystemClock::default()),
    )
}

/// Damages the database in `dir` and opens it again, which rebuilds it. `lost` names a table made unreadable;
/// without one only the message search index breaks.
#[cfg(test)]
pub(crate) fn rebuilt(dir: &Path, lost: Option<&str>) -> Storage {
    let file = dir.join("draggy.db");
    let conn = rusqlite::Connection::open(&file).expect("open file");
    let page = lost.map(|table| {
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .expect("checkpoint");
        let root: i64 = conn
            .query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = ?1",
                [table],
                |row| row.get(0),
            )
            .expect("its first page");
        let size: i64 = conn
            .query_row("PRAGMA page_size", [], |row| row.get(0))
            .expect("page size");
        usize::try_from((root - 1) * size).expect("offset")
    });
    if page.is_none() {
        conn.execute_batch("DROP TABLE message_search_data")
            .expect("break the search index");
    }
    drop(conn);
    if let Some(start) = page {
        let mut bytes = std::fs::read(&file).expect("read file");
        bytes[start..start + 100].fill(0xEE);
        std::fs::write(&file, bytes).expect("scribble the table");
    }
    let storage = Storage::open(dir).expect("open rebuilds");
    assert!(storage.set_aside().is_some(), "it was rebuilt");
    storage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_ids_are_ascii_words_and_dashes() {
        assert!(is_chat_id("chat-1_a"));
        assert!(!is_chat_id(""));
        assert!(!is_chat_id("../x"));
        assert!(!is_chat_id("a b"));
        assert!(!is_chat_id("\u{e9}"));
        assert!(!is_chat_id(&"a".repeat(129)));
        assert!(is_chat_id(&"a".repeat(128)));
    }

    #[test]
    fn chat_dir_is_under_the_chats_root() {
        let dir = tempfile::tempdir().expect("tempdir");
        let diag = test_diag(dir.path());
        let db = Db::open(dir.path(), &diag);
        assert_eq!(db.chat_dir("c1"), Some(dir.path().join("chats").join("c1")));
        assert_eq!(db.chat_dir("../c1"), None);
        db.close();
        assert!(db.handle().is_none());
        assert_eq!(db.notice(), None, "a clean open has nothing to say");
    }

    #[test]
    fn a_newer_database_is_refused_with_both_versions_named() {
        let dir = tempfile::tempdir().expect("tempdir");
        let diag = test_diag(dir.path());
        drop(Storage::open(dir.path()).expect("open"));
        rusqlite::Connection::open(dir.path().join("draggy.db"))
            .expect("open file")
            .execute("UPDATE kv SET value = '9' WHERE key = 'schema_version'", [])
            .expect("mark a newer schema");

        let db = Db::open(dir.path(), &diag);

        assert!(db.handle().is_none());
        assert_eq!(
            db.notice(),
            Some(json!({
                "key": "chatsNewerVersion",
                "values": { "found": "9", "known": draggy_storage::SCHEMA_VERSION.to_string() }
            }))
        );
    }

    #[test]
    fn a_damaged_database_is_set_aside_and_its_new_place_named() {
        let dir = tempfile::tempdir().expect("tempdir");
        let diag = test_diag(dir.path());
        std::fs::write(dir.path().join("draggy.db"), "not a database").expect("write");

        let db = Db::open(dir.path(), &diag);

        let kept = db
            .handle()
            .expect("a fresh database opens")
            .set_aside()
            .map(Path::to_path_buf);
        let kept = kept.expect("the damaged file was set aside");
        assert_eq!(
            std::fs::read_to_string(&kept).expect("kept"),
            "not a database"
        );
        assert_eq!(
            db.notice(),
            Some(
                json!({ "key": "chatsSetAsideLost", "values": { "file": kept.display().to_string() } })
            )
        );
    }

    /// The notice after a chat with one message is saved, `damage` is done to the file, and it is opened again.
    fn notice_after(damage: impl FnOnce(&Path, &Connection)) -> Value {
        let dir = tempfile::tempdir().expect("tempdir");
        let diag = test_diag(dir.path());
        drop(Storage::open(dir.path()).expect("open"));
        let file = dir.path().join("draggy.db");
        let conn = Connection::open(&file).expect("open file");
        conn.execute_batch(
            "INSERT INTO chats (id, title, updated_at) VALUES ('c1', 'Notes', 1);
             INSERT INTO messages (id, chat_id, position, role, payload) VALUES ('m1', 'c1', 0, 'user', '{}');
             PRAGMA wal_checkpoint(TRUNCATE)",
        )
        .expect("one message");
        damage(&file, &conn);
        drop(conn);

        let db = Db::open(dir.path(), &diag);
        assert!(db.handle().expect("it opens").set_aside().is_some());
        db.notice().expect("a notice")
    }

    #[test]
    fn a_rebuild_that_kept_every_message_does_not_speak_of_lost_ones() {
        let notice = notice_after(|_, conn| {
            conn.execute_batch("DROP TABLE message_search_data")
                .expect("break the search index");
        });
        assert_eq!(notice["key"], "chatsSetAside");
    }

    #[test]
    fn a_rebuild_that_lost_messages_says_so() {
        let notice = notice_after(|file, conn| {
            let number = |sql: &str| conn.query_row(sql, [], |row| row.get::<_, i64>(0));
            let root = number("SELECT rootpage FROM sqlite_master WHERE name = 'messages'");
            let size = number("PRAGMA page_size").expect("page size");
            let start = usize::try_from((root.expect("root page") - 1) * size).expect("offset");
            let mut bytes = std::fs::read(file).expect("read file");
            bytes[start..start + 100].fill(0xEE);
            std::fs::write(file, bytes).expect("damage the table");
        });
        assert_eq!(notice["key"], "chatsSetAsideLost");
    }

    #[test]
    fn a_folder_at_the_database_path_is_refused_as_no_access() {
        let dir = tempfile::tempdir().expect("tempdir");
        let diag = test_diag(dir.path());
        std::fs::create_dir(dir.path().join("draggy.db")).expect("folder");

        let db = Db::open(dir.path(), &diag);

        assert!(db.handle().is_none());
        assert_eq!(db.notice().expect("a notice")["key"], "chatsNoAccess");
        assert!(
            dir.path().join("draggy.db").is_dir(),
            "the folder is left alone"
        );
    }
}
