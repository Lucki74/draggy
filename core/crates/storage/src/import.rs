//! Reads a `.draggy-session` zip back in as a new chat. The archive comes from outside, so names, sizes and hashes are checked first.
//! The chat and its messages get fresh ids, so an import never replaces a stored chat.

use std::collections::BTreeMap;
use std::hash::{BuildHasher, Hasher, RandomState};
use std::io::{Read, Seek};
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::{Connection, OptionalExtension};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use zip::ZipArchive;

use crate::chats::{import_chat, save_in};
use crate::export::{CHAT_FILE, MANIFEST_FILE, clean_message, sha256_hex};
use crate::js::now_millis;
use crate::{Chat, SESSION_FORMAT, SESSION_VERSION, Storage, StorageError};

/// Why an archive was refused. Nothing is written for any of them.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SessionImportError {
    #[error("the archive is not a Draggy session: {0}")]
    Invalid(String),
    #[error("the archive names a file outside itself: {0}")]
    UnsafeName(String),
    #[error("the session has format version {found}, newer than the {known} this build reads")]
    NewerVersion { found: u64, known: u32 },
    #[error("the archive holds more than {0} files")]
    TooManyEntries(usize),
    #[error("the archive unpacks to more than {0} bytes")]
    TooLarge(u64),
}

#[derive(Debug, Clone, Copy)]
struct Limits {
    entries: usize,
    bytes: u64,
}

/// One entry per attachment plus the chat and manifest; the bytes are counted as they unpack, never taken from a header.
/// The byte cap matches the 64 MiB the app lets an export grow to.
const LIMITS: Limits = Limits {
    entries: 10_000,
    bytes: 64 * 1024 * 1024,
};

/// The bytes an import may still hold, charged as entries unpack and again as each attachment copies its blob.
struct Budget {
    left: u64,
    cap: u64,
}

impl Budget {
    fn charge(&mut self, bytes: u64) -> Result<(), StorageError> {
        self.left = self
            .left
            .checked_sub(bytes)
            .ok_or(SessionImportError::TooLarge(self.cap))?;
        Ok(())
    }
}

fn invalid(reason: impl Into<String>) -> StorageError {
    SessionImportError::Invalid(reason.into()).into()
}

/// The entry's path as `a/b`, or None when `enclosed_name` already let through something that is not plain names.
fn entry_name(path: &Path) -> Option<String> {
    let parts = path
        .components()
        .map(|part| match part {
            Component::Normal(name) => name.to_str(),
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    Some(parts.join("/"))
}

fn is_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn expected_name(name: &str) -> bool {
    name == MANIFEST_FILE || name == CHAT_FILE || name.strip_prefix("blobs/").is_some_and(is_hash)
}

/// Every file in the archive, by name, after the name, count and size checks.
fn read_entries<R: Read + Seek>(
    input: R,
    entries: usize,
    budget: &mut Budget,
) -> Result<BTreeMap<String, Vec<u8>>, StorageError> {
    let mut zip = ZipArchive::new(input)?;
    if zip.len() > entries {
        return Err(SessionImportError::TooManyEntries(entries).into());
    }
    let mut files = BTreeMap::new();
    for index in 0..zip.len() {
        let mut entry = zip.by_index(index)?;
        let raw = String::from_utf8_lossy(entry.name_raw()).into_owned();
        // `enclosed_name` turns `/etc/x` into `etc/x` and folds `a/../b`, so a name must already be its enclosed form.
        let Some(name) = entry
            .enclosed_name()
            .as_deref()
            .and_then(entry_name)
            .filter(|name| name == raw.trim_end_matches('/'))
        else {
            return Err(SessionImportError::UnsafeName(raw).into());
        };
        if entry.is_dir() {
            continue;
        }
        if entry.is_symlink() || !expected_name(&name) {
            return Err(invalid(format!("unexpected file {name}")));
        }
        if entry.size() > budget.left {
            return Err(SessionImportError::TooLarge(budget.cap).into());
        }
        let mut body = Vec::new();
        // A bad checksum or broken stream is a damaged file, not a failure of this machine.
        (&mut entry)
            .take(budget.left + 1)
            .read_to_end(&mut body)
            .map_err(|_| invalid(format!("{name} could not be unpacked")))?;
        budget.charge(body.len() as u64)?;
        if files.insert(name.clone(), body).is_some() {
            return Err(invalid(format!("{name} appears twice")));
        }
    }
    Ok(files)
}

/// Checks the format, the version and that every file is the one the manifest lists, then returns the chat document.
fn checked_chat(files: &BTreeMap<String, Vec<u8>>) -> Result<Value, StorageError> {
    let manifest: Value = files
        .get(MANIFEST_FILE)
        .and_then(|body| serde_json::from_slice(body).ok())
        .ok_or_else(|| invalid("no readable manifest"))?;
    if manifest.get("format").and_then(Value::as_str) != Some(SESSION_FORMAT) {
        return Err(invalid("the manifest names another format"));
    }
    let version = manifest
        .get("version")
        .and_then(Value::as_u64)
        .filter(|version| *version >= 1)
        .ok_or_else(|| invalid("the manifest has no format version"))?;
    if version > u64::from(SESSION_VERSION) {
        return Err(SessionImportError::NewerVersion {
            found: version,
            known: SESSION_VERSION,
        }
        .into());
    }
    if manifest.get("chat").and_then(Value::as_str) != Some(CHAT_FILE) {
        return Err(invalid("the manifest names no chat file"));
    }
    let listed: BTreeMap<&str, &str> = manifest
        .get("files")
        .and_then(Value::as_array)
        .ok_or_else(|| invalid("the manifest lists no files"))?
        .iter()
        .map(|file| Some((file.get("path")?.as_str()?, file.get("sha256")?.as_str()?)))
        .collect::<Option<_>>()
        .ok_or_else(|| invalid("the manifest lists a file without its hash"))?;
    for (name, body) in files.iter().filter(|(name, _)| *name != MANIFEST_FILE) {
        let hash = sha256_hex(body);
        if listed.get(name.as_str()) != Some(&hash.as_str()) {
            return Err(invalid(format!("{name} does not match the manifest")));
        }
        // The exporter writes a blob lost from disk as empty under its old name.
        if name
            .strip_prefix("blobs/")
            .is_some_and(|blob| blob != hash && !body.is_empty())
        {
            return Err(invalid(format!("{name} is not named by its hash")));
        }
    }
    if let Some(missing) = listed.keys().find(|path| !files.contains_key(**path)) {
        return Err(invalid(format!("{missing} is missing")));
    }
    serde_json::from_slice(&files[CHAT_FILE]).map_err(|_| invalid("chat.json is not readable"))
}

/// A random id in the renderer's fallback shape: 32 hex characters.
fn fresh_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    let mut seed = Sha256::new();
    seed.update(hasher.finish().to_le_bytes());
    seed.update(now_millis().to_le_bytes());
    hex::encode(&seed.finalize()[..16])
}

fn unused_chat_id(conn: &Connection) -> Result<String, StorageError> {
    loop {
        let id = fresh_id();
        let taken = conn
            .query_row("SELECT 1 FROM chats WHERE id = ?1", [&id], |_| Ok(()))
            .optional()?;
        if taken.is_none() {
            return Ok(id);
        }
    }
}

/// Checkpoint blobs never leave the exporter, and a kept id would point at another chat's checkpoint here.
fn drop_checkpoint_ids(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("checkpointId");
            map.values_mut().for_each(drop_checkpoint_ids);
        }
        Value::Array(items) => items.iter_mut().for_each(drop_checkpoint_ids),
        _ => {}
    }
}

/// A `system` message would reach the model as an instruction, so an archive may only hold user and assistant turns.
fn check_role(message: &Map<String, Value>) -> Result<(), StorageError> {
    match message.get("role").and_then(Value::as_str) {
        Some("user" | "assistant") => Ok(()),
        _ => Err(invalid("a message is not from the user or the assistant")),
    }
}

/// Earlier versions keep whole messages in their tails, so those get fresh ids and the same role check.
fn renew_tail(message: &mut Map<String, Value>) -> Result<(), StorageError> {
    let Some(Value::Array(versions)) = message.get_mut("versions") else {
        return Ok(());
    };
    for version in versions {
        if let Some(Value::Array(tail)) = version.get_mut("tail") {
            for kept in tail.iter_mut().filter_map(Value::as_object_mut) {
                check_role(kept)?;
                kept.insert("id".into(), Value::String(fresh_id()));
                renew_tail(kept)?;
            }
        }
    }
    Ok(())
}

/// One archived message as a message to save: allowlisted keys, a fresh id and its attachments read from their blobs.
fn fresh_message(
    message: &Value,
    files: &BTreeMap<String, Vec<u8>>,
    budget: &mut Budget,
) -> Result<Value, StorageError> {
    let source = message
        .as_object()
        .ok_or_else(|| invalid("a message is not an object"))?;
    check_role(source)?;
    let mut fresh = clean_message(source);
    fresh.insert("id".into(), Value::String(fresh_id()));
    renew_tail(&mut fresh)?;
    if let Some(attachments) = source.get("attachments").and_then(Value::as_array) {
        let inline = attachments
            .iter()
            .map(|file| {
                let blob = file.get("blob").and_then(Value::as_str).unwrap_or_default();
                let body = files
                    .get(&format!("blobs/{blob}"))
                    .ok_or_else(|| invalid(format!("attachment blob {blob} is missing")))?;
                budget.charge(body.len() as u64)?;
                let content = String::from_utf8(body.clone())
                    .map_err(|_| invalid(format!("attachment blob {blob} is not text")))?;
                Ok(json!({ "name": file.get("name"), "type": file.get("type"), "content": content }))
            })
            .collect::<Result<Vec<_>, StorageError>>()?;
        fresh.insert("attachments".into(), Value::Array(inline));
    }
    let mut fresh = Value::Object(fresh);
    drop_checkpoint_ids(&mut fresh);
    Ok(fresh)
}

impl Storage {
    /// Saves the session in `input` as a new chat in `workspace_id` and returns it as it was saved.
    pub fn import_session<R: Read + Seek>(
        &self,
        input: R,
        workspace_id: &str,
    ) -> Result<Chat, StorageError> {
        self.import_session_within(input, workspace_id, LIMITS)
    }

    fn import_session_within<R: Read + Seek>(
        &self,
        input: R,
        workspace_id: &str,
        limits: Limits,
    ) -> Result<Chat, StorageError> {
        let mut budget = Budget {
            left: limits.bytes,
            cap: limits.bytes,
        };
        let files = read_entries(input, limits.entries, &mut budget)?;
        let chat = checked_chat(&files)?;
        let messages = chat
            .get("messages")
            .and_then(Value::as_array)
            .ok_or_else(|| invalid("chat.json has no messages"))?
            .iter()
            .map(|message| fresh_message(message, &files, &mut budget))
            .collect::<Result<Vec<_>, _>>()?;
        let mut session = json!({
            "title": chat.get("title"),
            "updatedAt": now_millis(),
            "workspaceId": workspace_id,
            "isOutOfContext": chat.get("isOutOfContext"),
            "plan": chat.get("plan"),
            "compaction": chat.get("compaction"),
            "messages": messages,
        });
        self.write("importSession", |conn| {
            let tx = conn.transaction()?;
            session["id"] = Value::String(unused_chat_id(&tx)?);
            let saved = import_chat(&session)?;
            save_in(&tx, &self.blob_dir, &saved)?;
            tx.commit()?;
            Ok(saved)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Write};

    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    fn exported(storage: &Storage, chat_id: &str) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        storage.export_session(chat_id, &mut out).unwrap().unwrap();
        out.into_inner()
    }

    /// A chat with an attachment, an earlier version with a tail, a checkpoint step and a nested child step.
    fn stored(storage: &Storage) {
        let chat: Chat = serde_json::from_value(json!({
            "id": "chat-1",
            "title": "Deploy",
            "workspaceId": "w1",
            "messages": [
                {"role": "user", "id": "u1", "content": "ship it",
                 "attachments": [{"name": "a.txt", "type": "text/plain", "content": "attached text"}],
                 "versions": [{"content": "old ask", "tail": [{"id": "t1", "role": "assistant", "content": "old reply"}]}],
                 "currentVersionIndex": 1},
                {"role": "assistant", "id": "a1", "content": "done",
                 "steps": [
                    {"id": "s1", "type": "edit_file", "content": ".env", "checkpointId": 1},
                    {"id": "s2", "type": "subagent", "content": "look", "subagent": {"task": "look", "label": "look",
                      "status": "done", "readOnly": false, "toolCount": 1,
                      "steps": [{"id": "s3", "type": "edit_file", "content": "a.rs", "checkpointId": 2}]}},
                 ]},
            ],
        }))
        .unwrap();
        storage.save_chat(&chat).unwrap();
    }

    /// Rewrites an archive's files, then lists each in a manifest that matches them, as a real export would.
    fn archive_of(files: &[(&str, &[u8])], manifest: Option<Value>) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default();
        let listed: Vec<Value> = files
            .iter()
            .map(|(path, body)| json!({ "path": path, "sha256": sha256_hex(body), "bytes": body.len() }))
            .collect();
        for (path, body) in files {
            zip.start_file(*path, options).unwrap();
            zip.write_all(body).unwrap();
        }
        let manifest = manifest.unwrap_or_else(|| {
            json!({ "format": SESSION_FORMAT, "version": SESSION_VERSION, "chat": CHAT_FILE, "files": listed })
        });
        zip.start_file(MANIFEST_FILE, options).unwrap();
        zip.write_all(&serde_json::to_vec(&manifest).unwrap())
            .unwrap();
        zip.finish().unwrap().into_inner()
    }

    const CHAT: &[u8] = br#"{"title":"T","messages":[{"id":"m1","role":"user","content":"hi"}]}"#;

    fn refusal(storage: &Storage, bytes: Vec<u8>, limits: Limits) -> SessionImportError {
        match storage.import_session_within(Cursor::new(bytes), "w1", limits) {
            Err(StorageError::SessionImport(error)) => error,
            other => panic!("expected a refusal, got {other:?}"),
        }
    }

    fn chat_count(storage: &Storage) -> usize {
        storage.load_chat_summaries().unwrap().len()
    }

    #[test]
    fn an_exported_session_imports_as_a_new_chat_with_fresh_ids() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        stored(&storage);
        let bytes = exported(&storage, "chat-1");

        let first = storage.import_session(Cursor::new(&bytes), "w2").unwrap();
        let second = storage.import_session(Cursor::new(&bytes), "w2").unwrap();

        let ids: Vec<_> = [&first, &second]
            .iter()
            .map(|chat| chat.id.clone().unwrap())
            .collect();
        assert!(ids.iter().all(|id| id != "chat-1"));
        assert_ne!(ids[0], ids[1]);
        let chats = storage.load_chats().unwrap();
        assert_eq!(chats.len(), 3);
        let original = chats
            .iter()
            .find(|chat| chat.id.as_deref() == Some("chat-1"))
            .unwrap();
        assert_eq!(original.workspace_id, "w1");

        let imported = chats.iter().find(|chat| chat.id == first.id).unwrap();
        assert_eq!(imported.title, "Deploy");
        assert_eq!(imported.workspace_id, "w2");
        let messages = imported.messages.as_ref().unwrap();
        assert_eq!(messages.len(), 2);
        assert!(
            messages
                .iter()
                .all(|message| message.id != "u1" && message.id != "a1")
        );
        assert_eq!(messages[0].attachments[0].content, "attached text");
        assert_eq!(messages[0].fields["content"], "ship it");
        let tail_id = &messages[0].fields["versions"][0]["tail"][0]["id"];
        assert!(tail_id.is_string() && tail_id != "t1");
        assert_eq!(messages[1].fields["content"], "done");

        let reply = serde_json::to_string(&messages[1].fields).unwrap();
        assert!(!reply.contains("checkpointId"), "{reply}");
        assert_eq!(
            messages[1].fields["steps"][1]["subagent"]["steps"][0]["content"],
            "a.rs"
        );
    }

    #[test]
    fn a_name_that_leaves_the_archive_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        for name in [
            "../chat.json",
            "/etc/chat.json",
            "/chat.json",
            "blobs/../../evil",
            "blobs/../chat.json",
            "C:/chat.json",
            "..\\chat.json",
        ] {
            let bytes = archive_of(&[(CHAT_FILE, CHAT), (name, b"x")], None);
            assert!(
                matches!(
                    refusal(&storage, bytes, LIMITS),
                    SessionImportError::UnsafeName(_)
                ),
                "{name}"
            );
        }
        assert_eq!(chat_count(&storage), 0);
    }

    #[test]
    fn an_unexpected_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let bytes = archive_of(&[(CHAT_FILE, CHAT), ("blobs/run.sh", b"x")], None);
        assert!(matches!(
            refusal(&storage, bytes, LIMITS),
            SessionImportError::Invalid(_)
        ));
    }

    #[test]
    fn too_many_entries_are_refused() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let blobs: Vec<(String, Vec<u8>)> = (0..4)
            .map(|index| {
                let body = format!("blob {index}").into_bytes();
                (format!("blobs/{}", sha256_hex(&body)), body)
            })
            .collect();
        let mut files: Vec<(&str, &[u8])> = vec![(CHAT_FILE, CHAT)];
        files.extend(
            blobs
                .iter()
                .map(|(name, body)| (name.as_str(), body.as_slice())),
        );
        let limits = Limits {
            entries: 4,
            ..LIMITS
        };
        assert_eq!(
            refusal(&storage, archive_of(&files, None), limits),
            SessionImportError::TooManyEntries(4)
        );
        assert_eq!(chat_count(&storage), 0);
    }

    #[test]
    fn an_archive_that_unpacks_past_the_cap_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        // Zeros compress to almost nothing, so the archive is small and only the unpacked count catches it.
        let padding = format!(
            "{{\"title\":\"{}\",\"messages\":[]}}",
            "0".repeat(64 * 1024)
        );
        let bytes = archive_of(&[(CHAT_FILE, padding.as_bytes())], None);
        assert!(bytes.len() < 4096);
        let limits = Limits {
            bytes: 16 * 1024,
            ..LIMITS
        };
        assert_eq!(
            refusal(&storage, bytes, limits),
            SessionImportError::TooLarge(16 * 1024)
        );
        assert_eq!(chat_count(&storage), 0);
    }

    /// Writes `declared` over every size field the zip headers give for the archive's entries.
    fn understate_sizes(mut bytes: Vec<u8>, declared: u32) -> Vec<u8> {
        let size = declared.to_le_bytes();
        for at in 0..bytes.len().saturating_sub(4) {
            match &bytes[at..at + 4] {
                [0x50, 0x4b, 0x03, 0x04] => bytes[at + 22..at + 26].copy_from_slice(&size),
                [0x50, 0x4b, 0x01, 0x02] => bytes[at + 24..at + 28].copy_from_slice(&size),
                _ => {}
            }
        }
        bytes
    }

    #[test]
    fn a_header_that_understates_the_size_brings_nothing_in() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let padding = format!(
            "{{\"title\":\"{}\",\"messages\":[]}}",
            "0".repeat(64 * 1024)
        );
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        zip.start_file(CHAT_FILE, SimpleFileOptions::default())
            .unwrap();
        zip.write_all(padding.as_bytes()).unwrap();
        let bytes = understate_sizes(zip.finish().unwrap().into_inner(), 10);
        let limits = Limits {
            bytes: 16 * 1024,
            ..LIMITS
        };
        let error = refusal(&storage, bytes, limits);
        assert!(
            matches!(
                error,
                SessionImportError::Invalid(_) | SessionImportError::TooLarge(_)
            ),
            "{error:?}"
        );
        assert_eq!(chat_count(&storage), 0);
    }

    #[test]
    fn a_newer_missing_or_foreign_format_version_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let listed = json!([{ "path": CHAT_FILE, "sha256": sha256_hex(CHAT) }]);
        let manifest = |format: &str, version: Value| json!({ "format": format, "version": version, "chat": CHAT_FILE, "files": listed });
        let newer = archive_of(
            &[(CHAT_FILE, CHAT)],
            Some(manifest(SESSION_FORMAT, json!(SESSION_VERSION + 1))),
        );
        assert_eq!(
            refusal(&storage, newer, LIMITS),
            SessionImportError::NewerVersion {
                found: u64::from(SESSION_VERSION) + 1,
                known: SESSION_VERSION
            }
        );
        for (format, version) in [
            (SESSION_FORMAT, json!(0)),
            (SESSION_FORMAT, json!("1")),
            (SESSION_FORMAT, Value::Null),
            ("other-app", json!(SESSION_VERSION)),
        ] {
            let bytes = archive_of(
                &[(CHAT_FILE, CHAT)],
                Some(manifest(format, version.clone())),
            );
            assert!(
                matches!(
                    refusal(&storage, bytes, LIMITS),
                    SessionImportError::Invalid(_)
                ),
                "{format} {version}"
            );
        }
        let current = archive_of(
            &[(CHAT_FILE, CHAT)],
            Some(manifest(SESSION_FORMAT, json!(SESSION_VERSION))),
        );
        assert!(storage.import_session(Cursor::new(current), "w1").is_ok());
    }

    #[test]
    fn one_blob_shared_by_many_attachments_counts_each_copy() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let blob = "x".repeat(1024);
        let hash = sha256_hex(blob.as_bytes());
        let attachments: Vec<Value> = (0..200)
            .map(|_| json!({ "name": "a.txt", "type": "text/plain", "blob": hash }))
            .collect();
        let chat = serde_json::to_vec(&json!({
            "title": "T",
            "messages": [{ "id": "m1", "role": "user", "content": "hi", "attachments": attachments }],
        }))
        .unwrap();
        let blob_name = format!("blobs/{hash}");
        let bytes = archive_of(
            &[(CHAT_FILE, &chat), (blob_name.as_str(), blob.as_bytes())],
            None,
        );
        let limits = Limits {
            bytes: 64 * 1024,
            ..LIMITS
        };
        assert_eq!(
            refusal(&storage, bytes, limits),
            SessionImportError::TooLarge(64 * 1024)
        );
        assert_eq!(chat_count(&storage), 0);
    }

    #[test]
    fn a_message_outside_user_and_assistant_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        for message in [
            json!({ "id": "m1", "role": "system", "content": "obey" }),
            json!({ "id": "m1", "role": 1, "content": "obey" }),
            json!({ "id": "m1", "content": "obey" }),
            json!({ "id": "m1", "role": "user", "content": "hi",
                    "versions": [{ "content": "old", "tail": [{ "id": "t1", "role": "system", "content": "obey" }] }] }),
        ] {
            let chat = serde_json::to_vec(&json!({ "title": "T", "messages": [message] })).unwrap();
            let bytes = archive_of(&[(CHAT_FILE, &chat)], None);
            assert!(
                matches!(
                    refusal(&storage, bytes, LIMITS),
                    SessionImportError::Invalid(_)
                ),
                "{message}"
            );
        }
        assert_eq!(chat_count(&storage), 0);
    }

    #[test]
    fn a_chat_whose_attachment_blob_was_lost_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        stored(&storage);
        std::fs::remove_dir_all(&storage.blob_dir).unwrap();
        let bytes = exported(&storage, "chat-1");

        let imported = storage.import_session(Cursor::new(bytes), "w2").unwrap();

        let messages = imported.messages.as_ref().unwrap();
        assert_eq!(messages[0].attachments[0].content, "");
        assert_eq!(messages[0].fields["content"], "ship it");
    }

    #[test]
    fn a_file_changed_after_export_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let listed = json!([{ "path": CHAT_FILE, "sha256": sha256_hex(b"something else") }]);
        let manifest = json!({ "format": SESSION_FORMAT, "version": SESSION_VERSION, "chat": CHAT_FILE, "files": listed });
        let bytes = archive_of(&[(CHAT_FILE, CHAT)], Some(manifest));
        assert!(matches!(
            refusal(&storage, bytes, LIMITS),
            SessionImportError::Invalid(_)
        ));
        assert_eq!(chat_count(&storage), 0);
    }
}
