//! The full-text rows behind chat search. Finding one by its message reads the whole index, since those columns
//! are not indexed, so removals are batched and a message still being written waits until it is finished.

use rusqlite::{Connection, OptionalExtension, params};

use crate::StorageError;
use crate::chats::{Message, read_message, search_body};

/// Before the id of a chat: names the kv row holding the one message of that chat still to be indexed.
const WAITING_PREFIX: &str = "unindexed:";

pub(crate) fn add_row(
    conn: &Connection,
    chat_id: Option<&str>,
    message_id: &str,
    message: &Message,
) -> Result<(), StorageError> {
    conn.prepare_cached(
        "INSERT INTO message_search (chat_id, message_id, body) VALUES (?1, ?2, ?3)",
    )?
    .execute(params![chat_id, message_id, search_body(message)])?;
    Ok(())
}

/// Removes the rows of these messages in one pass over the index, and does nothing when there are none.
pub(crate) fn drop_rows(
    conn: &Connection,
    chat_id: Option<&str>,
    message_ids: &[String],
) -> Result<(), StorageError> {
    if message_ids.is_empty() {
        return Ok(());
    }
    conn.prepare_cached(
        "DELETE FROM message_search
         WHERE chat_id = ?1 AND message_id IN (SELECT value FROM json_each(?2))",
    )?
    .execute(params![chat_id, serde_json::to_string(message_ids)?])?;
    Ok(())
}

/// Leaves one message of a chat out of the index until a save where it is finished, or the next start.
pub(crate) fn wait_for(
    conn: &Connection,
    chat_id: &str,
    message_id: &str,
) -> Result<(), StorageError> {
    conn.prepare_cached(
        "INSERT INTO kv (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
    )?
    .execute(params![format!("{WAITING_PREFIX}{chat_id}"), message_id])?;
    Ok(())
}

/// The message of a chat left out of the index so far.
pub(crate) fn waiting(conn: &Connection, chat_id: &str) -> Result<Option<String>, StorageError> {
    Ok(conn
        .prepare_cached("SELECT value FROM kv WHERE key = ?1")?
        .query_row([format!("{WAITING_PREFIX}{chat_id}")], |row| row.get(0))
        .optional()?)
}

/// Indexes the message a chat was waiting for from its stored payload.
pub(crate) fn finish(conn: &Connection, chat_id: &str) -> Result<(), StorageError> {
    let Some(message_id) = waiting(conn, chat_id)? else {
        return Ok(());
    };
    let stored: Option<(i64, Message)> = conn
        .prepare_cached(
            "SELECT row_id, id, role, payload FROM messages WHERE chat_id = ?1 AND id = ?2",
        )?
        .query_row([chat_id, &message_id], read_message)
        .optional()?;
    drop_rows(conn, Some(chat_id), std::slice::from_ref(&message_id))?;
    if let Some((row_id, mut message)) = stored {
        message.attachments = crate::chats::attachment_names(conn, row_id)?;
        add_row(conn, Some(chat_id), &message_id, &message)?;
    }
    conn.prepare_cached("DELETE FROM kv WHERE key = ?1")?
        .execute([format!("{WAITING_PREFIX}{chat_id}")])?;
    Ok(())
}

/// Indexes what a crash left waiting.
pub(crate) fn finish_all(conn: &mut Connection) -> Result<(), StorageError> {
    let chats: Vec<String> = conn
        .prepare(
            "SELECT substr(key, length(?1) + 1) FROM kv WHERE substr(key, 1, length(?1)) = ?1",
        )?
        .query_map([WAITING_PREFIX], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    for chat_id in chats {
        let tx = conn.transaction()?;
        finish(&tx, &chat_id)?;
        tx.commit()?;
    }
    Ok(())
}
