//! The full-text rows behind chat search. FTS5 cannot look a row up by its chat or message, so removals find theirs
//! through an index on its content table. A message still being written waits until it is finished.

use rusqlite::{Connection, OptionalExtension, params};

use crate::StorageError;
use crate::chats::{Message, read_message, search_body};

/// Before the id of a chat: names the kv row holding the one message of that chat still to be indexed.
const WAITING_PREFIX: &str = "unindexed:";

/// FTS5 stores its columns as c0, c1 and so on, so c0 is the chat and c1 the message.
const CONTENT_INDEX: &str =
    "CREATE INDEX IF NOT EXISTS message_search_by_message ON message_search_content(c0, c1)";

const DROP_ROWS: &str = "DELETE FROM message_search WHERE rowid IN (
   SELECT id FROM message_search_content WHERE c0 = ?1 AND c1 IN (SELECT value FROM json_each(?2)))";

const DROP_CHAT: &str = "DELETE FROM message_search WHERE rowid IN (
   SELECT id FROM message_search_content WHERE c0 = ?1)";

/// Kept out of the schema, where a full disk or a read-only file would fail the open for want of it.
/// Removals give the same result without the index, only slower.
pub(crate) fn ensure_content_index(conn: &Connection) -> Result<(), StorageError> {
    conn.execute_batch(CONTENT_INDEX)?;
    Ok(())
}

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

/// Removes the rows of these messages, and does nothing when there are none.
pub(crate) fn drop_rows(
    conn: &Connection,
    chat_id: Option<&str>,
    message_ids: &[String],
) -> Result<(), StorageError> {
    if message_ids.is_empty() {
        return Ok(());
    }
    conn.prepare_cached(DROP_ROWS)?
        .execute(params![chat_id, serde_json::to_string(message_ids)?])?;
    Ok(())
}

/// Removes every row of a chat.
pub(crate) fn drop_chat(conn: &Connection, chat_id: Option<&str>) -> Result<(), StorageError> {
    conn.prepare_cached(DROP_CHAT)?.execute([chat_id])?;
    Ok(())
}

/// Removes every row. Making the table anew does not go through all of its words, as deleting the rows does.
pub(crate) fn clear(conn: &Connection) -> Result<(), StorageError> {
    let made: String = conn.query_row(
        "SELECT sql FROM sqlite_master WHERE name = 'message_search'",
        [],
        |row| row.get(0),
    )?;
    conn.execute_batch(&format!("DROP TABLE message_search; {made}"))?;
    ensure_content_index(conn)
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::chat_writes::{MessagesSave, TurnStateSave};
    use crate::chats::Chat;
    use crate::{Storage, StorageError};

    fn chat(id: &str, texts: &[&str]) -> Chat {
        let messages: Vec<_> = texts
            .iter()
            .enumerate()
            .map(|(at, text)| json!({"id": format!("m{at}"), "role": "user", "content": text}))
            .collect();
        serde_json::from_value(
            json!({"id": id, "title": "T", "updatedAt": 1, "messages": messages}),
        )
        .expect("a chat")
    }

    /// Two chats with the same message ids, so a removal that ignores the chat shows.
    fn seeded(folder: &std::path::Path) -> Storage {
        let storage = Storage::open(folder).expect("opens");
        for id in ["one", "two"] {
            let saved = chat(id, &["alpha", "beta", "gamma"]);
            storage.save_chat(&saved).expect("saves");
        }
        storage
    }

    fn save(changed: serde_json::Value, count: i64, live: Option<&str>) -> MessagesSave {
        serde_json::from_value(json!({
            "chat": {"id": "one", "title": "T", "updatedAt": 2},
            "changed": changed, "count": count, "live": live,
        }))
        .expect("a save")
    }

    /// Every row of the search index as `chat/message=body`, after checking it against its own text.
    fn rows(storage: &Storage) -> Vec<String> {
        let conn = storage.lock().expect("open");
        conn.execute_batch(
            "INSERT INTO message_search (message_search) VALUES ('integrity-check')",
        )
        .expect("the search index agrees with its rows");
        let verdict: String = conn
            .query_row("PRAGMA integrity_check", [], |row| row.get(0))
            .expect("checks");
        assert_eq!(verdict, "ok");
        conn.prepare(
            "SELECT chat_id || '/' || message_id || '=' || trim(body, char(10)) FROM message_search ORDER BY 1",
        )
        .expect("prepares")
        .query_map([], |row| row.get(0))
        .expect("reads")
        .collect::<rusqlite::Result<_>>()
        .expect("rows")
    }

    const OTHER: [&str; 3] = ["two/m0=alpha", "two/m1=beta", "two/m2=gamma"];

    fn with_other<'a>(own: &[&'a str]) -> Vec<&'a str> {
        [own, &OTHER].concat()
    }

    fn has_content_index(storage: &Storage) -> bool {
        let conn = storage.lock().expect("open");
        conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'index' AND name = 'message_search_by_message')",
            [],
            |row| row.get(0),
        )
        .expect("reads")
    }

    #[test]
    fn removals_look_their_rows_up_instead_of_reading_the_whole_index() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = seeded(dir.path());
        let conn = storage.lock().expect("open");
        for (removal, lookup) in [(DROP_ROWS, "(c0=? AND c1=?)"), (DROP_CHAT, "(c0=?)")] {
            let mut statement = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {removal}"))
                .expect("prepares");
            let blanks = vec![rusqlite::types::Null; statement.parameter_count()];
            let plan: Vec<String> = statement
                .query_map(rusqlite::params_from_iter(blanks), |row| row.get(3))
                .expect("explains")
                .collect::<rusqlite::Result<_>>()
                .expect("a plan");
            let wanted = format!(
                "SEARCH message_search_content USING COVERING INDEX message_search_by_message {lookup}"
            );
            assert!(plan.contains(&wanted), "{plan:?}");
            // SQLite says SCAN for any virtual table; the `=` is FTS5 being handed a rowid.
            let by_rowid = "SCAN message_search VIRTUAL TABLE INDEX 0:=";
            assert!(plan.iter().any(|step| step == by_rowid), "{plan:?}");
        }
    }

    #[test]
    fn a_reply_an_edit_and_a_removal_leave_exactly_the_stored_messages() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = seeded(dir.path());

        let reply = |text: &str| json!([{"position": 3, "message": {"id": "m3", "role": "assistant", "content": text}}]);
        for text in ["part", "part of it"] {
            assert!(
                storage
                    .save_messages(&save(reply(text), 4, Some("m3")))
                    .expect("saves")
            );
        }
        let before = ["one/m0=alpha", "one/m1=beta", "one/m2=gamma"];
        assert_eq!(rows(&storage), with_other(&before));
        assert!(
            storage
                .save_messages(&save(reply("whole"), 4, None))
                .expect("saves")
        );
        let finished = [&before[..], &["one/m3=whole"]].concat();
        assert_eq!(rows(&storage), with_other(&finished));

        let edit =
            json!([{"position": 1, "message": {"id": "m1", "role": "user", "content": "edited"}}]);
        assert!(storage.save_messages(&save(edit, 4, None)).expect("saves"));
        let edited = [
            "one/m0=alpha",
            "one/m1=edited",
            "one/m2=gamma",
            "one/m3=whole",
        ];
        assert_eq!(rows(&storage), with_other(&edited));

        assert!(storage.delete_message("one", "m2").expect("deletes"));
        let shorter = ["one/m0=alpha", "one/m1=edited", "one/m3=whole"];
        assert_eq!(rows(&storage), with_other(&shorter));

        let turn = TurnStateSave {
            chat_id: "one".to_owned(),
            messages: chat("one", &["alpha", "rewritten"])
                .messages
                .expect("messages"),
            ..TurnStateSave::default()
        };
        assert!(storage.save_turn_state(&turn).expect("saves"));
        let rewritten = ["one/m0=alpha", "one/m1=rewritten"];
        assert_eq!(rows(&storage), with_other(&rewritten));

        storage.delete_chat("one").expect("deletes");
        assert_eq!(rows(&storage), OTHER);
        assert_eq!(storage.search_chats("alpha").len(), 1);
        assert!(storage.search_chats("rewritten").is_empty());
    }

    #[test]
    fn a_dismissed_notice_and_a_deleted_project_leave_no_search_rows() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = seeded(dir.path());
        let notice = serde_json::from_value(
            json!({"id": "n", "role": "assistant", "content": "notice", "notice": {"kind": "info"}}),
        )
        .expect("a message");
        assert!(
            storage
                .append_message("one", &notice, 3.0)
                .expect("appends")
        );
        assert_eq!(storage.search_chats("notice").len(), 1);
        assert!(!storage.delete_notice_message("one", "m0").expect("leaves"));
        assert!(storage.delete_notice_message("one", "n").expect("deletes"));
        assert_eq!(rows(&storage).len(), 6);

        storage
            .lock()
            .expect("open")
            .execute_batch(
                "INSERT INTO workspaces (id, name, kind, created_at, updated_at) VALUES ('p', 'P', 'project', 1, 1);
                 UPDATE chats SET workspace_id = 'p' WHERE id = 'one';",
            )
            .expect("moves the chat into a project");
        assert_eq!(storage.delete_workspace("p").expect("deletes"), 1);
        assert_eq!(rows(&storage), OTHER);
    }

    #[test]
    fn an_older_database_gains_the_index_and_keeps_its_rows() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = seeded(dir.path());
        let before = rows(&storage);
        storage
            .lock()
            .expect("open")
            .execute_batch("DROP INDEX message_search_by_message")
            .expect("as an older build left it");
        assert!(!has_content_index(&storage));
        // Without the index a removal still finds its rows.
        assert!(storage.delete_message("one", "m0").expect("deletes"));
        assert_eq!(rows(&storage), before[1..]);
        drop(storage);

        let storage = Storage::open(dir.path()).expect("opens");
        assert!(storage.set_aside().is_none());
        assert!(has_content_index(&storage));
        assert_eq!(rows(&storage), before[1..]);
        storage.delete_chat("one").expect("deletes");
        assert_eq!(rows(&storage), OTHER);
    }

    #[test]
    fn a_database_that_cannot_take_the_index_still_opens() {
        let dir = tempfile::tempdir().expect("temp");
        let storage = seeded(dir.path());
        storage
            .lock()
            .expect("open")
            .execute_batch("DROP INDEX message_search_by_message")
            .expect("as an older build left it");
        drop(storage);

        let file = dir.path().join("draggy.db");
        let writable = std::fs::metadata(&file).expect("reads").permissions();
        let mut locked = writable.clone();
        locked.set_readonly(true);
        std::fs::set_permissions(&file, locked).expect("locks");
        // Root writes through a read-only mode, so there is nothing to test there.
        if std::fs::OpenOptions::new().write(true).open(&file).is_ok() {
            return;
        }
        let storage = Storage::open(dir.path()).expect("opens");
        assert!(!has_content_index(&storage));
        assert_eq!(storage.search_chats("alpha").len(), 2);
        drop(storage);
        std::fs::set_permissions(&file, writable).expect("unlocks");
    }

    #[test]
    fn an_older_build_that_guards_the_inner_tables_still_writes_to_the_index() {
        let dir = tempfile::tempdir().expect("temp");
        drop(seeded(dir.path()));
        {
            let older = Connection::open(dir.path().join("draggy.db")).expect("opens");
            let guard = rusqlite::config::DbConfig::SQLITE_DBCONFIG_DEFENSIVE;
            assert!(older.set_db_config(guard, true).expect("guards"));
            older
                .execute_batch(
                    "DELETE FROM message_search WHERE chat_id = 'one' AND message_id = 'm0';
                     INSERT INTO message_search (chat_id, message_id, body) VALUES ('one', 'm9', 'older');",
                )
                .expect("writes as before");
        }
        let storage = Storage::open(dir.path()).expect("opens");
        storage.delete_message("one", "m9").expect("deletes");
        let left = ["one/m1=beta", "one/m2=gamma"];
        assert_eq!(rows(&storage), with_other(&left));
    }

    #[test]
    fn a_database_that_lost_an_inner_search_table_is_still_rebuilt() -> Result<(), StorageError> {
        for table in ["data", "idx", "docsize"] {
            let dir = tempfile::tempdir()?;
            drop(seeded(dir.path()));
            Connection::open(dir.path().join("draggy.db"))?
                .execute_batch(&format!("DROP TABLE message_search_{table}"))?;
            let storage = Storage::open(dir.path())?;
            assert!(storage.set_aside().is_some(), "{table}");
            assert!(has_content_index(&storage), "{table}");
            assert_eq!(rows(&storage).len(), 6, "{table}");
        }
        Ok(())
    }
}
