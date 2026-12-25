//! Chats and their messages: saving and loading, summaries, deletes, import and full-text search.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, Row, params};
use serde::de::Error as _;
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value, json};

use crate::blobs::{collect_garbage, read_blob, write_blob};
use crate::chat_writes::message_count;
use crate::columns::{number_in, text_in};
use crate::js::{
    de_flag, de_number, de_text, is_truthy, js_text, now_millis, parse_any, parse_json, ser_number,
    sqlite_real_text, text_or_empty, utf16_prefix,
};
use crate::workspaces::DEFAULT_WORKSPACE_ID;
use crate::{Storage, StorageError, search_index};

/// How much of a message's text is indexed. Counted in UTF-16 units, as JavaScript counts string length.
const SEARCH_BODY_UNITS: usize = 20_000;
const SEARCH_LIMIT: i64 = 50;
/// Attachments stored in more bytes than this are left out of a chat's preview.
const PREVIEW_ATTACHMENT_BYTES: f64 = 256.0 * 1024.0;

const UPSERT_CHAT: &str =
    "INSERT INTO chats (id, title, updated_at, is_out_of_context, compaction, workspace_id, plan,
       pinned, generation, view)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
     ON CONFLICT(id) DO UPDATE SET
       title = excluded.title,
       updated_at = excluded.updated_at,
       is_out_of_context = excluded.is_out_of_context,
       compaction = excluded.compaction,
       workspace_id = excluded.workspace_id,
       plan = excluded.plan,
       pinned = excluded.pinned,
       generation = excluded.generation,
       view = excluded.view";

const INSERT_MESSAGE: &str =
    "INSERT INTO messages (id, chat_id, position, role, payload) VALUES (?1, ?2, ?3, ?4, ?5)";
const INSERT_ATTACHMENT: &str = "INSERT INTO attachments (message_row_id, position, name, type, blob_hash) VALUES (?1, ?2, ?3, ?4, ?5)";

/// One attachment. Its bytes are stored as a blob; `content` is filled in when a chat is loaded.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub content: String,
    /// The name as the search index reads it, where a falsy name such as 0 keeps its text. None when built in code.
    #[serde(skip)]
    index_name: Option<String>,
}

impl Attachment {
    fn search_name(&self) -> &str {
        self.index_name.as_deref().unwrap_or(&self.name)
    }
}

/// One message. Every key it was sent with stays, in the order it was sent, so the payload matches the reference's.
/// Without a role it cannot be saved, as the reference's NOT NULL column refuses it.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Message {
    /// The id as stored. A message sent with a falsy id is given `message-<position>` when a chat is read in.
    pub id: String,
    /// The role as sent. Text and numbers are stored; null is refused, as the reference refuses it.
    pub role: Value,
    /// Every key but `attachments`, with `id` and `role` where they were sent.
    pub fields: Map<String, Value>,
    pub attachments: Vec<Attachment>,
}

/// A chat with its messages. `plan` and `compaction` are kept as JSON; the store checks only what it needs.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chat {
    /// None is a row with no id, which the reference writes for a session sent without one.
    // TS quirk: such a row is never found again, since SQLite never matches NULL, so each save adds another.
    #[serde(deserialize_with = "de_chat_id")]
    pub id: Option<String>,
    #[serde(default, deserialize_with = "de_text")]
    pub title: String,
    #[serde(default, deserialize_with = "de_number", serialize_with = "ser_number")]
    pub updated_at: f64,
    #[serde(default, deserialize_with = "de_text")]
    pub workspace_id: String,
    #[serde(default)]
    pub plan: Option<Value>,
    #[serde(default, deserialize_with = "de_flag")]
    pub is_out_of_context: bool,
    /// Always false when loaded: a generation cannot survive a restart.
    #[serde(skip_deserializing, default)]
    pub is_generating: bool,
    #[serde(default)]
    pub compaction: Option<Value>,
    /// Left out of a loaded chat when false or missing, so builds before these fields read the same shape.
    #[serde(
        default,
        deserialize_with = "de_flag",
        skip_serializing_if = "is_false"
    )]
    pub pinned: bool,
    /// The model and effort last chosen in this chat. Stored only when it is an object.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub generation: Option<Value>,
    /// How much work the transcript shows. Stored only when it is text.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub view: Option<Value>,
    /// None when the session had no list of messages, which a save refuses.
    #[serde(default, deserialize_with = "de_messages")]
    pub messages: Option<Vec<Message>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatSummary {
    pub id: Option<String>,
    pub title: String,
    #[serde(serialize_with = "ser_number")]
    pub updated_at: f64,
    pub workspace_id: String,
    pub is_out_of_context: bool,
    pub message_count: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHit {
    pub chat_id: String,
    pub message_id: String,
    pub title: String,
    pub excerpt: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub chats: i64,
    pub messages: i64,
    /// The number of attachment blobs, not of attachments: one image pasted twice counts once.
    pub attachments: i64,
    pub attachment_bytes: i64,
}

/// A chat without its messages, which are null, and how many it has.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedChat {
    #[serde(flatten)]
    pub chat: Chat,
    pub message_count: i64,
}

/// A chat row as stored, before its messages are read.
struct ChatRow {
    id: Option<String>,
    title: String,
    updated_at: f64,
    is_out_of_context: bool,
    compaction: Option<String>,
    workspace_id: Option<String>,
    plan: Option<String>,
    pinned: bool,
    generation: Option<String>,
    view: Option<String>,
}

impl Storage {
    /// Replaces a chat and its messages in one transaction. An unchanged id overwrites, never duplicates.
    pub fn save_chat(&self, chat: &Chat) -> Result<(), StorageError> {
        self.write("saveChat", |conn| {
            let tx = conn.transaction()?;
            save_in(&tx, &self.blob_dir, chat)?;
            tx.commit()?;
            Ok(())
        })
    }

    pub fn load_chats(&self) -> Result<Vec<Chat>, StorageError> {
        let conn = self.lock()?;
        let mut chats = Vec::new();
        for row in chat_rows(&conn, None)? {
            let id = row.id.clone();
            match hydrate(&conn, row, |file| read_blob(&self.blob_dir, &file.hash)) {
                Ok(chat) => chats.push(chat),
                // One chat that cannot be read must not hide the others.
                Err(error) => {
                    tracing::error!(target: "storage.chats", chat = ?id, error = %error, "a chat cannot be read and is left out");
                }
            }
        }
        Ok(chats)
    }

    /// Every chat without its messages, so opening the app costs the same however long the chats are.
    pub fn list_chats(&self) -> Result<Vec<ListedChat>, StorageError> {
        let conn = self.lock()?;
        chat_rows(&conn, None)?
            .into_iter()
            .map(|row| {
                let message_count = match row.id.as_deref() {
                    Some(id) => message_count(&conn, id)?,
                    None => 0,
                };
                Ok(ListedChat {
                    chat: chat_of(row, None),
                    message_count,
                })
            })
            .collect()
    }

    /// One chat by its id, without reading the others. None when no such chat is stored.
    pub fn load_chat(&self, id: &str) -> Result<Option<Chat>, StorageError> {
        let conn = self.lock()?;
        chat_rows(&conn, Some(id))?
            .into_iter()
            .next()
            .map(|row| hydrate(&conn, row, |file| read_blob(&self.blob_dir, &file.hash)))
            .transpose()
    }

    /// A chat to show at once: the content of large attachments is left empty.
    /// The flag says whether any was. Such a copy must never be saved.
    pub fn load_chat_preview(&self, id: &str) -> Result<Option<(Chat, bool)>, StorageError> {
        let conn = self.lock()?;
        let Some(row) = chat_rows(&conn, Some(id))?.into_iter().next() else {
            return Ok(None);
        };
        let mut left_out = false;
        let chat = hydrate(&conn, row, |file| {
            if file.bytes > PREVIEW_ATTACHMENT_BYTES {
                left_out = true;
                return String::new();
            }
            read_blob(&self.blob_dir, &file.hash)
        })?;
        Ok(Some((chat, left_out)))
    }

    pub fn load_chat_summaries(&self) -> Result<Vec<ChatSummary>, StorageError> {
        let conn = self.lock()?;
        let mut statement = conn.prepare_cached(
            "SELECT c.id, c.title, c.updated_at, c.is_out_of_context, c.workspace_id,
                    (SELECT COUNT(*) FROM messages m WHERE m.chat_id = c.id) AS message_count
             FROM chats c ORDER BY c.updated_at DESC",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok(ChatSummary {
                    id: text_in(row, 0)?,
                    title: text_in(row, 1)?.unwrap_or_default(),
                    updated_at: number_in(row, 2)?,
                    is_out_of_context: number_in(row, 3)? != 0.0,
                    workspace_id: or_default_workspace(text_in(row, 4)?),
                    message_count: row.get(5)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn delete_chat(&self, id: &str) -> Result<(), StorageError> {
        self.write("deleteChat", |conn| {
            conn.execute("DELETE FROM chats WHERE id = ?1", [id])?;
            conn.execute("DELETE FROM message_search WHERE chat_id = ?1", [id])?;
            crate::queues::delete_rows(conn, id)?;
            collect_garbage(conn, &self.blob_dir)?;
            Ok(())
        })
    }

    pub fn clear_chats(&self) -> Result<(), StorageError> {
        self.write("clearChats", |conn| {
            conn.execute("DELETE FROM chats", [])?;
            conn.execute("DELETE FROM message_search", [])?;
            crate::queues::clear_rows(conn)?;
            collect_garbage(conn, &self.blob_dir)?;
            Ok(())
        })
    }

    /// Full-text search over message bodies. A query the index cannot parse returns nothing, never an error.
    pub fn search_chats(&self, query: &str) -> Vec<SearchHit> {
        let term = crate::js::js_trim(query);
        if term.is_empty() {
            return Vec::new();
        }
        let pattern = format!("\"{}\"*", term.replace('"', "\"\""));

        let Ok(conn) = self.lock() else {
            return Vec::new();
        };
        let outcome = conn
            .prepare_cached(
                "SELECT s.chat_id, s.message_id, c.title,
                    snippet(message_search, 2, '[', ']', '…', 12) AS excerpt
             FROM message_search s
             JOIN chats c ON c.id = s.chat_id
             WHERE message_search MATCH ?1
             ORDER BY rank
             LIMIT ?2",
            )
            .and_then(|mut statement| {
                statement
                    .query_map(params![pattern, SEARCH_LIMIT], |row| {
                        Ok(SearchHit {
                            chat_id: row.get(0)?,
                            message_id: row.get(1)?,
                            title: text_in(row, 2)?.unwrap_or_default(),
                            excerpt: text_in(row, 3)?.unwrap_or_default(),
                        })
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
            });

        match outcome {
            Ok(hits) => hits,
            Err(error) => {
                tracing::debug!(target: "storage.search", error = %error, "search refused the query");
                Vec::new()
            }
        }
    }

    /// Saves each session that has an id and skips the rest. Sessions arrive as the renderer sent them,
    /// and everything the database can hold is carried, which the reference's import did not do.
    pub fn import_sessions(&self, sessions: &[Value]) -> usize {
        if self.is_closed() {
            return 0;
        }
        let mut imported = 0;
        for session in sessions {
            let Some(id) = session.get("id").filter(|id| is_truthy(*id)) else {
                continue;
            };
            let chat = match import_chat(session) {
                Ok(chat) => chat,
                Err(error) => {
                    tracing::error!(target: "storage.import", chat = %js_text(id), error = %error, "import failed for a chat");
                    continue;
                }
            };
            match self.save_chat(&chat) {
                Ok(()) => imported += 1,
                Err(error) => {
                    tracing::error!(target: "storage.import", chat = %js_text(id), error = %error, "import failed for a chat");
                }
            }
        }
        tracing::info!(target: "storage.import", imported, "imported chats");
        imported
    }

    pub fn stats(&self) -> Result<Stats, StorageError> {
        let conn = self.lock()?;
        let chats = conn.query_row("SELECT COUNT(*) FROM chats", [], |row| row.get(0))?;
        let messages = conn.query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
        let (attachments, attachment_bytes) = conn.query_row(
            "SELECT COUNT(*), COALESCE(SUM(bytes), 0) FROM blobs",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(Stats {
            chats,
            messages,
            attachments,
            attachment_bytes,
        })
    }
}

pub(crate) fn save_in(conn: &Connection, blob_dir: &Path, chat: &Chat) -> Result<(), StorageError> {
    let Some(messages) = chat.messages.as_deref() else {
        return Err(StorageError::MessagesMissing);
    };
    write_chat_row(conn, chat)?;
    replace_messages(conn, blob_dir, chat.id.as_deref(), messages)
}

/// Writes a chat's own fields, leaving its messages alone.
pub(crate) fn write_chat_row(conn: &Connection, chat: &Chat) -> Result<(), StorageError> {
    let workspace_id = if chat.workspace_id.is_empty() {
        DEFAULT_WORKSPACE_ID
    } else {
        chat.workspace_id.as_str()
    };
    let generation = match &chat.generation {
        Some(value @ Value::Object(_)) => Some(serde_json::to_string(value)?),
        None | Some(Value::Null) => None,
        Some(_) => {
            tracing::warn!(target: "storage.chats", chat = ?chat.id, "model choice is not an object, so it is not stored");
            None
        }
    };
    let view = chat.view.as_ref().and_then(Value::as_str);

    conn.prepare_cached(UPSERT_CHAT)?.execute(params![
        chat.id,
        chat.title,
        stamp(chat.updated_at),
        chat.is_out_of_context,
        compaction_text(chat.compaction.as_ref())?,
        workspace_id,
        plan_text(chat.plan.as_ref())?,
        chat.pinned,
        generation,
        view
    ])?;
    Ok(())
}

/// The time a save is stamped with: the one sent, or now when none was.
pub(crate) fn stamp(updated_at: f64) -> f64 {
    if updated_at.is_nan() || updated_at == 0.0 {
        now_millis() as f64
    } else {
        updated_at
    }
}

/// A summary is stored only when it is truthy.
pub(crate) fn compaction_text(compaction: Option<&Value>) -> Result<Option<String>, StorageError> {
    Ok(compaction
        .filter(|value| is_truthy(*value))
        .map(serde_json::to_string)
        .transpose()?)
}

/// A plan is stored only when it is a list with items; anything else clears it.
pub(crate) fn plan_text(plan: Option<&Value>) -> Result<Option<String>, StorageError> {
    Ok(plan
        .filter(|value| value.as_array().is_some_and(|items| !items.is_empty()))
        .map(serde_json::to_string)
        .transpose()?)
}

/// A message row as stored, read to tell which messages a save changes.
struct StoredRow {
    row_id: i64,
    position: i64,
    payload: String,
}

/// Makes a chat's stored messages match the list. Only the rows that differ are written.
pub(crate) fn replace_messages(
    conn: &Connection,
    blob_dir: &Path,
    chat_id: Option<&str>,
    messages: &[Message],
) -> Result<(), StorageError> {
    let mut stored = stored_rows(conn, chat_id)?;
    let mut seen = HashSet::new();
    let mut outdated = Vec::new();
    let mut changed = Vec::new();
    for (index, message) in messages.iter().enumerate() {
        let id = unique_message_id(&message.id, index, &mut seen);
        let position = i64::try_from(index).unwrap_or(i64::MAX);
        let Some(row) = stored.remove(&id) else {
            changed.push((position, id, message, None));
            continue;
        };
        if row.payload == payload_json(message, &id)?
            && has_attachments(conn, blob_dir, row.row_id, &message.attachments)?
        {
            if row.position != position {
                conn.prepare_cached("UPDATE messages SET position = ?1 WHERE row_id = ?2")?
                    .execute([position, row.row_id])?;
            }
            continue;
        }
        outdated.push(id.clone());
        changed.push((position, id, message, Some(row.row_id)));
    }
    for (id, row) in stored {
        conn.prepare_cached("DELETE FROM messages WHERE row_id = ?1")?
            .execute([row.row_id])?;
        outdated.push(id);
    }
    search_index::drop_rows(conn, chat_id, &outdated)?;
    for (position, id, message, row_id) in changed {
        write_message(conn, blob_dir, chat_id, position, &id, message, row_id)?;
        search_index::add_row(conn, chat_id, &id, message)?;
    }
    chat_id.map_or(Ok(()), |chat_id| search_index::finish(conn, chat_id))
}

fn stored_rows(
    conn: &Connection,
    chat_id: Option<&str>,
) -> Result<HashMap<String, StoredRow>, StorageError> {
    let mut statement = conn
        .prepare_cached("SELECT id, row_id, position, payload FROM messages WHERE chat_id = ?1")?;
    let rows = statement
        .query_map([chat_id], |row| {
            Ok((
                text_in(row, 0)?.unwrap_or_default(),
                StoredRow {
                    row_id: row.get(1)?,
                    // A damaged position matches none, so the message is put back in its place.
                    position: row.get_ref(2)?.as_i64().unwrap_or(-1),
                    payload: text_in(row, 3)?.unwrap_or_default(),
                },
            ))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(rows)
}

/// Whether a stored message has exactly these attachments, compared by content hash.
fn has_attachments(
    conn: &Connection,
    blob_dir: &Path,
    row_id: i64,
    attachments: &[Attachment],
) -> Result<bool, StorageError> {
    let stored = attachment_rows(conn, row_id)?;
    if stored.len() != attachments.len() {
        return Ok(false);
    }
    for (file, attachment) in stored.iter().zip(attachments) {
        if file.name != attachment.name
            || file.kind != attachment.kind
            || file.hash != write_blob(conn, blob_dir, &attachment.content)?
        {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Writes one message row with its attachments and its search row.
pub(crate) fn insert_message(
    conn: &Connection,
    blob_dir: &Path,
    chat_id: Option<&str>,
    position: i64,
    id: &str,
    message: &Message,
) -> Result<(), StorageError> {
    write_message(conn, blob_dir, chat_id, position, id, message, None)?;
    search_index::add_row(conn, chat_id, id, message)
}

/// Writes a message and its attachments over the row it is stored in, or as a new row. The index is the caller's.
pub(crate) fn write_message(
    conn: &Connection,
    blob_dir: &Path,
    chat_id: Option<&str>,
    position: i64,
    id: &str,
    message: &Message,
    row_id: Option<i64>,
) -> Result<(), StorageError> {
    let role = role_value(&message.role)?;
    let payload = payload_json(message, id)?;
    let row_id = if let Some(row_id) = row_id {
        conn.prepare_cached(
            "UPDATE messages SET position = ?1, role = ?2, payload = ?3 WHERE row_id = ?4",
        )?
        .execute(params![position, role, payload, row_id])?;
        conn.prepare_cached("DELETE FROM attachments WHERE message_row_id = ?1")?
            .execute([row_id])?;
        row_id
    } else {
        conn.prepare_cached(INSERT_MESSAGE)?
            .execute(params![id, chat_id, position, role, payload])?;
        conn.last_insert_rowid()
    };

    for (slot, attachment) in message.attachments.iter().enumerate() {
        let hash = write_blob(conn, blob_dir, &attachment.content)?;
        let slot = i64::try_from(slot).unwrap_or(i64::MAX);
        conn.prepare_cached(INSERT_ATTACHMENT)?.execute(params![
            row_id,
            slot,
            attachment.name,
            attachment.kind,
            hash
        ])?;
    }
    Ok(())
}

/// Fills the search index from the stored messages as their saves wrote it, for a rebuilt file that has none.
/// Reads one message at a time, since a file can hold more text than fits in memory.
pub(crate) fn reindex(conn: &Connection) -> Result<(), StorageError> {
    let tx = conn.unchecked_transaction()?;
    {
        let mut stored = tx.prepare("SELECT row_id, chat_id, id, payload FROM messages")?;
        let mut names = tx.prepare(
            "SELECT name FROM attachments WHERE message_row_id = ?1 ORDER BY position ASC",
        )?;
        let mut rows = stored.query([])?;
        while let Some(row) = rows.next()? {
            // A message that cannot be read stays out of the index, and the rest still go in.
            let (Ok(id), Ok(payload)) = (row.get::<_, String>(2), row.get::<_, String>(3)) else {
                continue;
            };
            let Ok(mut message) = parse_any::<Message>(&payload) else {
                continue;
            };
            message.attachments = names
                .query_map([row.get::<_, i64>(0)?], |row| {
                    Ok(Attachment {
                        name: row.get(0).unwrap_or_default(),
                        ..Attachment::default()
                    })
                })?
                .collect::<rusqlite::Result<_>>()?;
            let chat_id = row.get::<_, Option<String>>(1)?;
            search_index::add_row(&tx, chat_id.as_deref(), &id, &message)?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// The id a message is stored under. A repeat within one chat gets `-<position>` appended until it is unique.
/// Ids only need to be unique within a chat.
pub(crate) fn unique_message_id(id: &str, index: usize, seen: &mut HashSet<String>) -> String {
    let mut candidate = id.to_string();
    while seen.contains(&candidate) {
        candidate = format!("{candidate}-{index}");
    }
    seen.insert(candidate.clone());
    candidate
}

/// The role as the reference binds it: text as it is, a number as a REAL (which a text column reads as `5.0`).
/// Null, and anything that is not text or a number, cannot be bound.
fn role_value(role: &Value) -> Result<SqlValue, StorageError> {
    match role {
        Value::String(text) => Ok(SqlValue::Text(text.clone())),
        Value::Number(number) => Ok(number.as_f64().map_or(SqlValue::Null, SqlValue::Real)),
        Value::Null => Err(StorageError::MessageRoleMissing),
        _ => Err(StorageError::MessageRoleInvalid),
    }
}

/// The message as its payload: every key as it was sent, with the stored id written in where it sat.
fn payload_json(message: &Message, id: &str) -> Result<String, StorageError> {
    let mut payload = message.fields.clone();
    payload.insert("id".to_string(), Value::String(id.to_string()));
    payload.insert("role".to_string(), message.role.clone());
    Ok(serde_json::to_string(&payload)?)
}

/// The indexed text: content, text content, then attachment names, joined by newlines and cut at the cap.
pub(crate) fn search_body(message: &Message) -> String {
    let mut parts = vec![
        indexed_text(message.fields.get("content")),
        indexed_text(message.fields.get("textContent")),
    ];
    parts.extend(
        message
            .attachments
            .iter()
            .map(|attachment| attachment.search_name().to_string()),
    );
    utf16_prefix(&parts.join("\n"), SEARCH_BODY_UNITS)
}

/// JavaScript's `value || ""` for indexed text, then `String` of it: objects read as `[object Object]`,
/// arrays as their items joined by commas, and numbers without a trailing `.0`.
fn indexed_text(value: Option<&Value>) -> String {
    match value {
        Some(value) if is_truthy(value) => js_text(value),
        _ => String::new(),
    }
}

/// A stored message, with what is left of one that was damaged on disk. A save writes back what is shown here, so the
/// stored text itself is shown when nothing better can be made of it.
pub(crate) fn read_message(row: &Row<'_>) -> rusqlite::Result<(i64, Message)> {
    let row_id = row.get(0)?;
    let payload = text_in(row, 3)?.unwrap_or_default();
    let message = match parse_damaged(row_id, &payload) {
        Some(message) => message,
        None => Message {
            id: text_in(row, 1)?.unwrap_or_default(),
            role: Value::String(text_in(row, 2)?.unwrap_or_default()),
            fields: Map::from_iter([("content".to_owned(), Value::String(payload))]),
            attachments: Vec::new(),
        },
    };
    Ok((row_id, message))
}

/// A message's stored text as an object, the same way `read_message` reads it.
pub(crate) fn read_payload(row: &Row<'_>) -> rusqlite::Result<(i64, Map<String, Value>)> {
    let row_id = row.get(0)?;
    let payload = text_in(row, 3)?.unwrap_or_default();
    let message = match parse_damaged(row_id, &payload) {
        Some(message) => message,
        None => Map::from_iter([
            ("id".to_owned(), text_in(row, 1)?.into()),
            ("role".to_owned(), text_in(row, 2)?.into()),
            ("content".to_owned(), payload.into()),
        ]),
    };
    Ok((row_id, message))
}

/// Reads stored JSON, once more without its control characters when that fails.
fn parse_damaged<T: serde::de::DeserializeOwned>(row_id: i64, payload: &str) -> Option<T> {
    let error = match parse_any(payload) {
        Ok(message) => return Some(message),
        Err(error) => error,
    };
    tracing::warn!(target: "storage.chats", row_id, error = %error, "a stored message is damaged");
    parse_any(&payload.replace(|c: char| c.is_ascii_control(), "\u{FFFD}")).ok()
}

/// The messages of a chat in order. When the file is damaged they are read one by one, and one that cannot be is left
/// out.
pub(crate) fn chat_messages<T>(
    conn: &Connection,
    chat_id: Option<&str>,
    read: fn(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>, StorageError> {
    let mut statement = conn.prepare_cached(
        "SELECT row_id, id, role, payload FROM messages WHERE chat_id = ?1 ORDER BY position ASC",
    )?;
    let all = statement
        .query_map([chat_id], read)?
        .collect::<rusqlite::Result<Vec<_>>>()
        .map_err(StorageError::from);
    match all {
        Err(error) if error.is_damage() => {
            tracing::error!(target: "storage.chats", chat = ?chat_id, error = %error, "reading a damaged chat message by message");
        }
        all => return all,
    }
    let mut ids = conn
        .prepare_cached("SELECT row_id FROM messages WHERE chat_id = ?1 ORDER BY position ASC")?;
    let mut one =
        conn.prepare_cached("SELECT row_id, id, role, payload FROM messages WHERE row_id = ?1")?;
    let ids: Vec<i64> = ids
        .query_map([chat_id], |row| row.get(0))?
        .map_while(Result::ok)
        .collect();
    Ok(ids
        .into_iter()
        .filter_map(|id| one.query_row([id], read).ok())
        .collect())
}

/// Every chat row, or only the one with `id`.
fn chat_rows(conn: &Connection, id: Option<&str>) -> rusqlite::Result<Vec<ChatRow>> {
    let mut statement = conn.prepare_cached(
        "SELECT id, title, updated_at, is_out_of_context, compaction, workspace_id, plan, pinned, generation, view
         FROM chats WHERE ?1 IS NULL OR id = ?1 ORDER BY updated_at DESC",
    )?;
    statement
        .query_map([id], |row: &Row<'_>| {
            Ok(ChatRow {
                id: text_in(row, 0)?,
                title: text_in(row, 1)?.unwrap_or_default(),
                updated_at: number_in(row, 2)?,
                is_out_of_context: number_in(row, 3)? != 0.0,
                compaction: text_in(row, 4)?,
                workspace_id: text_in(row, 5)?,
                plan: text_in(row, 6)?,
                pinned: number_in(row, 7)? != 0.0,
                generation: text_in(row, 8)?,
                view: text_in(row, 9)?,
            })
        })?
        .collect()
}

/// The chat of a row with its messages. `content` reads what an attachment holds.
fn hydrate(
    conn: &Connection,
    row: ChatRow,
    mut content: impl FnMut(&StoredAttachment) -> String,
) -> Result<Chat, StorageError> {
    let stored = chat_messages(conn, row.id.as_deref(), read_message)?;
    let mut messages = Vec::with_capacity(stored.len());
    for (row_id, mut message) in stored {
        message.attachments = attachment_rows(conn, row_id)?
            .into_iter()
            .map(|file| Attachment {
                content: content(&file),
                name: file.name,
                kind: file.kind,
                ..Attachment::default()
            })
            .collect();
        messages.push(message);
    }

    Ok(chat_of(row, Some(messages)))
}

fn chat_of(row: ChatRow, messages: Option<Vec<Message>>) -> Chat {
    Chat {
        id: row.id,
        title: row.title,
        updated_at: row.updated_at,
        workspace_id: or_default_workspace(row.workspace_id),
        plan: parse_json(row.plan.as_deref()),
        is_out_of_context: row.is_out_of_context,
        is_generating: false,
        compaction: parse_compaction(row.compaction.as_deref()),
        pinned: row.pinned,
        generation: parse_json(row.generation.as_deref()).filter(Value::is_object),
        view: row.view.map(Value::String),
        messages,
    }
}

/// An attachment as stored: its content is in the blob with this hash.
struct StoredAttachment {
    name: String,
    kind: String,
    hash: String,
    bytes: f64,
}

fn attachment_rows(conn: &Connection, row_id: i64) -> rusqlite::Result<Vec<StoredAttachment>> {
    let mut statement = conn.prepare_cached(
        "SELECT a.name, a.type, a.blob_hash, b.bytes
         FROM attachments a LEFT JOIN blobs b ON b.hash = a.blob_hash
         WHERE a.message_row_id = ?1 ORDER BY a.position ASC",
    )?;
    statement
        .query_map([row_id], |attachment| {
            let text = |at| Ok::<_, rusqlite::Error>(text_in(attachment, at)?.unwrap_or_default());
            Ok(StoredAttachment {
                name: text(0)?,
                kind: text(1)?,
                hash: text(2)?,
                bytes: number_in(attachment, 3)?,
            })
        })?
        .collect()
}

/// A message's attachments without their content, which is all the search index reads.
pub(crate) fn attachment_names(
    conn: &Connection,
    row_id: i64,
) -> Result<Vec<Attachment>, StorageError> {
    Ok(attachment_rows(conn, row_id)?
        .into_iter()
        .map(|file| Attachment {
            name: file.name,
            kind: file.kind,
            ..Attachment::default()
        })
        .collect())
}

/// A stored summary is kept only with an index to anchor it and some text. Anything else reads as none:
/// losing a summary costs one idle generation, while failing the conversation over it costs the lot.
fn parse_compaction(text: Option<&str>) -> Option<Value> {
    let text = text.filter(|text| !text.is_empty())?;
    let value: Value = parse_any(text).ok()?;
    let anchored = value.get("throughIndex").is_some_and(Value::is_number);
    let has_text = value
        .get("summary")
        .and_then(Value::as_str)
        .is_some_and(|summary| !summary.is_empty());
    (anchored && has_text).then_some(value)
}

fn is_false(flag: &bool) -> bool {
    !flag
}

fn or_default_workspace(value: Option<String>) -> String {
    value
        .filter(|id| !id.is_empty())
        .unwrap_or_else(|| DEFAULT_WORKSPACE_ID.to_string())
}

/// A chat id as the reference binds it: text as it is, a number as a REAL, and null as no id at all.
/// Booleans, objects and lists cannot be bound, so they fail the save.
// TS quirk: a numeric chat id is stored as its REAL text, so 7 becomes "7.0", while a message id 7 becomes "7".
fn de_chat_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    match Value::deserialize(deserializer)? {
        Value::Null => Ok(None),
        Value::String(text) => Ok(Some(text)),
        Value::Number(number) => Ok(number.as_f64().map(sqlite_real_text)),
        _ => Err(D::Error::custom("a chat id must be text, a number or null")),
    }
}

/// The messages of a session. A list is read message by message; anything else is no list at all.
fn de_messages<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<Message>>, D::Error> {
    let Value::Array(items) = Value::deserialize(deserializer)? else {
        return Ok(None);
    };
    items
        .into_iter()
        .enumerate()
        .map(|(index, item)| {
            // A falsy id is replaced by its position, as the reference's `id || message-<position>` does.
            let falsy_id = !is_truthy(item.get("id").unwrap_or(&Value::Null));
            let mut message: Message = serde_json::from_value(item).map_err(D::Error::custom)?;
            if falsy_id {
                message.id = format!("message-{index}");
            }
            Ok(message)
        })
        .collect::<Result<Vec<_>, _>>()
        .map(Some)
}

/// One session as the reference's import saves it, with each field defaulted the way its `||` default reads.
/// Unlike the reference, the plan, summary, pin, model choice and view are kept: build 18 left them in localStorage.
pub(crate) fn import_chat(session: &Value) -> Result<Chat, serde_json::Error> {
    let or = |key: &str, fallback: Value| {
        session
            .get(key)
            .filter(|value| is_truthy(*value))
            .cloned()
            .unwrap_or(fallback)
    };
    let messages = session
        .get("messages")
        .filter(|messages| messages.is_array())
        .cloned()
        .unwrap_or_else(|| json!([]));
    serde_json::from_value(json!({
        "id": session.get("id").cloned().unwrap_or(Value::Null),
        "title": or("title", json!("")),
        "updatedAt": or("updatedAt", json!(now_millis())),
        "workspaceId": or("workspaceId", json!(DEFAULT_WORKSPACE_ID)),
        "isOutOfContext": session.get("isOutOfContext").is_some_and(is_truthy),
        "plan": session.get("plan"),
        "compaction": session.get("compaction"),
        "pinned": session.get("pinned").is_some_and(is_truthy),
        "generation": session.get("generation"),
        "view": session.get("view"),
        "messages": messages,
    }))
}

impl Message {
    /// The message as the reference's `JSON.stringify` writes it: its keys, with the stored id and role in place.
    fn to_map(&self) -> Map<String, Value> {
        let mut map = self.fields.clone();
        map.insert("id".to_string(), Value::String(self.id.clone()));
        map.insert("role".to_string(), self.role.clone());
        map
    }
}

impl Serialize for Message {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut map = self.to_map();
        if !self.attachments.is_empty() {
            let attachments =
                serde_json::to_value(&self.attachments).map_err(serde::ser::Error::custom)?;
            map.insert("attachments".to_string(), attachments);
        }
        map.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Message {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let Value::Object(map) = Value::deserialize(deserializer)? else {
            return Err(D::Error::custom("a message must be an object"));
        };
        let attachments = match map.get("attachments") {
            Some(value) if is_truthy(value) => match value {
                Value::Array(items) => items
                    .iter()
                    .map(|item| {
                        attachment_from_value(item)
                            .ok_or_else(|| D::Error::custom("an attachment must be an object"))
                    })
                    .collect::<Result<Vec<_>, _>>()?,
                _ => return Err(D::Error::custom("attachments must be a list")),
            },
            _ => Vec::new(),
        };
        let fields: Map<String, Value> = map
            .iter()
            .filter(|(key, _)| key.as_str() != "attachments")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        Ok(Message {
            id: text_or_empty(fields.get("id")),
            role: fields.get("role").cloned().unwrap_or(Value::Null),
            fields,
            attachments,
        })
    }
}

impl<'de> Deserialize<'de> for Attachment {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = Value::deserialize(deserializer)?;
        attachment_from_value(&value)
            .ok_or_else(|| D::Error::custom("an attachment must be an object"))
    }
}

/// An attachment the way the reference reads it. Null has no fields to read, so it is refused; other
/// values that have no name, type or content read as empty text.
fn attachment_from_value(value: &Value) -> Option<Attachment> {
    match value {
        Value::Null => None,
        Value::Object(map) => Some(Attachment {
            name: text_or_empty(map.get("name")),
            kind: text_or_empty(map.get("type")),
            content: text_or_empty(map.get("content")),
            // The reference joins the raw name into the index, so 0 reads as "0" there, and null as nothing.
            index_name: Some(map.get("name").map(js_text).unwrap_or_default()),
        }),
        _ => Some(Attachment {
            index_name: Some(String::new()),
            ..Attachment::default()
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_message_without_an_id_takes_its_position_only_inside_a_list() {
        let chat: Chat = serde_json::from_value(json!({
            "id": "c",
            "messages": [{"role": "user", "id": 0}, {"role": "user", "id": "kept"}],
        }))
        .unwrap();
        let ids: Vec<String> = chat
            .messages
            .unwrap_or_default()
            .into_iter()
            .map(|message| message.id)
            .collect();
        assert_eq!(ids, ["message-0", "kept"]);
    }

    #[test]
    fn keeps_a_message_key_order_as_sent() {
        let message: Message =
            serde_json::from_value(json!({"role": "user", "content": "hi", "id": "m"})).unwrap();
        let map = message.to_map();
        let keys: Vec<&str> = map.keys().map(String::as_str).collect();
        assert_eq!(keys, ["role", "content", "id"]);
    }

    #[test]
    fn a_preview_leaves_out_only_the_content_of_large_attachments() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let large = "x".repeat(300 * 1024);
        let chat = |id: &str, files: Value| -> Chat {
            serde_json::from_value(json!({
                "id": id,
                "messages": [{"role": "user", "id": "m1", "content": "look", "attachments": files}],
            }))
            .unwrap()
        };
        let small = json!({"name": "n.txt", "type": "text/plain", "content": "body"});
        let picture = json!({"name": "p.png", "type": "image/png", "content": large});
        storage
            .save_chat(&chat("mixed", json!([picture, small])))
            .unwrap();
        storage.save_chat(&chat("small", json!([small]))).unwrap();
        let files = |chat: Chat| -> Vec<(String, String)> {
            let message = chat.messages.unwrap().remove(0);
            assert_eq!(message.fields["content"], "look");
            message
                .attachments
                .into_iter()
                .map(|file| (file.name, file.content))
                .collect()
        };
        let named = |name: &str, content: &str| (name.to_string(), content.to_string());

        let (preview, left_out) = storage.load_chat_preview("mixed").unwrap().unwrap();
        assert!(left_out);
        assert_eq!(files(preview), [named("p.png", ""), named("n.txt", "body")]);
        let whole = storage.load_chat("mixed").unwrap().unwrap();
        assert_eq!(
            files(whole),
            [named("p.png", &large), named("n.txt", "body")]
        );

        let (preview, left_out) = storage.load_chat_preview("small").unwrap().unwrap();
        assert!(!left_out);
        assert_eq!(files(preview), [named("n.txt", "body")]);
        assert!(storage.load_chat_preview("gone").unwrap().is_none());
    }

    #[test]
    fn a_saved_chat_is_found_by_search_and_gone_after_delete() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let chat: Chat = serde_json::from_value(json!({
            "id": "chat-1",
            "title": "Kubernetes notes",
            "messages": [{"role": "user", "id": "m1", "content": "how do I tune the ingress controller"}],
        }))
        .unwrap();
        storage.save_chat(&chat).unwrap();
        let hits = storage.search_chats("ingress");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].chat_id, "chat-1");
        assert!(hits[0].excerpt.contains("[ingress]"));
        assert!(storage.search_chats("unrelated").is_empty());
        storage.delete_chat("chat-1").unwrap();
        assert!(storage.search_chats("ingress").is_empty());
    }

    #[test]
    fn one_chat_loads_by_its_id_alone() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        for id in ["a", "b"] {
            let chat: Chat = serde_json::from_value(json!({
                "id": id,
                "generation": {"model": format!("model-{id}")},
                "messages": [{"role": "user", "id": "m1", "content": id}],
            }))
            .unwrap();
            storage.save_chat(&chat).unwrap();
        }
        let found = storage.load_chat("b").unwrap().expect("chat b");
        assert_eq!(found.id.as_deref(), Some("b"));
        assert_eq!(found.generation, Some(json!({"model": "model-b"})));
        assert_eq!(found.messages.map(|messages| messages.len()), Some(1));
        assert_eq!(storage.load_chat("missing").unwrap(), None);
    }

    #[test]
    fn listed_chats_are_the_loaded_ones_without_their_messages() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        for (id, count) in [("a", 0), ("b", 3)] {
            let messages: Vec<Value> = (0..count)
                .map(|index| json!({"role": "user", "id": format!("{id}{index}"), "content": id}))
                .collect();
            let chat: Chat = serde_json::from_value(json!({
                "id": id,
                "title": format!("Chat {id}"),
                "updatedAt": count,
                "pinned": true,
                "generation": {"model": id},
                "compaction": {"summary": "Notes", "upToMessageId": "b0"},
                "messages": messages,
            }))
            .unwrap();
            storage.save_chat(&chat).unwrap();
        }
        let expected: Vec<ListedChat> = storage
            .load_chats()
            .unwrap()
            .into_iter()
            .map(|chat| ListedChat {
                message_count: chat.messages.as_ref().unwrap().len() as i64,
                chat: Chat {
                    messages: None,
                    ..chat
                },
            })
            .collect();
        let listed = storage.list_chats().unwrap();
        assert_eq!(listed, expected);
        let longest = listed
            .iter()
            .find(|one| one.chat.id.as_deref() == Some("b"));
        let shown = serde_json::to_value(longest.unwrap()).unwrap();
        assert_eq!(shown["messageCount"], json!(3));
        assert_eq!(shown["messages"], Value::Null);
    }
}
