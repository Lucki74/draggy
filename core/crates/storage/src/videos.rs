//! Video and sound files live beside the other blobs, but a chat attachment holds only a small `draggy-video:` reference.
//! The `video_index` row marks a stored video and later holds its segment index.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::blobs::{blob_path, is_whole, put_in_place, read_blob, write_incoming};
use crate::js::now_millis;
use crate::research::table_exists;
use crate::{Storage, StorageError, logged};

/// The prefix of a video attachment's content; JSON with the file's `hash` follows.
pub const VIDEO_REF_PREFIX: &str = "draggy-video:";
/// A video imported but never sent is kept this long, so a chat being written does not lose it to a GC.
const UNREFERENCED_GRACE_MS: i64 = 24 * 60 * 60 * 1000;

/// A stored index and the algorithm version that built it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoredVideoIndex {
    pub version: i64,
    pub json: String,
}

fn is_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}

/// Copies `reader` to a file beside the blobs while hashing it, so a large video is never held in memory. Stops once the
/// storage is closed, since a copy that goes on could keep the app from quitting.
fn copy_aside(
    blob_dir: &Path,
    reader: &mut dyn Read,
    closed: &AtomicBool,
) -> Result<(PathBuf, String, u64), StorageError> {
    let copied = write_incoming(blob_dir, |out| {
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 1 << 20];
        let mut total = 0u64;
        while !closed.load(Ordering::SeqCst) {
            let count = reader.read(&mut buffer)?;
            if count == 0 {
                break;
            }
            hasher.update(&buffer[..count]);
            out.write_all(&buffer[..count])?;
            total += count as u64;
        }
        if closed.load(Ordering::SeqCst) {
            return Err(io::ErrorKind::Interrupted.into());
        }
        Ok((hex::encode(hasher.finalize()), total))
    });
    match copied {
        Ok((incoming, (hash, total))) => Ok((incoming, hash, total)),
        Err(_) if closed.load(Ordering::SeqCst) => Err(StorageError::Closed),
        Err(error) => Err(error.into()),
    }
}

/// Hashes named by the video and sound attachments of messages as they are shown, and of unsent ones.
fn referenced_videos(conn: &Connection, blob_dir: &Path) -> Result<Vec<String>, StorageError> {
    let refs: Vec<String> = {
        let mut statement = conn.prepare(
            "SELECT DISTINCT blob_hash FROM attachments WHERE type LIKE 'video/%' OR type LIKE 'audio/%'",
        )?;
        statement
            .query_map([], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?
    };
    let mut hashes = Vec::new();
    for blob in &refs {
        hashes.extend(video_hash_of(&read_blob(blob_dir, blob)?));
    }
    if table_exists(conn, "draft_files")? {
        let mut named =
            conn.prepare("SELECT media_hash FROM draft_files WHERE media_hash IS NOT NULL")?;
        for hash in named.query_map([], |row| row.get(0))? {
            hashes.push(hash?);
        }
    }
    Ok(hashes)
}

/// The file hash inside a `draggy-video:` reference.
pub fn video_hash_of(content: &str) -> Option<String> {
    let json = content.strip_prefix(VIDEO_REF_PREFIX)?;
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let hash = value.get("hash")?.as_str()?;
    is_hash(hash).then(|| hash.to_owned())
}

/// Videos past their grace period that nothing stored names: no attachment, no earlier version of a message or step in
/// a payload, and no queued or unsent message.
fn unused_videos(conn: &Connection, blob_dir: &Path) -> Result<Vec<String>, StorageError> {
    let cutoff = now_millis() - UNREFERENCED_GRACE_MS;
    let mut unused: Vec<String> = conn
        .prepare("SELECT hash FROM video_index WHERE created_at < ?1")?
        .query_map([cutoff], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if unused.is_empty() {
        return Ok(unused);
    }
    let attached = referenced_videos(conn, blob_dir)?;
    unused.retain(|hash| !attached.contains(hash));
    for table in ["messages", "chat_queues"] {
        if unused.is_empty() || !table_exists(conn, table)? {
            continue;
        }
        let mut named = conn.prepare(&format!(
            "SELECT EXISTS (SELECT 1 FROM {table} WHERE instr(payload, ?1))"
        ))?;
        let mut left = Vec::new();
        for hash in unused {
            if !named.query_row([&hash], |row| row.get(0))? {
                left.push(hash);
            }
        }
        unused = left;
    }
    Ok(unused)
}

/// Removes videos nothing uses once their grace period is over, with their index rows.
pub(crate) fn collect_video_garbage(
    conn: &Connection,
    blob_dir: &Path,
) -> Result<usize, StorageError> {
    let unused = match unused_videos(conn, blob_dir) {
        Ok(unused) => unused,
        // Not knowing who uses a video is no reason to delete it, nor to fail the delete that asked.
        Err(error) => {
            tracing::warn!(target: "storage.videos", error = %error, "could not tell which videos are used, so all stay");
            return Ok(0);
        }
    };
    let mut removed = 0;
    for hash in &unused {
        match fs::remove_file(blob_path(blob_dir, hash)) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::warn!(target: "storage.videos", error = %error, "could not remove an orphaned video");
                continue;
            }
        }
        conn.execute("DELETE FROM video_index WHERE hash = ?1", [hash])?;
        removed += 1;
    }
    Ok(removed)
}

impl Storage {
    /// Copies a video file into the blob store and returns its hash and size.
    pub fn import_video(&self, source: &Path) -> Result<(String, u64), StorageError> {
        self.import("importVideo", &mut File::open(source)?)
    }

    /// The same for bytes that came without a path, such as a paste.
    pub fn import_video_bytes(&self, bytes: &[u8]) -> Result<(String, u64), StorageError> {
        let mut reader = bytes;
        self.import("importVideoBytes", &mut reader)
    }

    /// Copying takes minutes for a large video, so only the move to its name and the row hold the connection. Both happen
    /// under one lock, so a clean-up sees the video with its row or not at all.
    fn import(&self, op: &str, reader: &mut dyn Read) -> Result<(String, u64), StorageError> {
        self.ensure_open()?;
        let (incoming, hash, total) = logged(op, copy_aside(&self.blob_dir, reader, &self.closed))?;
        let stored = self.write(op, |conn| {
            let target = blob_path(&self.blob_dir, &hash);
            if !is_whole(&target, total) {
                put_in_place(&incoming, &target)?;
            }
            conn.prepare_cached(
                "INSERT INTO video_index (hash, version, json, created_at) VALUES (?1, 0, NULL, ?2)
                 ON CONFLICT(hash) DO UPDATE SET created_at = excluded.created_at",
            )?
            .execute(params![hash, now_millis()])?;
            Ok(())
        });
        // Still there when the same video was stored already, or when the storage closed meanwhile.
        let _ = fs::remove_file(&incoming);
        stored.map(|()| (hash, total))
    }

    /// Starts the grace period of these videos again, since only the window holds them, in an unsent message.
    pub fn keep_videos(&self, hashes: &[String]) -> Result<(), StorageError> {
        self.write("keepVideos", |conn| {
            let mut renew =
                conn.prepare_cached("UPDATE video_index SET created_at = ?1 WHERE hash = ?2")?;
            for hash in hashes {
                renew.execute(params![now_millis(), hash])?;
            }
            Ok(())
        })
    }

    /// Where a stored video lives, or nothing when the hash is unknown or its file is gone.
    pub fn video_path(&self, hash: &str) -> Result<Option<PathBuf>, StorageError> {
        if !is_hash(hash) {
            return Ok(None);
        }
        let conn = self.lock()?;
        let known = conn
            .prepare_cached("SELECT 1 FROM video_index WHERE hash = ?1")?
            .query_row([hash], |_| Ok(()))
            .optional()?
            .is_some();
        let path = blob_path(&self.blob_dir, hash);
        Ok((known && path.is_file()).then_some(path))
    }

    pub fn get_video_index(&self, hash: &str) -> Result<Option<StoredVideoIndex>, StorageError> {
        let conn = self.lock()?;
        let row = conn
            .prepare_cached(
                "SELECT version, json FROM video_index WHERE hash = ?1 AND json IS NOT NULL",
            )?
            .query_row([hash], |row| {
                Ok(StoredVideoIndex {
                    version: row.get(0)?,
                    json: row.get(1)?,
                })
            })
            .optional()?;
        Ok(row)
    }

    pub fn put_video_index(
        &self,
        hash: &str,
        version: i64,
        json: &str,
    ) -> Result<(), StorageError> {
        self.write("putVideoIndex", |conn| {
            conn.prepare_cached(
                "INSERT INTO video_index (hash, version, json, created_at) VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT(hash) DO UPDATE SET version = excluded.version, json = excluded.json",
            )?
            .execute(params![hash, version, json, now_millis()])?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use serde_json::json;

    use super::*;
    use crate::blobs::{UNFINISHED_FOR, write_blob};

    fn attach(storage: &Storage, hash: &str, kind: &str) {
        let conn = storage.lock().expect("open");
        conn.execute(
            "INSERT INTO chats (id, title, updated_at) VALUES (?1, 't', 0)",
            [hash],
        )
        .expect("chat");
        conn.execute(
            "INSERT INTO messages (id, chat_id, position, role, payload) VALUES (?1, ?1, 0, 'user', '{}')",
            [hash],
        )
        .expect("message");
        let content = format!("{VIDEO_REF_PREFIX}{{\"hash\":\"{hash}\"}}");
        let blob = write_blob(&conn, &storage.blob_dir, &content).expect("ref");
        conn.execute(
            "INSERT INTO attachments (message_row_id, position, name, type, blob_hash)
             VALUES ((SELECT row_id FROM messages WHERE id = ?3), 0, 'a', ?2, ?1)",
            [blob.as_str(), kind, hash],
        )
        .expect("attachment");
    }

    fn backdate(storage: &Storage) {
        let conn = storage.lock().expect("open");
        conn.execute("UPDATE video_index SET created_at = 0", [])
            .expect("backdates");
    }

    #[test]
    fn stores_indexes_and_collects_videos() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (kept, size) = storage.import_video_bytes(b"kept video").expect("imports");
        assert_eq!(size, 10);
        let (dropped, _) = storage
            .import_video_bytes(b"dropped video")
            .expect("imports");
        let (fresh, _) = storage.import_video_bytes(b"fresh video").expect("imports");
        assert!(storage.video_path(&kept).expect("path").is_some());

        storage
            .put_video_index(&kept, 1, "{\"segments\":[]}")
            .expect("puts");
        let stored = storage.get_video_index(&kept).expect("gets").expect("row");
        assert_eq!(stored.version, 1);
        assert!(storage.get_video_index(&dropped).expect("gets").is_none());

        let (sound, _) = storage.import_video_bytes(b"kept sound").expect("imports");
        attach(&storage, &kept, "video/mp4");
        attach(&storage, &sound, "audio/mp4");
        backdate(&storage);
        let (_, _) = storage.import_video_bytes(b"fresh video").expect("again");
        storage.collect_garbage().expect("collects");
        assert!(storage.video_path(&kept).expect("path").is_some());
        assert!(storage.get_video_index(&kept).expect("gets").is_some());
        assert!(storage.video_path(&sound).expect("path").is_some());
        assert!(storage.video_path(&dropped).expect("path").is_none());
        assert!(!blob_path(&storage.blob_dir, &dropped).exists());
        assert!(storage.video_path(&fresh).expect("path").is_some());
    }

    /// Whether the video outlives the delete of another chat, long after it was attached.
    fn outlives_a_delete(storage: &Storage, hash: &str) -> bool {
        backdate(storage);
        storage.delete_chat("another").expect("deletes");
        storage.video_path(hash).expect("path").is_some()
    }

    fn file(content: &str) -> serde_json::Value {
        json!({"name": "a", "type": "video/mp4", "content": content})
    }

    #[test]
    fn a_video_of_an_earlier_version_or_a_step_stays_until_its_chat_goes() {
        for place in ["tail", "attachments", "step"] {
            let dir = tempfile::tempdir().expect("temp");
            let storage = Storage::open(dir.path()).expect("opens");
            let (hash, _) = storage.import_video_bytes(b"a video").expect("imports");
            let content = format!(
                "{VIDEO_REF_PREFIX}{}",
                json!({"kind": "video", "hash": hash})
            );
            let sent =
                json!({"id": "q2", "role": "user", "content": "", "attachments": [file(&content)]});
            let message = match place {
                "tail" => {
                    json!({"id": "m", "role": "user", "content": "new", "versions": [{"content": "old", "tail": [sent]}, {}]})
                }
                "attachments" => {
                    json!({"id": "m", "role": "user", "content": "new", "versions": [{"content": "old", "attachments": [file(&content)]}, {}]})
                }
                _ => {
                    json!({"id": "m", "role": "assistant", "content": "", "steps": [{"videoFrames": {"hash": hash, "times": [1]}}]})
                }
            };
            let chat = json!({"id": "c", "title": "T", "updatedAt": 1, "messages": [message]});
            storage
                .save_chat(&serde_json::from_value(chat).expect("a chat"))
                .expect("saves");

            assert!(outlives_a_delete(&storage, &hash), "{place}");
            storage.delete_chat("c").expect("deletes");
            assert_eq!(storage.video_path(&hash).expect("path"), None, "{place}");
        }
    }

    #[test]
    fn a_video_in_the_queue_stays_until_the_queue_goes() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (hash, _) = storage.import_video_bytes(b"a video").expect("imports");
        let content = format!(
            "{VIDEO_REF_PREFIX}{}",
            json!({"kind": "video", "hash": hash})
        );
        let queued = json!([{"id": "q", "content": "", "attachments": [file(&content)]}]);
        storage
            .save_queue(
                "c",
                &serde_json::from_value::<Vec<_>>(queued).expect("a queue"),
            )
            .expect("saves");

        assert!(outlives_a_delete(&storage, &hash));
        storage.delete_queue("c").expect("deletes");
        assert!(!outlives_a_delete(&storage, &hash));
    }

    #[test]
    fn a_cut_off_video_is_replaced_when_it_is_attached_again() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (hash, _) = storage.import_video_bytes(b"a video").expect("imports");
        let path = storage.video_path(&hash).expect("path").expect("stored");
        fs::write(&path, b"a v").expect("cuts it off");
        storage.import_video_bytes(b"a video").expect("again");
        assert_eq!(fs::read(&path).expect("reads"), b"a video");
    }

    #[test]
    fn a_video_the_window_still_holds_gets_a_new_grace_period() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (hash, _) = storage.import_video_bytes(b"a video").expect("imports");
        backdate(&storage);
        storage
            .keep_videos(&[hash.clone(), "unknown".into()])
            .expect("keeps");
        storage.delete_chat("another").expect("deletes");
        assert!(storage.video_path(&hash).expect("path").is_some());
        assert!(!outlives_a_delete(&storage, &hash));
    }

    #[test]
    fn no_video_goes_while_the_attachment_that_names_it_cannot_be_read() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (hash, _) = storage.import_video_bytes(b"a video").expect("imports");
        attach(&storage, &hash, "video/mp4");
        let content = format!("{VIDEO_REF_PREFIX}{{\"hash\":\"{hash}\"}}");
        let named = hex::encode(Sha256::digest(content.as_bytes()));
        crate::blobs::make_unreadable(&blob_path(&storage.blob_dir, &named));
        assert!(outlives_a_delete(&storage, &hash));
    }

    #[test]
    fn no_video_goes_while_the_messages_cannot_be_read() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (hash, _) = storage.import_video_bytes(b"a video").expect("imports");
        storage
            .lock()
            .expect("open")
            .execute_batch("ALTER TABLE messages RENAME COLUMN payload TO gone")
            .expect("renames");
        backdate(&storage);
        assert_eq!(storage.collect_garbage().expect("collects"), 0);
        assert!(storage.video_path(&hash).expect("path").is_some());
    }

    const PART: usize = 1 << 20;

    /// A video of three parts whose copy calls `midway` after the first.
    struct Slow<'a> {
        video: &'a [u8],
        at: usize,
        midway: Option<Box<dyn FnOnce() + 'a>>,
    }

    impl<'a> Slow<'a> {
        fn new(video: &'a [u8], midway: impl FnOnce() + 'a) -> Self {
            let midway: Option<Box<dyn FnOnce() + 'a>> = Some(Box::new(midway));
            let at = 0;
            Self { video, at, midway }
        }
    }

    impl Read for Slow<'_> {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.at > 0
                && let Some(midway) = self.midway.take()
            {
                midway();
            }
            let count = (&self.video[self.at..]).read(out)?;
            self.at += count;
            Ok(count)
        }
    }

    fn long_video() -> (Vec<u8>, String) {
        let video: Vec<u8> = (0..3 * PART).map(|at| (at % 251) as u8).collect();
        let hash = hex::encode(Sha256::digest(&video));
        (video, hash)
    }

    /// The unfinished copies in a blob folder.
    fn copies(blob_dir: &Path) -> Vec<PathBuf> {
        let entries = fs::read_dir(blob_dir).expect("lists");
        entries
            .map(|entry| entry.expect("an entry").path())
            .filter(|path| path.is_file())
            .collect()
    }

    fn assert_stored_whole(storage: &Storage, hash: &str, video: &[u8]) {
        let path = storage.video_path(hash).expect("path").expect("stored");
        assert!(fs::read(path).expect("reads") == video);
        assert_eq!(copies(&storage.blob_dir), Vec::<PathBuf>::new());
    }

    #[test]
    fn a_copy_leaves_the_connection_free() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (video, hash) = long_video();
        let mut midway = false;
        let mut slow = Slow::new(&video, || {
            midway = storage.conn.try_lock().is_ok();
        });
        let stored = storage.import("importVideo", &mut slow).expect("imports");
        drop(slow);
        assert!(midway);
        assert_eq!(stored, (hash.clone(), video.len() as u64));
        assert_stored_whole(&storage, &hash, &video);
    }

    #[test]
    fn a_clean_up_during_a_copy_leaves_it_alone() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (video, hash) = long_video();
        // The same video from long ago, which nothing uses, goes while the new copy is under way.
        storage.import_video_bytes(&video).expect("imports");
        backdate(&storage);
        let mut slow = Slow::new(&video, || {
            assert!(storage.conn.try_lock().is_ok());
            assert_eq!(storage.collect_garbage().expect("collects"), 1);
            assert_eq!(storage.video_path(&hash).expect("path"), None);
            drop(Storage::open(dir.path()).expect("a second open"));
            assert_eq!(copies(&storage.blob_dir).len(), 1);
        });
        storage.import("importVideo", &mut slow).expect("imports");
        assert_stored_whole(&storage, &hash, &video);
        storage.collect_garbage().expect("collects");
        assert_stored_whole(&storage, &hash, &video);
    }

    #[test]
    fn two_copies_of_one_video_at_once_end_in_one_whole_file() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (video, hash) = long_video();
        let mut slow = Slow::new(&video, || {
            assert!(storage.conn.try_lock().is_ok());
            storage.import_video_bytes(&video).expect("the other one");
            assert_eq!(copies(&storage.blob_dir).len(), 1);
        });
        storage.import("importVideo", &mut slow).expect("imports");
        assert_stored_whole(&storage, &hash, &video);

        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| storage.import_video_bytes(&video).expect("imports"));
            }
        });
        assert_stored_whole(&storage, &hash, &video);
    }

    #[test]
    fn closing_during_a_copy_ends_it_and_leaves_nothing() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (video, hash) = long_video();
        let mut slow = Slow::new(&video, || {
            assert!(storage.conn.try_lock().is_ok());
            storage.close();
        });
        let stopped = storage.import("importVideo", &mut slow);
        assert!(matches!(stopped, Err(StorageError::Closed)));
        // It did not read on to the end.
        assert!(slow.at < video.len());
        drop(slow);
        assert_eq!(copies(&storage.blob_dir), Vec::<PathBuf>::new());
        let storage = Storage::open(dir.path()).expect("opens again");
        assert_eq!(storage.video_path(&hash).expect("path"), None);
        storage.import_video_bytes(&video).expect("imports");
        assert_stored_whole(&storage, &hash, &video);
    }

    #[test]
    fn a_copy_the_app_was_killed_in_never_counts_and_goes_after_a_day() {
        let dir = tempfile::tempdir().expect("temp");
        let killed = tempfile::tempdir().expect("temp");
        let storage = Storage::open(dir.path()).expect("opens");
        let (video, hash) = long_video();
        let left = killed.path().join("blobs");
        // What is on disk halfway through is what a killed app leaves.
        let mut slow = Slow::new(&video, || {
            assert!(!blob_path(&storage.blob_dir, &hash).exists());
            fs::create_dir(&left).expect("a folder");
            let half = &copies(&storage.blob_dir)[0];
            assert_eq!(fs::metadata(half).expect("size").len(), PART as u64);
            fs::copy(half, left.join(half.file_name().expect("a name"))).expect("copies");
        });
        storage.import("importVideo", &mut slow).expect("imports");

        let after = Storage::open(killed.path()).expect("opens");
        assert_eq!(after.video_path(&hash).expect("path"), None);
        after.import_video_bytes(&video).expect("imports");
        let path = after.video_path(&hash).expect("path").expect("stored");
        assert!(fs::read(path).expect("reads") == video);
        after.close();

        let half = copies(&left).remove(0);
        let other = left.join("notes.txt");
        for file in [&half, &other] {
            let aged = File::options().append(true).create(true).open(file);
            let day_ago = std::time::SystemTime::now() - UNFINISHED_FOR - Duration::from_secs(60);
            aged.expect("opens").set_modified(day_ago).expect("ages");
        }
        let after = Storage::open(killed.path()).expect("opens");
        assert_eq!(copies(&left), [other]);
        assert!(after.video_path(&hash).expect("path").is_some());
    }

    #[test]
    fn reads_the_hash_from_a_reference() {
        let hash = "a".repeat(64);
        let content = format!("{VIDEO_REF_PREFIX}{{\"kind\":\"video\",\"hash\":\"{hash}\"}}");
        assert_eq!(video_hash_of(&content), Some(hash));
        assert_eq!(video_hash_of("draggy-video:{\"hash\":\"../x\"}"), None);
        assert_eq!(video_hash_of("data:video/mp4;base64,AAAA"), None);
    }
}
