//! Projects in Chat: which project a chat is in, and what a version without `project_id` makes of the same file.
//! The statements under `earlier` are the ones that version runs, copied so that later edits here cannot change them.

use std::path::Path;

use draggy_storage::{Chat, ChatMetaPatch, Storage, Workspace};
use rusqlite::Connection;
use serde_json::{Value, json};

mod earlier {
    pub const SAVE_CHAT: &str =
        "INSERT INTO chats (id, title, updated_at, is_out_of_context, compaction, workspace_id, plan,
           pinned, generation, view)
         VALUES (?1, ?2, ?3, 0, NULL, ?4, NULL, 0, NULL, NULL)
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
    pub const LIST_CHATS: &str = "SELECT id, workspace_id FROM chats ORDER BY id";
    /// Its "Clear code sessions": every chat outside the default workspace.
    pub const CLEAR_CODE: &str = "DELETE FROM chats WHERE workspace_id <> 'default'";
}

fn workspace(id: &str, name: &str, kind: &str, root: Option<&str>) -> Workspace {
    serde_json::from_value(json!({
        "id": id, "name": name, "kind": kind, "rootPath": root, "permissionMode": "turbo", "createdAt": 1000
    }))
    .expect("a workspace")
}

fn chat(id: &str, workspace_id: &str) -> Chat {
    serde_json::from_value(json!({
        "id": id, "title": format!("Chat {id}"), "updatedAt": 2000, "workspaceId": workspace_id,
        "messages": [{"id": "m1", "role": "user", "content": format!("words of {id}")}]
    }))
    .expect("a chat")
}

fn raw(folder: &Path) -> Connection {
    Connection::open(folder.join("draggy.db")).expect("the file opens")
}

/// Every chat's id and the workspace the app shows it in.
fn places(store: &Storage) -> Vec<(String, String)> {
    let mut found: Vec<_> = store
        .load_chats()
        .expect("chats load")
        .into_iter()
        .map(|chat| (chat.id.unwrap_or_default(), chat.workspace_id))
        .collect();
    found.sort();
    found
}

fn earlier_places(folder: &Path) -> Vec<(String, String)> {
    raw(folder)
        .prepare(earlier::LIST_CHATS)
        .expect("the earlier version's query runs")
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .expect("rows")
        .collect::<Result<_, _>>()
        .expect("rows read")
}

fn pairs(wanted: &[(&str, &str)]) -> Vec<(String, String)> {
    wanted
        .iter()
        .map(|(id, place)| ((*id).to_owned(), (*place).to_owned()))
        .collect()
}

/// A folder project, a Chat project, and a chat in each and in neither.
fn three_chats(folder: &Path) -> Storage {
    let store = Storage::open(folder).expect("a new database");
    store
        .save_workspace(&workspace(
            "code",
            "draggy",
            "project",
            Some("/work/draggy"),
        ))
        .expect("a folder project");
    store
        .save_workspace(&workspace("thesis", "Thesis", "chat", None))
        .expect("a Chat project");
    for (id, place) in [("a", "default"), ("b", "code"), ("c", "thesis")] {
        store.save_chat(&chat(id, place)).expect("a chat");
    }
    store
}

#[test]
fn opening_data_of_the_version_before_changes_no_row() {
    let folder = tempfile::tempdir().expect("temp dir");
    three_chats(folder.path())
        .delete_workspace("thesis")
        .expect("the earlier version has no Chat projects");
    let conn = raw(folder.path());
    conn.execute_batch("ALTER TABLE chats DROP COLUMN project_id")
        .expect("the table as the earlier version leaves it");
    conn.execute(
        earlier::SAVE_CHAT,
        rusqlite::params!["d", "Written before", 3000, "default"],
    )
    .expect("the earlier version saves");
    // An unnamed chat workspace that very old builds could leave behind.
    conn.execute_batch(
        "INSERT INTO workspaces VALUES ('old-chat', '', 'chat', NULL, 'turbo', NULL, NULL, 1, 1);
         INSERT INTO kv VALUES ('draggy_settings', '{\"theme\":\"dark\"}');",
    )
    .expect("rows");
    conn.execute(
        earlier::SAVE_CHAT,
        rusqlite::params!["e", "In an unnamed one", 3000, "old-chat"],
    )
    .expect("the earlier version saves");
    let before = rows(&conn);
    drop(conn);

    let store = Storage::open(folder.path()).expect("this version opens it");
    let wanted = pairs(&[
        ("a", "default"),
        ("b", "code"),
        ("c", "default"),
        ("d", "default"),
        ("e", "old-chat"),
    ]);
    assert_eq!(places(&store), wanted);
    store.close();
    assert_eq!(rows(&raw(folder.path())), before);
}

/// The rows of what a user could miss, by the columns the earlier version knows.
fn rows(conn: &Connection) -> Vec<String> {
    [
        "SELECT json_array(id, title, updated_at, is_out_of_context, compaction, workspace_id, plan, pinned, generation, view) FROM chats ORDER BY id",
        "SELECT json_array(id, chat_id, position, role, payload) FROM messages ORDER BY row_id",
        "SELECT json_array(id, name, kind, root_path, permission_mode, settings, grants, created_at, updated_at) FROM workspaces ORDER BY id",
        "SELECT json_array(key, value) FROM kv ORDER BY key",
    ]
    .iter()
    .flat_map(|sql| {
        conn.prepare(sql)
            .expect("query")
            .query_map([], |row| row.get::<_, String>(0))
            .expect("rows")
            .collect::<Result<Vec<_>, _>>()
            .expect("rows read")
    })
    .collect()
}

#[test]
fn a_chat_of_a_project_opens_in_it_again() {
    let folder = tempfile::tempdir().expect("temp dir");
    three_chats(folder.path()).close();

    let store = Storage::open(folder.path()).expect("opened again");
    let wanted = pairs(&[("a", "default"), ("b", "code"), ("c", "thesis")]);
    assert_eq!(places(&store), wanted);
    let mut listed: Vec<_> = store
        .load_chat_summaries()
        .expect("summaries")
        .into_iter()
        .map(|chat| (chat.id.unwrap_or_default(), chat.workspace_id))
        .collect();
    listed.sort();
    assert_eq!(listed, wanted);
}

#[test]
fn the_version_before_shows_keeps_and_never_clears_a_projects_chat() {
    let folder = tempfile::tempdir().expect("temp dir");
    three_chats(folder.path()).close();

    let wanted = pairs(&[("a", "default"), ("b", "code"), ("c", "default")]);
    assert_eq!(earlier_places(folder.path()), wanted);

    // It answers in the chat, then clears Code.
    let conn = raw(folder.path());
    conn.execute(
        earlier::SAVE_CHAT,
        rusqlite::params!["c", "Renamed there", 5000, "default"],
    )
    .expect("the earlier version saves");
    conn.execute_batch(earlier::CLEAR_CODE)
        .expect("the earlier version clears Code");
    drop(conn);

    let store = Storage::open(folder.path()).expect("updated again");
    assert_eq!(places(&store), pairs(&[("a", "default"), ("c", "thesis")]));
    let kept = store.load_chat("c").expect("loads").expect("still there");
    assert_eq!(kept.title, "Renamed there");
    assert_eq!(kept.messages.expect("messages").len(), 1);
}

#[test]
fn a_field_write_moves_a_chat_in_and_out() {
    let folder = tempfile::tempdir().expect("temp dir");
    let store = three_chats(folder.path());
    let patch = |fields: Value| -> ChatMetaPatch { serde_json::from_value(fields).expect("patch") };

    store
        .patch_chat_meta("a", &patch(json!({"workspaceId": "thesis"})))
        .expect("moved in");
    store
        .patch_chat_meta("c", &patch(json!({"workspaceId": "default"})))
        .expect("moved out");
    assert_eq!(
        places(&store),
        pairs(&[("a", "thesis"), ("b", "code"), ("c", "default")])
    );
    // Another field leaves the place alone.
    store
        .patch_chat_meta("a", &patch(json!({"title": "Outline", "pinned": true})))
        .expect("renamed");
    store
        .patch_chat_meta("b", &patch(json!({"title": "Fix"})))
        .expect("renamed");
    assert_eq!(
        places(&store),
        pairs(&[("a", "thesis"), ("b", "code"), ("c", "default")])
    );
}

#[test]
fn removing_a_projects_row_leaves_its_chats_in_chat() {
    let folder = tempfile::tempdir().expect("temp dir");
    let store = three_chats(folder.path());
    assert_eq!(store.delete_workspace("thesis").expect("removed"), 0);
    assert_eq!(
        places(&store),
        pairs(&[("a", "default"), ("b", "code"), ("c", "default")])
    );
    // A folder project still takes its sessions along.
    assert_eq!(store.delete_workspace("code").expect("removed"), 1);
}
