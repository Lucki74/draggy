//! The whole-file check that is too slow to hold up a start. It runs once the app is in use and, when it finds
//! damage, leaves a mark beside the database so the next start checks everything first and rebuilds it.

use std::path::Path;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use rusqlite::{Connection, InterruptHandle, OpenFlags};

use crate::StorageError;
use crate::recovery::{self, Depth, with_suffix};

/// How long after the database opens the check starts, so it does not compete with the rest of the start.
pub(crate) const DELAY: Duration = Duration::from_secs(15);

/// How often a stop is repeated, since one that lands just before the check's first read does nothing.
const STOP_RETRY: Duration = Duration::from_millis(2);

const DAMAGE_MARK: &str = ".damaged";

/// A check that is waiting or running. Dropping it stops the check and releases the file.
pub(crate) struct BackgroundCheck {
    stop: Option<Sender<()>>,
    interrupt: InterruptHandle,
    thread: Option<JoinHandle<()>>,
}

impl BackgroundCheck {
    pub(crate) fn start(db_path: &Path, delay: Duration) -> Result<Self, StorageError> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let conn = Connection::open_with_flags(db_path, flags)?;
        let interrupt = conn.get_interrupt_handle();
        let (stop, stopped) = mpsc::channel();
        let db_path = db_path.to_path_buf();
        let thread = thread::Builder::new()
            .name("storage-check".to_owned())
            .spawn(move || {
                if stopped.recv_timeout(delay) != Err(RecvTimeoutError::Timeout) {
                    return;
                }
                let usable = recovery::pages_are_sound(&conn, Depth::WholeFile);
                // A stopped check can report its own interruption as a problem with the search index.
                if stopped.try_recv() != Err(mpsc::TryRecvError::Empty) {
                    return;
                }
                match usable {
                    Ok(true) => tracing::debug!(target: "storage.check", "the whole database is sound"),
                    Ok(false) => mark_damaged(&db_path),
                    Err(error) => {
                        tracing::warn!(target: "storage.check", error = %error, "could not check the whole database");
                    }
                }
            })?;
        Ok(Self {
            stop: Some(stop),
            interrupt,
            thread: Some(thread),
        })
    }
}

impl Drop for BackgroundCheck {
    fn drop(&mut self) {
        drop(self.stop.take());
        let Some(thread) = self.thread.take() else {
            return;
        };
        while !thread.is_finished() {
            self.interrupt.interrupt();
            thread::sleep(STOP_RETRY);
        }
        if thread.join().is_err() {
            tracing::error!(target: "storage.check", "the background check panicked");
        }
    }
}

fn mark_damaged(db_path: &Path) {
    tracing::warn!(target: "storage.check", "the database is damaged; the next start rebuilds it");
    if let Err(error) = std::fs::write(with_suffix(db_path, DAMAGE_MARK), "") {
        tracing::error!(target: "storage.check", error = %error, "could not mark the database as damaged");
    }
}

/// How much to check before the database is used. Everything, if the last check found damage or the app stopped
/// without closing the database, which leaves its journal behind.
pub(crate) fn depth_needed(db_path: &Path) -> Depth {
    // A program that only reads can leave an empty journal after a clean close.
    let journal_left =
        std::fs::metadata(with_suffix(db_path, "-wal")).is_ok_and(|journal| journal.len() > 0);
    if journal_left || with_suffix(db_path, DAMAGE_MARK).exists() {
        Depth::WholeFile
    } else {
        Depth::Tables
    }
}

/// Forgets a mark once the whole file was checked or rebuilt. One that stays only costs a slower start.
pub(crate) fn clear_mark(db_path: &Path) {
    match std::fs::remove_file(with_suffix(db_path, DAMAGE_MARK)) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            tracing::warn!(target: "storage.check", error = %error, "could not remove the damage mark");
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::time::Instant;

    use super::*;
    use crate::Storage;

    fn saved(dir: &Path, count: usize) -> PathBuf {
        let store = Storage::open(dir).expect("open");
        for number in 0..count {
            save(&store, number);
        }
        store.close();
        dir.join("draggy.db")
    }

    fn save(store: &Storage, number: usize) {
        let chat = serde_json::json!({
            "id": format!("chat{number}"), "title": "Chat", "updatedAt": 1000,
            "messages": [{"id": "m1", "role": "user", "content": "important words ".repeat(200)}]
        });
        let chat = serde_json::from_value(chat).expect("a chat");
        store.save_chat(&chat).expect("save");
    }

    /// Changes a message's search text behind the index's back, which only the whole-file check notices.
    fn drift(db_path: &Path) {
        Connection::open(db_path)
            .expect("open file")
            .execute_batch("UPDATE message_search_content SET c2 = 'other text' WHERE id = 1")
            .expect("drift");
    }

    fn mark(db_path: &Path) -> PathBuf {
        with_suffix(db_path, DAMAGE_MARK)
    }

    /// Waits for the check to end by itself, as dropping it would stop it.
    fn finished(store: &Storage) {
        let deadline = Instant::now() + Duration::from_secs(30);
        let done = || {
            let check = store.background_check.lock().expect("lock");
            let check = check.as_ref().expect("a check was started");
            check.thread.as_ref().expect("its thread").is_finished()
        };
        while !done() {
            assert!(Instant::now() < deadline, "the check never ended");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn damage_found_in_the_background_is_repaired_by_the_next_start() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = saved(dir.path(), 3);
        drift(&db_path);

        let store = Storage::open_and_check_after(dir.path(), Duration::ZERO).expect("open");
        assert_eq!(store.set_aside(), None, "the quick start does not see it");
        finished(&store);
        store.close();
        assert!(mark(&db_path).exists(), "the damage is remembered");

        let store = Storage::open(dir.path()).expect("open rebuilds");
        assert!(store.set_aside().is_some(), "it was rebuilt");
        assert_eq!(store.load_chats().expect("chats").len(), 3);
        assert_eq!(store.search_chats("important").len(), 3);
        assert!(!mark(&db_path).exists(), "the mark is gone");
        store.close();
        let store = Storage::open(dir.path()).expect("reopen");
        assert_eq!(store.set_aside(), None, "it is rebuilt only once");
    }

    #[test]
    fn a_sound_database_in_use_is_not_marked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = saved(dir.path(), 40);

        let store = Storage::open_and_check_after(dir.path(), Duration::ZERO).expect("open");
        for number in 0..80 {
            save(&store, number);
        }
        finished(&store);

        assert!(!mark(&db_path).exists());
    }

    #[test]
    fn a_mark_on_a_sound_database_only_costs_one_slower_start() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = saved(dir.path(), 1);
        fs::write(mark(&db_path), "").expect("mark");
        assert_eq!(depth_needed(&db_path), Depth::WholeFile);

        let store = Storage::open(dir.path()).expect("open");

        assert_eq!(store.set_aside(), None);
        assert!(!mark(&db_path).exists());
    }

    #[test]
    fn a_start_after_a_crash_checks_the_whole_file_first() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = saved(dir.path(), 3);
        drift(&db_path);
        let store = Storage::open(dir.path()).expect("open");
        save(&store, 9);
        // Copied while open, which is what a crash or a power cut leaves behind.
        let crashed = dir.path().join("crashed");
        fs::create_dir(&crashed).expect("folder");
        for name in ["draggy.db", "draggy.db-wal"] {
            fs::copy(dir.path().join(name), crashed.join(name)).expect("copy");
        }
        // The app reads its theme from the file before it opens it, which must not hide the crash.
        crate::read_value(&crashed, "draggy_settings");
        assert_eq!(depth_needed(&crashed.join("draggy.db")), Depth::WholeFile);

        let rebuilt = Storage::open(&crashed).expect("open rebuilds");

        assert!(rebuilt.set_aside().is_some(), "found before it was used");
        assert_eq!(rebuilt.load_chats().expect("chats").len(), 4);
    }

    #[test]
    fn a_clean_close_keeps_the_next_start_quick() {
        let dir = tempfile::tempdir().expect("temp dir");
        let db_path = saved(dir.path(), 1);
        crate::read_value(dir.path(), "draggy_settings");
        assert_eq!(depth_needed(&db_path), Depth::Tables);
        // Closed or dropped, with a check still waiting or already running.
        for delay in [DELAY, Duration::ZERO] {
            let store = Storage::open_and_check_after(dir.path(), delay).expect("open");
            save(&store, 2);
            store.close();
            assert_eq!(depth_needed(&db_path), Depth::Tables, "closed, {delay:?}");
            let store = Storage::open_and_check_after(dir.path(), delay).expect("open");
            save(&store, 3);
            drop(store);
            assert_eq!(depth_needed(&db_path), Depth::Tables, "dropped, {delay:?}");
            assert!(!mark(&db_path).exists());
        }
    }

    #[test]
    fn closing_does_not_wait_for_the_check() {
        let dir = tempfile::tempdir().expect("temp dir");
        saved(dir.path(), 1);
        let store = Storage::open(dir.path()).expect("open");

        let closing = Instant::now();
        store.close();

        assert!(closing.elapsed() < DELAY / 3);
    }
}
