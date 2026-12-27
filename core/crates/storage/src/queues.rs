//! Messages the user queued behind a running turn, kept per chat so a restart does not lose them.

use std::collections::BTreeMap;

use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::chat_writes::chat_exists;
use crate::research::table_exists;
use crate::{Storage, StorageError};

/// Created on first save, not at open, so a database that never queued keeps the schema 1.2.7 knows.
pub(crate) const QUEUE_SCHEMA: &str = r#"
  CREATE TABLE IF NOT EXISTS chat_queues (
    chat_id   TEXT NOT NULL,
    position  INTEGER NOT NULL,
    id        TEXT NOT NULL,
    payload   TEXT NOT NULL,
    PRIMARY KEY (chat_id, position)
  );
"#;

/// One queued message as stored, with its files as the window sent them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredQueueItem {
    pub id: String,
    pub content: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<Vec<Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub typed_text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<Value>,
}

impl Storage {
    /// Every stored queue of a chat that still exists, in queue order. Reading never creates the table.
    /// A chat deleted by a build that predates queues leaves its rows behind; the join hides them.
    pub fn load_queues(&self) -> Result<BTreeMap<String, Vec<StoredQueueItem>>, StorageError> {
        let conn = self.lock()?;
        let mut queues: BTreeMap<String, Vec<StoredQueueItem>> = BTreeMap::new();
        if !table_exists(&conn, "chat_queues")? {
            return Ok(queues);
        }
        let mut statement = conn.prepare_cached(
            "SELECT q.chat_id, q.payload FROM chat_queues q JOIN chats c ON c.id = q.chat_id
             ORDER BY q.chat_id, q.position",
        )?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (chat_id, payload) in rows {
            // One unreadable entry costs that message, not the rest of the queue.
            match serde_json::from_str(&payload) {
                Ok(item) => queues.entry(chat_id).or_default().push(item),
                Err(error) => {
                    tracing::warn!(target: "storage.queues", chat = %chat_id, error = %error, "a queued message could not be read");
                }
            }
        }
        Ok(queues)
    }

    /// Replaces a chat's queue. An empty queue removes it.
    pub fn save_queue(&self, chat_id: &str, items: &[StoredQueueItem]) -> Result<(), StorageError> {
        self.write("saveQueue", |conn| {
            let tx = conn.transaction()?;
            write_rows(&tx, chat_id, items)?;
            tx.commit()?;
            Ok(())
        })
    }

    /// Takes in queues kept elsewhere, such as the window's storage. A chat that is gone or already has a
    /// stored queue is skipped; the caller removes the old copy after a confirmed import so a queue that
    /// later drains is not imported again. Returns how many queues were taken.
    pub fn import_queues(
        &self,
        queues: &BTreeMap<String, Vec<StoredQueueItem>>,
    ) -> Result<usize, StorageError> {
        self.write("importQueues", |conn| {
            let tx = conn.transaction()?;
            let mut imported = 0;
            for (chat_id, items) in queues {
                if items.is_empty() || !chat_exists(&tx, chat_id)? || has_queue(&tx, chat_id)? {
                    continue;
                }
                replace_rows(&tx, chat_id, items)?;
                imported += 1;
            }
            tx.commit()?;
            Ok(imported)
        })
    }

    pub fn delete_queue(&self, chat_id: &str) -> Result<(), StorageError> {
        self.write("deleteQueue", |conn| delete_rows(conn, chat_id))
    }

    pub fn clear_queues(&self) -> Result<(), StorageError> {
        self.write("clearQueues", |conn| clear_rows(conn))
    }
}

fn replace_rows(
    conn: &Connection,
    chat_id: &str,
    items: &[StoredQueueItem],
) -> Result<(), StorageError> {
    conn.execute_batch(QUEUE_SCHEMA)?;
    conn.execute("DELETE FROM chat_queues WHERE chat_id = ?1", [chat_id])?;
    for (position, item) in items.iter().enumerate() {
        conn.prepare_cached(
            "INSERT INTO chat_queues (chat_id, position, id, payload) VALUES (?1, ?2, ?3, ?4)",
        )?
        .execute(params![
            chat_id,
            i64::try_from(position).unwrap_or(i64::MAX),
            item.id,
            serde_json::to_string(item)?
        ])?;
    }
    Ok(())
}

fn has_queue(conn: &Connection, chat_id: &str) -> Result<bool, StorageError> {
    if !table_exists(conn, "chat_queues")? {
        return Ok(false);
    }
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM chat_queues WHERE chat_id = ?1)",
        [chat_id],
        |row| row.get(0),
    )?)
}

/// Replaces a chat's queue; an empty one deletes its rows.
pub(crate) fn write_rows(
    conn: &Connection,
    chat_id: &str,
    items: &[StoredQueueItem],
) -> Result<(), StorageError> {
    if items.is_empty() {
        return delete_rows(conn, chat_id);
    }
    replace_rows(conn, chat_id, items)
}

/// Removes a chat's queue. A database that never queued is left untouched.
pub(crate) fn delete_rows(conn: &Connection, chat_id: &str) -> Result<(), StorageError> {
    if table_exists(conn, "chat_queues")? {
        conn.execute("DELETE FROM chat_queues WHERE chat_id = ?1", [chat_id])?;
    }
    Ok(())
}

pub(crate) fn clear_rows(conn: &Connection) -> Result<(), StorageError> {
    if table_exists(conn, "chat_queues")? {
        conn.execute("DELETE FROM chat_queues", [])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::Chat;

    fn item(id: &str) -> StoredQueueItem {
        StoredQueueItem {
            id: id.into(),
            content: format!("say {id}"),
            attachments: Some(vec![
                json!({"name": "a.txt", "type": "text/plain", "content": id}),
            ]),
            typed_text: None,
            agent: Some(json!({"mode": "code"})),
        }
    }

    fn has_table(storage: &Storage) -> bool {
        table_exists(&storage.lock().unwrap(), "chat_queues").unwrap()
    }

    #[test]
    fn reads_and_empty_writes_never_create_the_table() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        assert!(storage.load_queues().unwrap().is_empty());
        storage.save_queue("c", &[]).unwrap();
        storage.delete_queue("c").unwrap();
        storage.clear_queues().unwrap();
        storage.delete_chat("c").unwrap();
        assert!(!has_table(&storage));
    }

    #[test]
    fn a_queue_keeps_its_order_and_goes_with_its_chat() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let chat: Chat = serde_json::from_value(json!({"id": "c", "messages": []})).unwrap();
        storage.save_chat(&chat).unwrap();
        storage.save_queue("c", &[item("b"), item("a")]).unwrap();
        storage.save_queue("other", &[item("x")]).unwrap();
        let queues = storage.load_queues().unwrap();
        assert_eq!(queues["c"], [item("b"), item("a")]);

        storage.save_queue("c", &[item("a")]).unwrap();
        assert_eq!(storage.load_queues().unwrap()["c"], [item("a")]);

        // A chat saved again under the same id starts with no queue.
        storage.delete_chat("c").unwrap();
        storage.save_chat(&chat).unwrap();
        assert!(!storage.load_queues().unwrap().contains_key("c"));
        storage.clear_chats().unwrap();
        assert!(storage.load_queues().unwrap().is_empty());
    }

    #[test]
    fn duplicate_queue_ids_save_and_reused_chat_ids_start_clean() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let chat: Chat = serde_json::from_value(json!({"id": "c", "messages": []})).unwrap();
        storage.save_chat(&chat).unwrap();
        storage
            .save_queue("c", &[item("dup"), item("dup")])
            .unwrap();
        assert_eq!(storage.load_queues().unwrap()["c"].len(), 2);

        // Simulate a 1.2.7 delete that left queue rows behind, then recreate under the same id.
        storage
            .lock()
            .unwrap()
            .execute("DELETE FROM chats WHERE id = 'c'", [])
            .unwrap();
        assert!(storage.create_chat_if_missing(&chat).unwrap());
        assert!(!storage.load_queues().unwrap().contains_key("c"));
    }
}
