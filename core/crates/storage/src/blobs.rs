//! Attachment bodies live in files named by their SHA-256, so the same image pasted twice is stored once.

use std::fs;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, params};
use sha2::{Digest, Sha256};

use crate::{Storage, StorageError, schema};

pub(crate) fn blob_path(blob_dir: &Path, hash: &str) -> PathBuf {
    blob_dir.join(hash.get(..2).unwrap_or(hash)).join(hash)
}

/// Stores `content` under its hash, writing the file only if it is missing, and records the row.
pub(crate) fn write_blob(
    conn: &Connection,
    blob_dir: &Path,
    content: &str,
) -> Result<String, StorageError> {
    let hash = hex::encode(Sha256::digest(content.as_bytes()));
    let target = blob_path(blob_dir, &hash);
    if !target.exists() {
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&target, content)?;
    }
    conn.prepare_cached("INSERT OR IGNORE INTO blobs (hash, bytes) VALUES (?1, ?2)")?
        .execute(params![
            hash,
            i64::try_from(content.len()).unwrap_or(i64::MAX)
        ])?;
    Ok(hash)
}

/// The text of a blob. A missing file reads as empty: losing one attachment should not fail the chat.
pub(crate) fn read_blob(blob_dir: &Path, hash: &str) -> String {
    match fs::read(blob_path(blob_dir, hash)) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).into_owned(),
        Err(error) => {
            tracing::debug!(target: "storage.blobs", error = %error, "blob unreadable, reads as empty");
            String::new()
        }
    }
}

/// Deletes blob files and rows no attachment references any more. A file that will not delete does not stop the rest.
/// The commits before it are on disk first, so a power cut cannot bring back a chat whose files are gone.
pub(crate) fn collect_garbage(conn: &Connection, blob_dir: &Path) -> Result<usize, StorageError> {
    schema::sync_commits(conn)?;
    let orphans: Vec<String> = {
        let mut statement = conn.prepare(
            "SELECT hash FROM blobs WHERE hash NOT IN (SELECT blob_hash FROM attachments)",
        )?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };

    // One commit for all. The rows go only at the end, so files a crash leaves behind are tried again.
    let tx = conn.unchecked_transaction()?;
    for hash in &orphans {
        tx.prepare_cached("DELETE FROM blobs WHERE hash = ?1")?
            .execute([hash])?;
        if let Err(error) = remove_if_present(&blob_path(blob_dir, hash)) {
            tracing::warn!(target: "storage.blobs", error = %error, "could not remove an orphaned blob");
        }
    }
    tx.commit()?;
    let videos = crate::videos::collect_video_garbage(conn, blob_dir)?;
    Ok(orphans.len() + videos)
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
    fn many_orphans_go_together_and_a_referenced_blob_stays() {
        let dir = tempfile::tempdir().expect("temp");
        let (storage, kept) = littered(dir.path());
        assert_eq!(file_count(&storage), COUNT + 1);

        assert_eq!(storage.collect_garbage().expect("collects"), COUNT);
        assert_eq!((row_count(&storage), file_count(&storage)), (1, 1));
        assert_eq!(read_blob(&storage.blob_dir, &kept), "kept");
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
        assert_eq!(read_blob(&storage.blob_dir, &kept), "kept");

        storage
            .lock()
            .expect("open")
            .execute_batch("DROP TRIGGER refuse")
            .expect("drops");
        assert_eq!(storage.collect_garbage().expect("collects"), COUNT);
        assert_eq!((row_count(&storage), file_count(&storage)), (1, 1));
    }
}
