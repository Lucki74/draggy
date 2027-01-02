//! Attachment bodies live in files named by their SHA-256, so the same image pasted twice is stored once.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use crate::js::now_millis;
use crate::research::table_exists;
use crate::{Storage, StorageError};

static INCOMING: AtomicU64 = AtomicU64::new(0);
const INCOMING_PREFIX: &str = "incoming-";
/// A copy nothing has been written to for this long was left by an app that was killed.
pub(crate) const UNFINISHED_FOR: Duration = Duration::from_secs(24 * 60 * 60);

pub(crate) fn blob_path(blob_dir: &Path, hash: &str) -> PathBuf {
    blob_dir.join(hash.get(..2).unwrap_or(hash)).join(hash)
}

/// Fills a file beside the blobs, for `put_in_place` to move once its content is safely on disk.
pub(crate) fn write_incoming<T>(
    blob_dir: &Path,
    fill: impl FnOnce(&mut File) -> io::Result<T>,
) -> io::Result<(PathBuf, T)> {
    let path = blob_dir.join(format!(
        "{INCOMING_PREFIX}{}-{}",
        now_millis(),
        INCOMING.fetch_add(1, Ordering::Relaxed)
    ));
    let filled = fs::create_dir_all(blob_dir)
        .and_then(|()| File::create_new(&path))
        .and_then(|mut file| {
            let done = fill(&mut file)?;
            file.sync_all()?;
            Ok(done)
        });
    match filled {
        Ok(done) => Ok((path, done)),
        Err(error) => {
            let _ = fs::remove_file(&path);
            Err(error)
        }
    }
}

/// Removes the copies that a killed app left. One written to lately may still be under way, here or in another process.
pub(crate) fn remove_unfinished(blob_dir: &Path) -> io::Result<()> {
    for entry in fs::read_dir(blob_dir)?.flatten() {
        let name = entry.file_name();
        if !name.to_string_lossy().starts_with(INCOMING_PREFIX) {
            continue;
        }
        // Read through the path: on Windows a folder listing can show an old time for a file being written.
        let written = fs::metadata(entry.path()).and_then(|file| file.modified());
        let is_left = written.is_ok_and(|at| at.elapsed().is_ok_and(|age| age > UNFINISHED_FOR));
        if is_left && let Err(error) = remove_if_present(&entry.path()) {
            tracing::warn!(target: "storage.blobs", error = %error, "could not remove an unfinished copy");
        }
    }
    Ok(())
}

/// Moves a finished file to its name in one step, so a crash never leaves part of a file under a whole hash.
pub(crate) fn put_in_place(incoming: &Path, target: &Path) -> io::Result<()> {
    target
        .parent()
        .map_or(Ok(()), fs::create_dir_all)
        .and_then(|()| fs::rename(incoming, target))
        .inspect_err(|_| {
            let _ = fs::remove_file(incoming);
        })
}

/// Whether a file of this length is stored. An older build could leave one cut off when the disk was full.
pub(crate) fn is_whole(target: &Path, bytes: u64) -> bool {
    fs::metadata(target).is_ok_and(|file| file.is_file() && file.len() == bytes)
}

/// Stores `content` under its hash, writing the file only if it is not there whole, and records the row.
pub(crate) fn write_blob(
    conn: &Connection,
    blob_dir: &Path,
    content: &str,
) -> Result<String, StorageError> {
    let hash = hex::encode(Sha256::digest(content.as_bytes()));
    let target = blob_path(blob_dir, &hash);
    if !is_whole(&target, content.len() as u64) {
        let (incoming, ()) = write_incoming(blob_dir, |file| file.write_all(content.as_bytes()))?;
        put_in_place(&incoming, &target)?;
    }
    conn.prepare_cached("INSERT OR IGNORE INTO blobs (hash, bytes) VALUES (?1, ?2)")?
        .execute(params![
            hash,
            i64::try_from(content.len()).unwrap_or(i64::MAX)
        ])?;
    Ok(hash)
}

/// The bytes of a blob. A missing file reads as empty: losing one attachment should not fail the chat. A file that is
/// there but cannot be read is an error, as the next save would write the emptiness over it.
pub(crate) fn read_bytes(blob_dir: &Path, hash: &str) -> io::Result<Vec<u8>> {
    match fs::read(blob_path(blob_dir, hash)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            tracing::debug!(target: "storage.blobs", "a blob is missing, reads as empty");
            Ok(Vec::new())
        }
        read => read,
    }
}

/// The text of a blob, read as `read_bytes` does.
pub(crate) fn read_blob(blob_dir: &Path, hash: &str) -> io::Result<String> {
    Ok(String::from_utf8_lossy(&read_bytes(blob_dir, hash)?).into_owned())
}

/// Deletes blob files and rows that no message and no draft uses any more. A file that will not delete does not stop the rest.
pub(crate) fn collect_garbage(conn: &Connection, blob_dir: &Path) -> Result<usize, StorageError> {
    let drafts = match table_exists(conn, "draft_files")? {
        true => " AND hash NOT IN (SELECT blob_hash FROM draft_files)",
        false => "",
    };
    let orphans: Vec<String> = {
        let mut statement = conn.prepare(&format!(
            "SELECT hash FROM blobs WHERE hash NOT IN (SELECT blob_hash FROM attachments){drafts}"
        ))?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    remove_blobs(conn, blob_dir, &orphans)?;
    let videos = crate::videos::collect_video_garbage(conn, blob_dir)?;
    Ok(orphans.len() + videos)
}

/// Deletes those of these blobs that no message and no draft uses. Needs the table of the drafts' files.
pub(crate) fn drop_unused(
    conn: &Connection,
    blob_dir: &Path,
    hashes: &[String],
) -> Result<(), StorageError> {
    let mut used = conn.prepare_cached(
        "SELECT EXISTS (SELECT 1 FROM attachments WHERE blob_hash = ?1)
             OR EXISTS (SELECT 1 FROM draft_files WHERE blob_hash = ?1)",
    )?;
    let mut unused = Vec::new();
    for hash in hashes {
        if !used.query_row([hash], |row| row.get(0))? {
            unused.push(hash.clone());
        }
    }
    remove_blobs(conn, blob_dir, &unused)
}

fn remove_blobs(conn: &Connection, blob_dir: &Path, hashes: &[String]) -> Result<(), StorageError> {
    // One commit for all. The rows go only at the end, so files a crash leaves behind are tried again.
    let tx = conn.unchecked_transaction()?;
    for hash in hashes {
        tx.prepare_cached("DELETE FROM blobs WHERE hash = ?1")?
            .execute([hash])?;
        if let Err(error) = remove_if_present(&blob_path(blob_dir, hash)) {
            tracing::warn!(target: "storage.blobs", error = %error, "could not remove an orphaned blob");
        }
    }
    tx.commit()?;
    Ok(())
}

fn remove_if_present(path: &Path) -> std::io::Result<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

impl Storage {
    /// Removes blobs that no attachment points to any more, returning how many were removed.
    pub fn collect_garbage(&self) -> Result<usize, StorageError> {
        self.write("collectGarbage", |conn| {
            collect_garbage(conn, &self.blob_dir)
        })
    }
}

/// Puts a folder where a file was, which no system can read as a file. The file itself waits beside it.
#[cfg(test)]
pub(crate) fn make_unreadable(path: &Path) {
    fs::rename(path, path.with_extension("aside")).expect("moves");
    fs::create_dir(path).expect("a folder");
}

#[cfg(test)]
pub(crate) fn make_readable(path: &Path) {
    fs::remove_dir(path).expect("no folder");
    fs::rename(path.with_extension("aside"), path).expect("moves back");
}

#[cfg(test)]
mod tests {
    use super::*;

    const COUNT: usize = 300;

    /// A store with many blobs nothing points at, and one an attachment does.
    fn littered(folder: &Path) -> (Storage, String) {
        let storage = Storage::open(folder).expect("opens");
        let chat = serde_json::from_value(serde_json::json!({
            "id": "c", "title": "T", "updatedAt": 1,
            "messages": [{"id": "m", "role": "user", "content": "",
                "attachments": [{"name": "a.txt", "type": "text/plain", "content": "kept"}]}],
        }))
        .expect("a chat");
        storage.save_chat(&chat).expect("saves");
        {
            let conn = storage.lock().expect("open");
            for number in 0..COUNT {
                write_blob(&conn, &storage.blob_dir, &format!("orphan {number}")).expect("writes");
            }
        }
        (storage, hex::encode(Sha256::digest(b"kept")))
    }

    fn row_count(storage: &Storage) -> usize {
        let conn = storage.lock().expect("open");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM blobs", [], |row| row.get(0))
            .expect("counts");
        usize::try_from(count).expect("a count")
    }

    fn file_count(storage: &Storage) -> usize {
        fs::read_dir(&storage.blob_dir)
            .expect("lists")
            .map(|folder| {
                fs::read_dir(folder.expect("folder").path())
                    .expect("lists")
                    .count()
            })
            .sum()
    }

    #[test]
    fn a_cut_off_file_is_replaced_when_its_content_is_saved_again() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let conn = storage.lock().expect("open");
        let store = |content| write_blob(&conn, &storage.blob_dir, content).expect("writes");
        let hash = store("the whole text");
        let path = blob_path(&storage.blob_dir, &hash);
        fs::write(&path, "the who").expect("cuts it off");
        // A second name for the damaged file shows whether it was written over or replaced.
        let damaged = dir.path().join("damaged");
        fs::hard_link(&path, &damaged).expect("links");

        assert_eq!(store("the whole text"), hash);
        assert_eq!(
            read_blob(&storage.blob_dir, &hash).expect("reads"),
            "the whole text"
        );
        assert_eq!(fs::read_to_string(&damaged).expect("reads"), "the who");
    }

    #[test]
    fn a_write_that_fails_leaves_no_part_of_the_file() {
        let dir = tempfile::tempdir().expect("temp");
        let filled = write_incoming(dir.path(), |file| {
            file.write_all(b"half")?;
            Err::<(), _>(io::Error::from(io::ErrorKind::StorageFull))
        });
        assert_eq!(
            filled.expect_err("fails").kind(),
            io::ErrorKind::StorageFull
        );
        assert_eq!(fs::read_dir(dir.path()).expect("lists").count(), 0);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_an_error_and_never_empty() {
        let dir = tempfile::tempdir().expect("temp");
        let (storage, kept) = littered(dir.path());
        let path = blob_path(&storage.blob_dir, &kept);
        make_unreadable(&path);

        // What would be read as empty here is what the window, a fork or an export would go on with.
        let unread = |failed| matches!(failed, StorageError::AttachmentUnread { name, .. } if name == "a.txt");
        assert!(unread(storage.load_chat("c").expect_err("no chat")));
        let archive = io::Cursor::new(Vec::new());
        assert!(unread(
            storage
                .export_session("c", archive)
                .expect_err("no archive")
        ));
        // The preview still shows the chat, and says that it must not be saved.
        let (shown, left_out) = storage
            .load_chat_preview("c")
            .expect("reads")
            .expect("a chat");
        assert_eq!(shown.messages.map(|messages| messages.len()), Some(1));
        assert!(left_out);

        // A pass over all chats, which only reads, still counts it.
        assert_eq!(storage.load_chats().expect("reads").len(), 1);

        make_readable(&path);
        let whole = storage.load_chat("c").expect("reads").expect("a chat");
        assert_eq!(
            whole.messages.expect("messages")[0].attachments[0].content,
            "kept"
        );
    }

    #[test]
    fn a_missing_file_still_reads_as_empty() {
        let dir = tempfile::tempdir().expect("temp");
        let (storage, kept) = littered(dir.path());
        fs::remove_file(blob_path(&storage.blob_dir, &kept)).expect("removes");
        let chat = storage.load_chat("c").expect("reads").expect("a chat");
        assert_eq!(
            chat.messages.expect("messages")[0].attachments[0].content,
            ""
        );
    }

    #[test]
    fn many_orphans_go_together_and_a_referenced_blob_stays() {
        let dir = tempfile::tempdir().expect("temp");
        let (storage, kept) = littered(dir.path());
        assert_eq!(file_count(&storage), COUNT + 1);

        assert_eq!(storage.collect_garbage().expect("collects"), COUNT);
        assert_eq!((row_count(&storage), file_count(&storage)), (1, 1));
        assert_eq!(read_blob(&storage.blob_dir, &kept).expect("reads"), "kept");
        assert_eq!(storage.collect_garbage().expect("collects"), 0);
    }

    #[test]
    fn a_collection_that_fails_part_way_keeps_every_row_and_can_be_run_again() {
        let dir = tempfile::tempdir().expect("temp");
        let (storage, kept) = littered(dir.path());
        storage
            .lock()
            .expect("open")
            .execute_batch(
                "CREATE TRIGGER refuse BEFORE DELETE ON blobs WHEN (SELECT COUNT(*) FROM blobs) < 100
                 BEGIN SELECT RAISE(ABORT, 'refused'); END",
            )
            .expect("a trigger");

        assert!(storage.collect_garbage().is_err());
        assert_eq!(row_count(&storage), COUNT + 1);
        assert_eq!(read_blob(&storage.blob_dir, &kept).expect("reads"), "kept");

        storage
            .lock()
            .expect("open")
            .execute_batch("DROP TRIGGER refuse")
            .expect("drops");
        assert_eq!(storage.collect_garbage().expect("collects"), COUNT);
        assert_eq!((row_count(&storage), file_count(&storage)), (1, 1));
    }
}
