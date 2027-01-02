//! The files attached to messages that are not sent yet. Their content lies beside that of sent ones, so a picture
//! is not stored twice when its message goes out.

use rusqlite::{Connection, OptionalExtension, params};
use serde::{Deserialize, Serialize};

use crate::blobs::{blob_path, drop_unused, is_whole, read_blob, write_blob};
use crate::research::table_exists;
use crate::videos::video_hash_of;
use crate::{Storage, StorageError};

/// Created on first save, not at open, as the queues' table is. `media_hash` names the video or sound that the content
/// only refers to.
pub(crate) const DRAFT_SCHEMA: &str = r#"
  CREATE TABLE IF NOT EXISTS draft_files (
    draft      TEXT NOT NULL,
    position   INTEGER NOT NULL,
    name       TEXT NOT NULL,
    type       TEXT NOT NULL,
    blob_hash  TEXT NOT NULL,
    media_hash TEXT,
    PRIMARY KEY (draft, position)
  );
"#;

/// Drafts of chats that do not exist yet outlive a deletion of all chats, as their words do.
const NEW_CHATS: &str = "draft_new_*";

/// A file to keep: with its content, or with only the hash an earlier save gave for it.
#[derive(Clone, Debug, Deserialize)]
pub struct DraftFile {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default)]
    pub content: Option<String>,
    #[serde(default)]
    pub hash: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct KeptFile {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub content: String,
    pub hash: String,
}

/// What is left of a draft's files. `gone` names those whose content is no longer on disk.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct KeptFiles {
    pub files: Vec<KeptFile>,
    pub gone: Vec<String>,
}

impl Storage {
    /// Replaces the files of a draft and answers their hashes. None, and nothing changed, when one came with only a
    /// hash whose content is not there any more.
    pub fn save_draft_files(
        &self,
        draft: &str,
        files: &[DraftFile],
    ) -> Result<Option<Vec<String>>, StorageError> {
        self.write("saveDraftFiles", |conn| {
            let tx = conn.transaction()?;
            if files.is_empty() && !table_exists(&tx, "draft_files")? {
                return Ok(Some(Vec::new()));
            }
            tx.execute_batch(DRAFT_SCHEMA)?;
            let before = hashes_of(&tx, draft)?;
            tx.execute("DELETE FROM draft_files WHERE draft = ?1", [draft])?;
            let mut hashes = Vec::new();
            for (position, file) in files.iter().enumerate() {
                let (hash, media) = match (&file.content, &file.hash) {
                    (Some(content), _) => {
                        let hash = write_blob(&tx, &self.blob_dir, content)?;
                        (hash, video_hash_of(content))
                    }
                    (None, Some(hash)) if self.has_blob(&tx, hash)? => {
                        let media = match is_media(&file.kind) {
                            true => video_hash_of(&read_blob(&self.blob_dir, hash)?),
                            false => None,
                        };
                        (hash.clone(), media)
                    }
                    _ => return Ok(None),
                };
                tx.prepare_cached(
                    "INSERT INTO draft_files (draft, position, name, type, blob_hash, media_hash)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?
                .execute(params![
                    draft,
                    i64::try_from(position).unwrap_or(i64::MAX),
                    file.name,
                    file.kind,
                    hash,
                    media
                ])?;
                hashes.push(hash);
            }
            tx.commit()?;
            drop_unused(conn, &self.blob_dir, &before)?;
            Ok(Some(hashes))
        })
    }

    pub fn load_draft_files(&self, draft: &str) -> Result<KeptFiles, StorageError> {
        let conn = self.lock()?;
        let mut kept = KeptFiles::default();
        if !table_exists(&conn, "draft_files")? {
            return Ok(kept);
        }
        let rows = conn
            .prepare_cached(
                "SELECT name, type, blob_hash, media_hash FROM draft_files WHERE draft = ?1 ORDER BY position",
            )?
            .query_map([draft], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<rusqlite::Result<Vec<(String, String, String, Option<String>)>>>()?;
        for (name, kind, hash, media) in rows {
            let is_gone = media.is_some_and(|media| !blob_path(&self.blob_dir, &media).is_file());
            if is_gone || !self.has_blob(&conn, &hash)? {
                kept.gone.push(name);
                continue;
            }
            kept.files.push(KeptFile {
                name,
                kind,
                content: read_blob(&self.blob_dir, &hash)?,
                hash,
            });
        }
        Ok(kept)
    }

    /// Whether this content is stored, in full.
    fn has_blob(&self, conn: &Connection, hash: &str) -> Result<bool, StorageError> {
        let bytes: Option<i64> = conn
            .prepare_cached("SELECT bytes FROM blobs WHERE hash = ?1")?
            .query_row([hash], |row| row.get(0))
            .optional()?;
        Ok(bytes
            .and_then(|bytes| u64::try_from(bytes).ok())
            .is_some_and(|bytes| is_whole(&blob_path(&self.blob_dir, hash), bytes)))
    }
}

fn is_media(kind: &str) -> bool {
    kind.starts_with("video/") || kind.starts_with("audio/")
}

fn hashes_of(conn: &Connection, draft: &str) -> Result<Vec<String>, StorageError> {
    Ok(conn
        .prepare_cached("SELECT DISTINCT blob_hash FROM draft_files WHERE draft = ?1")?
        .query_map([draft], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?)
}

/// Removes the files of a deleted chat's draft. Their content goes with the clean-up that follows a deletion.
pub(crate) fn delete_rows(conn: &Connection, chat_id: &str) -> Result<(), StorageError> {
    if table_exists(conn, "draft_files")? {
        conn.execute(
            "DELETE FROM draft_files WHERE draft = 'draft_' || ?1",
            [chat_id],
        )?;
    }
    Ok(())
}

pub(crate) fn clear_rows(conn: &Connection) -> Result<(), StorageError> {
    if table_exists(conn, "draft_files")? {
        conn.execute(
            "DELETE FROM draft_files WHERE draft NOT GLOB ?1",
            [NEW_CHATS],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;

    use super::*;

    fn file(name: &str, content: &str) -> DraftFile {
        DraftFile {
            name: name.into(),
            kind: "image/png".into(),
            content: Some(content.into()),
            hash: None,
        }
    }

    fn names(storage: &Storage, draft: &str) -> Vec<String> {
        let kept = storage.load_draft_files(draft).expect("loads");
        kept.files.into_iter().map(|file| file.name).collect()
    }

    fn store(folder: &Path) -> Storage {
        Storage::open(folder).expect("opens")
    }

    fn save(storage: &Storage, draft: &str, files: &[DraftFile]) -> Vec<String> {
        let hashes = storage.save_draft_files(draft, files).expect("saves");
        hashes.expect("has every content")
    }

    #[test]
    fn files_of_several_drafts_come_back_in_their_order_after_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let storage = store(dir.path());
        save(
            &storage,
            "draft_c",
            &[file("b.png", "two"), file("a.png", "one")],
        );
        save(&storage, "draft_new_chat", &[file("c.png", "one")]);
        drop(storage);

        let storage = store(dir.path());
        let kept = storage.load_draft_files("draft_c").expect("loads");
        assert_eq!(kept.files[0].content, "two");
        assert_eq!(names(&storage, "draft_c"), ["b.png", "a.png"]);
        assert_eq!(names(&storage, "draft_new_chat"), ["c.png"]);
    }

    #[test]
    fn content_goes_once_and_then_only_its_hash() {
        let dir = tempfile::tempdir().unwrap();
        let storage = store(dir.path());
        let hash = save(&storage, "draft_c", &[file("a.png", "one")]).remove(0);
        let known = DraftFile {
            content: None,
            hash: Some(hash.clone()),
            ..file("a.png", "")
        };
        save(&storage, "draft_c", &[known.clone(), file("b.png", "two")]);
        assert_eq!(names(&storage, "draft_c"), ["a.png", "b.png"]);

        // Taken out of the only draft that had it, so the content is gone and has to be sent again.
        save(&storage, "draft_c", &[]);
        assert!(!blob_path(&storage.blob_dir, &hash).exists());
        let refused = storage.save_draft_files("draft_c", &[known]).expect("runs");
        assert_eq!(refused, None);
    }

    #[test]
    fn a_deleted_chat_takes_its_files_along_and_no_others() {
        let dir = tempfile::tempdir().unwrap();
        let storage = store(dir.path());
        let hash = save(&storage, "draft_c", &[file("a.png", "one")]).remove(0);
        save(&storage, "draft_d", &[file("b.png", "two")]);
        save(&storage, "draft_new_chat", &[file("c.png", "three")]);

        storage.delete_chat("c").expect("deletes");
        assert!(names(&storage, "draft_c").is_empty());
        assert!(!blob_path(&storage.blob_dir, &hash).exists());
        assert_eq!(names(&storage, "draft_d"), ["b.png"]);

        storage.clear_chats().expect("clears");
        assert!(names(&storage, "draft_d").is_empty());
        assert_eq!(names(&storage, "draft_new_chat"), ["c.png"]);
    }

    #[test]
    fn a_file_whose_content_is_gone_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let storage = store(dir.path());
        let (video, _) = storage.import_video_bytes(b"film").expect("imports");
        let clip = DraftFile {
            kind: "video/mp4".into(),
            ..file(
                "clip.mp4",
                &format!("draggy-video:{{\"hash\":\"{video}\"}}"),
            )
        };
        let hashes = save(
            &storage,
            "draft_c",
            &[file("a.png", "one"), clip, file("b.png", "two")],
        );
        assert_eq!(names(&storage, "draft_c").len(), 3);

        fs::remove_file(blob_path(&storage.blob_dir, &hashes[0])).expect("removes");
        fs::remove_file(blob_path(&storage.blob_dir, &video)).expect("removes");
        let kept = storage.load_draft_files("draft_c").expect("loads");
        assert_eq!(kept.gone, ["a.png", "clip.mp4"]);
        assert_eq!(names(&storage, "draft_c"), ["b.png"]);
    }

    #[test]
    fn a_video_in_a_draft_is_in_use() {
        let dir = tempfile::tempdir().unwrap();
        let storage = store(dir.path());
        let (video, _) = storage.import_video_bytes(b"film").expect("imports");
        let clip = DraftFile {
            kind: "video/mp4".into(),
            ..file(
                "clip.mp4",
                &format!("draggy-video:{{\"hash\":\"{video}\"}}"),
            )
        };
        save(&storage, "draft_c", &[clip]);
        let age = "UPDATE video_index SET created_at = 0";
        storage.lock().unwrap().execute(age, []).expect("ages");
        storage.collect_garbage().expect("collects");
        assert_eq!(names(&storage, "draft_c"), ["clip.mp4"]);

        save(&storage, "draft_c", &[]);
        storage.collect_garbage().expect("collects");
        assert!(!blob_path(&storage.blob_dir, &video).exists());
    }
}
