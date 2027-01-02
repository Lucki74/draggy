//! A chat as one `.draggy-session` zip: its messages and branches, attachment blobs and checkpoint metadata.
//! Steps and tool results are copied whole, file contents included; provider state, settings, grants, keys and checkpoint blobs stay out.

use std::io::{Seek, Write};

use rusqlite::OptionalExtension;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zip::ZipWriter;
use zip::write::SimpleFileOptions;

use crate::blobs::read_bytes;
use crate::chats::{chat_messages, read_payload};
use crate::checkpoints::{COLUMNS, checkpoint_from_row};
use crate::columns::{number_in, text_in};
use crate::js::{now_millis, parse_json};
use crate::{Storage, StorageError};

pub const SESSION_FORMAT: &str = "draggy-session";
/// Raised whenever a reader of an older version would misread the archive.
pub const SESSION_VERSION: u32 = 1;

pub(crate) const CHAT_FILE: &str = "chat.json";
pub(crate) const MANIFEST_FILE: &str = "manifest.json";

/// Message keys kept. Left out on purpose: `provider_state`, which a provider may treat as a credential.
const MESSAGE_KEYS: &[&str] = &[
    "id",
    "role",
    "content",
    "typedText",
    "thinkingContent",
    "textContent",
    "thoughtTime",
    "steps",
    "versions",
    "currentVersionIndex",
    "metrics",
    "fold",
    "toolResults",
    "failed",
    "error",
    "errorKind",
    "stopped",
    "cut",
    "ending",
    "interrupted",
    "notice",
    "skillDraft",
    "tail",
];

/// Keys kept on an earlier version of a message.
const VERSION_KEYS: &[&str] = &[
    "content",
    "thinkingContent",
    "textContent",
    "thoughtTime",
    "steps",
    "metrics",
    "toolResults",
    "failed",
    "error",
    "errorKind",
    "stopped",
    "cut",
    "ending",
    "attachments",
    "tail",
];

const ATTACHMENT_KEYS: &[&str] = &["name", "type", "content"];

/// What an export wrote, for the log: counts only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionExport {
    pub messages: usize,
    pub blobs: usize,
    pub checkpoints: usize,
}

fn pick(source: &Map<String, Value>, keys: &[&str]) -> Map<String, Value> {
    keys.iter()
        .filter_map(|key| {
            source
                .get(*key)
                .map(|value| ((*key).to_owned(), value.clone()))
        })
        .collect()
}

/// A stored message payload cut to the allowlist, with its versions and tails cut the same way.
pub(crate) fn clean_message(payload: &Map<String, Value>) -> Map<String, Value> {
    let mut message = pick(payload, MESSAGE_KEYS);
    if let Some(Value::Array(versions)) = message.get_mut("versions") {
        for version in versions.iter_mut() {
            if let Value::Object(fields) = version {
                *fields = clean_version(fields);
            }
        }
    }
    clean_tail(&mut message);
    message
}

fn clean_version(fields: &Map<String, Value>) -> Map<String, Value> {
    let mut version = pick(fields, VERSION_KEYS);
    if let Some(Value::Array(files)) = version.get_mut("attachments") {
        for file in files.iter_mut() {
            if let Value::Object(map) = file {
                *map = pick(map, ATTACHMENT_KEYS);
            }
        }
    }
    clean_tail(&mut version);
    version
}

/// A tail holds whole messages, inline attachments included, so each goes through the message allowlist again.
fn clean_tail(fields: &mut Map<String, Value>) {
    if let Some(Value::Array(tail)) = fields.get_mut("tail") {
        for message in tail.iter_mut() {
            if let Value::Object(map) = message {
                let attachments = map.get("attachments").cloned();
                *map = clean_message(map);
                if let Some(Value::Array(mut files)) = attachments {
                    for file in &mut files {
                        if let Value::Object(inner) = file {
                            *inner = pick(inner, ATTACHMENT_KEYS);
                        }
                    }
                    map.insert("attachments".into(), Value::Array(files));
                }
            }
        }
    }
}

/// SHA-256 in lowercase hex, as the app writes a digest.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The archive's `chat.json` document, the attachment blobs with the name of each, and the counts for the log.
type SessionChat = (Value, Vec<(String, String)>, SessionExport);

impl Storage {
    /// Writes the chat `chat_id` as a session archive. None when no such chat is stored.
    pub fn export_session<W: Write + Seek>(
        &self,
        chat_id: &str,
        out: W,
    ) -> Result<Option<SessionExport>, StorageError> {
        let Some((chat, blobs, summary)) = self.session_chat(chat_id)? else {
            return Ok(None);
        };
        let mut zip = ZipWriter::new(out);
        let options = SimpleFileOptions::default();
        let mut listed = Vec::new();
        let mut add = |zip: &mut ZipWriter<W>,
                       path: String,
                       bytes: &[u8]|
         -> Result<(), StorageError> {
            zip.start_file(path.as_str(), options)?;
            zip.write_all(bytes)?;
            listed.push(json!({ "path": path, "sha256": sha256_hex(bytes), "bytes": bytes.len() }));
            Ok(())
        };
        add(&mut zip, CHAT_FILE.to_owned(), &serde_json::to_vec(&chat)?)?;
        for (hash, name) in &blobs {
            // A blob file lost from disk loads as empty in the app, so the archive carries it as empty too.
            let bytes = read_bytes(&self.blob_dir, hash).map_err(|error| {
                let name = name.clone();
                StorageError::AttachmentUnread { name, error }
            })?;
            add(&mut zip, format!("blobs/{hash}"), &bytes)?;
        }
        let manifest = json!({
            "format": SESSION_FORMAT,
            "version": SESSION_VERSION,
            "exportedAt": now_millis(),
            "chat": CHAT_FILE,
            "files": listed,
        });
        zip.start_file(MANIFEST_FILE, options)?;
        zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
        zip.finish()?;
        Ok(Some(summary))
    }

    /// The archive's chat.json text alone, byte for byte, for a copy to the clipboard. None when no such chat is stored.
    pub fn session_json(&self, chat_id: &str) -> Result<Option<String>, StorageError> {
        let Some((chat, _, _)) = self.session_chat(chat_id)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::to_string(&chat)?))
    }

    fn session_chat(&self, chat_id: &str) -> Result<Option<SessionChat>, StorageError> {
        let conn = self.lock()?;
        let row = conn
            .query_row(
                "SELECT title, updated_at, is_out_of_context, compaction, workspace_id, plan FROM chats WHERE id = ?1",
                [chat_id],
                |row| {
                    Ok((
                        text_in(row, 0)?.unwrap_or_default(),
                        number_in(row, 1)?,
                        number_in(row, 2)? != 0.0,
                        text_in(row, 3)?,
                        text_in(row, 4)?,
                        text_in(row, 5)?,
                    ))
                },
            )
            .optional()?;
        let Some((title, updated_at, out_of_context, compaction, workspace_id, plan)) = row else {
            return Ok(None);
        };

        let stored = chat_messages(&conn, Some(chat_id), read_payload)?;
        let mut blobs: Vec<(String, String)> = Vec::new();
        let mut messages = Vec::with_capacity(stored.len());
        for (row_id, payload) in stored {
            let mut message = clean_message(&payload);
            let files: Vec<(String, String, String)> = conn
                .prepare_cached(
                    "SELECT name, type, blob_hash FROM attachments WHERE message_row_id = ?1 ORDER BY position ASC",
                )?
                .query_map([row_id], |row| {
                    let text = |at| Ok::<_, rusqlite::Error>(text_in(row, at)?.unwrap_or_default());
                    Ok((text(0)?, text(1)?, text(2)?))
                })?
                .collect::<rusqlite::Result<_>>()?;
            if !files.is_empty() {
                let refs: Vec<Value> = files
                    .into_iter()
                    .map(|(name, kind, hash)| {
                        if !blobs.iter().any(|(known, _)| *known == hash) {
                            blobs.push((hash.clone(), name.clone()));
                        }
                        json!({ "name": name, "type": kind, "blob": hash })
                    })
                    .collect();
                message.insert("attachments".into(), Value::Array(refs));
            }
            messages.push(Value::Object(message));
        }

        let checkpoints = conn
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM checkpoints WHERE chat_id = ?1 ORDER BY id ASC"
            ))?
            .query_map([chat_id], checkpoint_from_row)?
            .filter_map(|row| {
                row.inspect_err(|error| {
                    tracing::warn!(target: "storage.chats", error = %error, "a damaged checkpoint is left out of the export");
                })
                .ok()
            })
            .collect::<Vec<_>>();
        drop(conn);

        let summary = SessionExport {
            messages: messages.len(),
            blobs: blobs.len(),
            checkpoints: checkpoints.len(),
        };
        let chat = json!({
            "id": chat_id,
            "title": title,
            "updatedAt": updated_at,
            "workspaceId": workspace_id,
            "isOutOfContext": out_of_context,
            "plan": parse_json(plan.as_deref()),
            "compaction": parse_json(compaction.as_deref()),
            "messages": messages,
            "checkpoints": checkpoints,
        });

        Ok(Some((chat, blobs, summary)))
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use super::*;
    use crate::{Chat, CheckpointInput};

    const SECRET: &str = "sk-live-provider-state-token";
    const DOT_ENV: &str = "DATABASE_PASSWORD=hunter2";

    fn archive(storage: &Storage, chat_id: &str) -> (Vec<u8>, Option<SessionExport>) {
        let mut out = Cursor::new(Vec::new());
        let summary = storage.export_session(chat_id, &mut out).unwrap();
        (out.into_inner(), summary)
    }

    fn entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        (0..zip.len())
            .map(|index| {
                let mut file = zip.by_index(index).unwrap();
                let mut body = Vec::new();
                file.read_to_end(&mut body).unwrap();
                (file.name().unwrap().into_owned(), body)
            })
            .collect()
    }

    /// A chat in a workspace with settings and grants, provider state at every depth and a checkpoint blob.
    fn stored_chat(dir: &std::path::Path) -> Storage {
        let storage = Storage::open(dir).unwrap();
        let state = json!({ "instanceId": "openai-1", "state": { "token": SECRET } });
        storage
            .save_workspace(
                &serde_json::from_value(json!({
                    "id": "w1", "name": "Shop", "kind": "project",
                    "settings": { "apiKey": SECRET }, "grants": [{ "tool": SECRET }],
                }))
                .unwrap(),
            )
            .unwrap();
        storage
            .set_value("settings", &json!({ "openaiKey": SECRET }).to_string())
            .unwrap();
        let chat: Chat = serde_json::from_value(json!({
            "id": "chat-1",
            "title": "Deploy",
            "workspaceId": "w1",
            "messages": [
                {"role": "user", "id": "u1", "content": "ship it",
                 "attachments": [{"name": "a.txt", "type": "text/plain", "content": "attached text"}],
                 "versions": [{"content": "old ask", "provider_state": state,
                   "tail": [{"id": "t1", "role": "assistant", "content": "old reply", "provider_state": state,
                     "versions": [{"content": "older reply", "provider_state": state, "cut": true, "ending": "contextFull"}]}]}],
                 "currentVersionIndex": 1},
                {"role": "assistant", "id": "a1", "content": "done", "cut": true, "ending": "outputLimit", "provider_state": state, "future_field": SECRET,
                 "steps": [{"id": "s1", "type": "edit_file", "content": ".env", "checkpointId": 1,
                   "before": "DATABASE_PASSWORD=old", "after": "DATABASE_PASSWORD=new"}],
                 "toolResults": [{"name": "run_command", "stdout": "token printed by a command"}]},
            ],
        }))
        .unwrap();
        storage.save_chat(&chat).unwrap();
        let env_hash = sha256_hex(DOT_ENV.as_bytes());
        std::fs::create_dir_all(dir.join("checkpoints")).unwrap();
        std::fs::write(dir.join("checkpoints").join(&env_hash), DOT_ENV).unwrap();
        storage
            .add_checkpoint(&CheckpointInput {
                chat_id: Some("chat-1".into()),
                path: "/p/.env".into(),
                before_hash: Some(env_hash.clone()),
                after_hash: Some(env_hash),
                ..CheckpointInput::default()
            })
            .unwrap();
        storage
    }

    #[test]
    fn an_export_leaves_out_provider_state_settings_grants_keys_and_checkpoint_blobs() {
        let dir = tempfile::tempdir().unwrap();
        let storage = stored_chat(dir.path());

        let (bytes, summary) = archive(&storage, "chat-1");
        assert_eq!(
            summary,
            Some(SessionExport {
                messages: 2,
                blobs: 1,
                checkpoints: 1
            })
        );
        let files = entries(&bytes);
        for (name, body) in &files {
            let text = String::from_utf8_lossy(body);
            assert!(
                !text.contains(SECRET),
                "{name} holds a key, setting, grant or provider token"
            );
            assert!(!text.contains(DOT_ENV), "{name} holds a checkpoint blob");
            assert!(
                !text.contains("provider_state"),
                "{name} holds provider state"
            );
        }
        assert!(
            files
                .iter()
                .all(|(name, _)| !name.starts_with("checkpoints"))
        );

        let manifest: Value = serde_json::from_slice(&files.last().unwrap().1).unwrap();
        assert_eq!(manifest["format"], SESSION_FORMAT);
        assert_eq!(manifest["version"], SESSION_VERSION);
        for listed in manifest["files"].as_array().unwrap() {
            let (_, body) = files
                .iter()
                .find(|(name, _)| name == listed["path"].as_str().unwrap())
                .unwrap();
            assert_eq!(listed["sha256"], sha256_hex(body));
        }
    }

    #[test]
    fn an_export_keeps_what_the_chat_shows_file_contents_included() {
        let dir = tempfile::tempdir().unwrap();
        let storage = stored_chat(dir.path());
        let files = entries(&archive(&storage, "chat-1").0);

        let chat: Value = serde_json::from_slice(&files[0].1).unwrap();
        let first = &chat["messages"][0];
        assert_eq!(first["versions"][0]["tail"][0]["content"], "old reply");
        let older = &first["versions"][0]["tail"][0]["versions"][0];
        assert_eq!(older["cut"], true);
        assert_eq!(older["ending"], "contextFull");
        let blob = first["attachments"][0]["blob"].as_str().unwrap();
        assert!(
            files
                .iter()
                .any(|(name, body)| name == &format!("blobs/{blob}") && body == b"attached text")
        );
        let reply = &chat["messages"][1];
        assert_eq!(reply["cut"], true);
        assert_eq!(reply["ending"], "outputLimit");
        assert_eq!(reply["steps"][0]["checkpointId"], 1);
        assert_eq!(reply["steps"][0]["after"], "DATABASE_PASSWORD=new");
        assert_eq!(
            reply["toolResults"][0]["stdout"],
            "token printed by a command"
        );
        assert_eq!(chat["checkpoints"][0]["path"], "/p/.env");
    }

    #[test]
    fn an_unknown_chat_exports_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        assert_eq!(archive(&storage, "missing").1, None);
    }

    #[test]
    fn the_session_json_is_the_archives_chat_file_byte_for_byte() {
        let dir = tempfile::tempdir().unwrap();
        let storage = stored_chat(dir.path());
        let files = entries(&archive(&storage, "chat-1").0);
        let (name, body) = &files[0];
        assert_eq!(name, CHAT_FILE);

        let text = storage.session_json("chat-1").unwrap().unwrap();
        assert_eq!(text.as_bytes(), body.as_slice());
        assert!(!text.contains(SECRET) && !text.contains("provider_state"));
        assert_eq!(storage.session_json("missing").unwrap(), None);
    }
}
