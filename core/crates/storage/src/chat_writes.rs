//! Writes that touch part of a chat: the fields the user sets, a turn's transcript and loop state, and one message.
//! Metadata patches and turn saves touch disjoint columns, so a rename or pin cannot be undone by a turn ending.
//! Because `save_turn_state` replaces the transcript, notices added while a turn runs must go through the turn.

use std::collections::HashSet;

use rusqlite::types::Value as SqlValue;
use rusqlite::{Connection, params};
use serde::{Deserialize, Deserializer};
use serde_json::Value;

use crate::chats::{
    Chat, Message, compaction_text, insert_message, plan_text, replace_messages, save_in, stamp,
    unique_message_id,
};
use crate::queues::{self, StoredQueueItem};
use crate::workspaces::DEFAULT_WORKSPACE_ID;
use crate::{Storage, StorageError};

/// Chat fields the user sets, written without touching the transcript. A missing field is left as stored;
/// for `view`, `generation` and `plan`, null clears the column.
#[derive(Debug, Clone, PartialEq, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatMetaPatch {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub pinned: Option<bool>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default, deserialize_with = "de_present")]
    pub view: Option<Option<String>>,
    #[serde(default, deserialize_with = "de_present")]
    pub generation: Option<Option<Value>>,
    #[serde(default, deserialize_with = "de_present")]
    pub plan: Option<Option<Value>>,
}

/// What a turn changes in a chat: its transcript and the state the loop keeps. The fields the user sets
/// are never part of it, so a turn ending cannot undo a rename or a pin made while it ran.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct TurnStateSave {
    pub chat_id: String,
    pub updated_at: f64,
    pub is_out_of_context: bool,
    pub compaction: Option<Value>,
    /// None leaves the stored plan as it is.
    pub plan: Option<Option<Value>>,
    pub messages: Vec<Message>,
    /// The chat's queue, written with the transcript so a message taken from it is never in both after a crash.
    /// None leaves the stored queue as it is; empty deletes it.
    pub queue: Option<Vec<StoredQueueItem>>,
}

impl Storage {
    /// Writes only the fields `patch` names. True when the chat exists.
    pub fn patch_chat_meta(&self, id: &str, patch: &ChatMetaPatch) -> Result<bool, StorageError> {
        let columns = patch.columns(id)?;
        self.write("patchChatMeta", |conn| {
            if columns.is_empty() {
                return chat_exists(conn, id);
            }
            let set: Vec<String> = columns
                .iter()
                .map(|(column, _)| format!("{column} = ?"))
                .collect();
            let mut values: Vec<SqlValue> = columns.into_iter().map(|(_, value)| value).collect();
            values.push(SqlValue::Text(id.to_string()));
            let sql = format!("UPDATE chats SET {} WHERE id = ?", set.join(", "));
            Ok(conn.execute(&sql, rusqlite::params_from_iter(values))? > 0)
        })
    }

    /// Writes a turn's transcript and loop state in one transaction. False, writing nothing, when the chat is gone.
    pub fn save_turn_state(&self, update: &TurnStateSave) -> Result<bool, StorageError> {
        let compaction = compaction_text(update.compaction.as_ref())?;
        let plan = update
            .plan
            .as_ref()
            .map(|plan| plan_text(plan.as_ref()))
            .transpose()?;
        let sets_plan = plan.is_some();
        self.write("saveTurnState", |conn| {
            let tx = conn.transaction()?;
            let changed = tx.execute(
                "UPDATE chats SET updated_at = ?1, is_out_of_context = ?2, compaction = ?3,
                   plan = CASE WHEN ?4 THEN ?5 ELSE plan END
                 WHERE id = ?6",
                params![
                    stamp(update.updated_at),
                    update.is_out_of_context,
                    compaction,
                    sets_plan,
                    plan.flatten(),
                    update.chat_id
                ],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            replace_messages(&tx, &self.blob_dir, Some(&update.chat_id), &update.messages)?;
            if let Some(queue) = &update.queue {
                queues::write_rows(&tx, &update.chat_id, queue)?;
            }
            tx.commit()?;
            Ok(true)
        })
    }

    /// Saves a chat unless one with its id is already stored, which is left as it is. True when it was created.
    pub fn create_chat_if_missing(&self, chat: &Chat) -> Result<bool, StorageError> {
        let Some(id) = chat.id.as_deref() else {
            return Ok(false);
        };
        self.write("createChat", |conn| {
            let tx = conn.transaction()?;
            if chat_exists(&tx, id)? {
                return Ok(false);
            }
            queues::delete_rows(&tx, id)?;
            save_in(&tx, &self.blob_dir, chat)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Adds one message after the last. A repeated id gets a suffix, as in a full save. False when the chat is gone.
    pub fn append_message(
        &self,
        chat_id: &str,
        message: &Message,
        updated_at: f64,
    ) -> Result<bool, StorageError> {
        self.write("appendMessage", |conn| {
            let tx = conn.transaction()?;
            let changed = tx.execute(
                "UPDATE chats SET updated_at = ?1 WHERE id = ?2",
                params![stamp(updated_at), chat_id],
            )?;
            if changed == 0 {
                return Ok(false);
            }
            let mut seen: HashSet<String> = {
                let mut statement =
                    tx.prepare_cached("SELECT id FROM messages WHERE chat_id = ?1")?;
                statement
                    .query_map([chat_id], |row| row.get(0))?
                    .collect::<rusqlite::Result<_>>()?
            };
            let position: i64 = tx.query_row(
                "SELECT COALESCE(MAX(position), -1) + 1 FROM messages WHERE chat_id = ?1",
                [chat_id],
                |row| row.get(0),
            )?;
            let index = usize::try_from(position).unwrap_or_default();
            let wanted = if message.id.is_empty() {
                format!("message-{index}")
            } else {
                message.id.clone()
            };
            let id = unique_message_id(&wanted, index, &mut seen);
            insert_message(&tx, &self.blob_dir, Some(chat_id), position, &id, message)?;
            tx.commit()?;
            Ok(true)
        })
    }

    /// Removes one message with its attachments and search row. True when it was there.
    pub fn delete_message(&self, chat_id: &str, message_id: &str) -> Result<bool, StorageError> {
        self.write("deleteMessage", |conn| {
            let tx = conn.transaction()?;
            let removed = tx.execute(
                "DELETE FROM messages WHERE chat_id = ?1 AND id = ?2",
                params![chat_id, message_id],
            )?;
            tx.execute(
                "DELETE FROM message_search WHERE chat_id = ?1 AND message_id = ?2",
                params![chat_id, message_id],
            )?;
            tx.commit()?;
            Ok(removed > 0)
        })
    }

    /// Removes one notice message only, leaving ordinary user and assistant messages untouched.
    pub fn delete_notice_message(
        &self,
        chat_id: &str,
        message_id: &str,
    ) -> Result<bool, StorageError> {
        self.write("deleteNoticeMessage", |conn| {
            let tx = conn.transaction()?;
            let removed = tx.execute(
                "DELETE FROM messages WHERE chat_id = ?1 AND id = ?2
                 AND json_extract(payload, '$.notice') IS NOT NULL",
                params![chat_id, message_id],
            )?;
            if removed > 0 {
                tx.execute(
                    "DELETE FROM message_search WHERE chat_id = ?1 AND message_id = ?2",
                    params![chat_id, message_id],
                )?;
            }
            tx.commit()?;
            Ok(removed > 0)
        })
    }
}

pub(crate) fn chat_exists(conn: &Connection, id: &str) -> Result<bool, StorageError> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM chats WHERE id = ?1)",
        [id],
        |row| row.get(0),
    )?)
}

impl ChatMetaPatch {
    /// The columns to set and their stored values, encoded the way a full save encodes them.
    fn columns(&self, id: &str) -> Result<Vec<(&'static str, SqlValue)>, StorageError> {
        let text = |value: Option<String>| value.map_or(SqlValue::Null, SqlValue::Text);
        let mut columns = Vec::new();
        if let Some(title) = &self.title {
            columns.push(("title", SqlValue::Text(title.clone())));
        }
        if let Some(pinned) = self.pinned {
            columns.push(("pinned", SqlValue::Integer(pinned.into())));
        }
        if let Some(workspace) = &self.workspace_id {
            let workspace = if workspace.is_empty() {
                DEFAULT_WORKSPACE_ID
            } else {
                workspace
            };
            columns.push(("workspace_id", SqlValue::Text(workspace.to_string())));
        }
        if let Some(view) = &self.view {
            columns.push(("view", text(view.clone())));
        }
        match &self.generation {
            Some(Some(value @ Value::Object(_))) => {
                columns.push(("generation", SqlValue::Text(serde_json::to_string(value)?)));
            }
            Some(None) => columns.push(("generation", SqlValue::Null)),
            Some(Some(_)) => {
                tracing::warn!(target: "storage.chats", chat = id, "model choice is not an object, so it is not stored");
            }
            None => {}
        }
        if let Some(plan) = &self.plan {
            columns.push(("plan", text(plan_text(plan.as_ref())?)));
        }
        Ok(columns)
    }
}

/// Tells a field sent as null, read as `Some(None)`, from one left out, which `default` reads as `None`.
fn de_present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn stored(storage: &Storage, id: &str) -> Chat {
        storage.load_chat(id).unwrap().expect("chat is stored")
    }

    fn seeded() -> (tempfile::TempDir, Storage) {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let chat: Chat = serde_json::from_value(json!({
            "id": "c",
            "title": "Notes",
            "updatedAt": 1000,
            "pinned": true,
            "view": "verbose",
            "generation": {"model": "m"},
            "plan": [{"id": "p1"}],
            "messages": [{"id": "m1", "role": "user", "content": "first"}],
        }))
        .unwrap();
        storage.save_chat(&chat).unwrap();
        (dir, storage)
    }

    #[test]
    fn a_turn_save_keeps_what_the_user_set() {
        let (_dir, storage) = seeded();
        let patch: ChatMetaPatch = serde_json::from_value(json!({"title": "Renamed"})).unwrap();
        assert!(storage.patch_chat_meta("c", &patch).unwrap());
        let messages: Vec<Message> = serde_json::from_value(json!([
            {"id": "m1", "role": "user", "content": "first"},
            {"id": "m2", "role": "assistant", "content": "reply"},
        ]))
        .unwrap();
        let update = TurnStateSave {
            chat_id: "c".into(),
            updated_at: 2000.0,
            messages,
            ..TurnStateSave::default()
        };
        assert!(storage.save_turn_state(&update).unwrap());

        let chat = stored(&storage, "c");
        assert_eq!(chat.title, "Renamed");
        assert!(chat.pinned);
        assert_eq!(chat.view, Some(json!("verbose")));
        assert_eq!(chat.generation, Some(json!({"model": "m"})));
        assert_eq!(chat.plan, Some(json!([{"id": "p1"}])));
        assert_eq!(chat.updated_at, 2000.0);
        assert_eq!(chat.messages.map(|list| list.len()), Some(2));
        assert_eq!(storage.search_chats("reply").len(), 1);
    }

    #[test]
    fn a_turn_save_writes_the_queue_with_the_transcript_or_not_at_all() {
        let (_dir, storage) = seeded();
        let item = StoredQueueItem {
            id: "q1".into(),
            content: "later".into(),
            typed_text: None,
            agent: None,
        };
        storage
            .save_queue("c", std::slice::from_ref(&item))
            .unwrap();
        let taken = TurnStateSave {
            chat_id: "c".into(),
            messages: serde_json::from_value(
                json!([{"id": "q1", "role": "user", "content": "later"}]),
            )
            .unwrap(),
            queue: Some(Vec::new()),
            ..TurnStateSave::default()
        };
        assert!(storage.save_turn_state(&taken).unwrap());
        assert!(storage.load_queues().unwrap().is_empty());

        let kept = TurnStateSave {
            queue: Some(vec![item.clone()]),
            ..taken.clone()
        };
        assert!(storage.save_turn_state(&kept).unwrap());
        assert_eq!(
            storage.load_queues().unwrap()["c"],
            std::slice::from_ref(&item)
        );
        assert!(
            storage
                .save_turn_state(&TurnStateSave {
                    queue: None,
                    ..taken.clone()
                })
                .unwrap()
        );
        assert_eq!(storage.load_queues().unwrap()["c"], [item]);

        storage.delete_chat("c").unwrap();
        assert!(!storage.save_turn_state(&kept).unwrap());
        assert!(storage.load_queues().unwrap().is_empty());
    }

    #[test]
    fn a_turn_save_for_a_deleted_chat_writes_nothing() {
        let (_dir, storage) = seeded();
        storage.delete_chat("c").unwrap();
        let update = TurnStateSave {
            chat_id: "c".into(),
            messages: serde_json::from_value(json!([{"id": "m1", "role": "user"}])).unwrap(),
            ..TurnStateSave::default()
        };
        assert!(!storage.save_turn_state(&update).unwrap());
        assert!(storage.load_chats().unwrap().is_empty());
        assert_eq!(storage.stats().unwrap().messages, 0);
    }

    #[test]
    fn a_meta_patch_leaves_the_transcript_and_time_alone() {
        let (_dir, storage) = seeded();
        let patch: ChatMetaPatch =
            serde_json::from_value(json!({"pinned": false, "view": null, "plan": []})).unwrap();
        assert!(storage.patch_chat_meta("c", &patch).unwrap());
        let chat = stored(&storage, "c");
        assert!(!chat.pinned);
        assert_eq!(chat.view, None);
        assert_eq!(chat.plan, None);
        assert_eq!(chat.title, "Notes");
        assert_eq!(chat.updated_at, 1000.0);
        assert_eq!(chat.generation, Some(json!({"model": "m"})));
        assert_eq!(chat.messages.map(|list| list.len()), Some(1));
        assert!(!storage.patch_chat_meta("missing", &patch).unwrap());
        assert!(
            storage
                .patch_chat_meta("c", &ChatMetaPatch::default())
                .unwrap()
        );
    }

    #[test]
    fn create_leaves_a_stored_chat_as_it_is() {
        let (_dir, storage) = seeded();
        let chat: Chat =
            serde_json::from_value(json!({"id": "c", "title": "Other", "messages": []})).unwrap();
        assert!(!storage.create_chat_if_missing(&chat).unwrap());
        assert_eq!(stored(&storage, "c").title, "Notes");
        let fresh: Chat =
            serde_json::from_value(json!({"id": "d", "title": "New", "messages": []})).unwrap();
        assert!(storage.create_chat_if_missing(&fresh).unwrap());
        assert_eq!(stored(&storage, "d").title, "New");
    }

    #[test]
    fn an_appended_message_goes_last_and_a_dismissed_one_is_gone() {
        let (_dir, storage) = seeded();
        let notice: Message = serde_json::from_value(json!({
            "id": "m1", "role": "assistant", "content": "a notice", "notice": true,
            "attachments": [{"name": "n.txt", "type": "text/plain", "content": "body"}],
        }))
        .unwrap();
        assert!(storage.append_message("c", &notice, 3000.0).unwrap());
        assert!(!storage.append_message("missing", &notice, 3000.0).unwrap());

        let chat = stored(&storage, "c");
        assert_eq!(chat.updated_at, 3000.0);
        let messages = chat.messages.unwrap_or_default();
        let ids: Vec<&str> = messages.iter().map(|message| message.id.as_str()).collect();
        assert_eq!(ids, ["m1", "m1-1"]);
        assert_eq!(messages[1].attachments[0].content, "body");

        assert!(storage.delete_message("c", "m1-1").unwrap());
        assert!(!storage.delete_message("c", "m1-1").unwrap());
        assert!(storage.search_chats("notice").is_empty());
        assert_eq!(
            stored(&storage, "c").messages.map(|list| list.len()),
            Some(1)
        );
    }

    #[test]
    fn delete_notice_message_only_removes_notices() {
        let (_dir, storage) = seeded();
        let notice: Message = serde_json::from_value(json!({
            "id": "n1", "role": "assistant", "content": "heads up", "notice": true,
        }))
        .unwrap();
        assert!(storage.append_message("c", &notice, 2000.0).unwrap());
        assert!(!storage.delete_notice_message("c", "m1").unwrap());
        assert!(storage.delete_notice_message("c", "n1").unwrap());
        assert!(!storage.delete_notice_message("c", "n1").unwrap());
        let messages = stored(&storage, "c").messages.unwrap_or_default();
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].id, "m1");
    }
}
