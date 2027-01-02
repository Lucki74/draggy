//! Clearing the chats of one side, Chat or Code, in one step.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use draggy_storage::{RunSave, SourceSave, Storage};
use rusqlite::Connection;
use serde_json::{Value, json};

fn save(storage: &Storage, id: &str, workspace: &str, shows: &str, files: &[&str]) {
    let files: Vec<_> = files
        .iter()
        .map(|text| json!({"name": "a.txt", "type": "text/plain", "content": text}))
        .collect();
    let chat = json!({"id": id, "title": id, "updatedAt": 1, "workspaceId": workspace, "messages": [
        {"id": "m1", "role": "user", "content": format!("lantern {id}"), "attachments": files},
        {"id": "m2", "role": "assistant", "content": "Report",
         "steps": [{"type": "research_run", "researchRun": {"id": shows}}]}]});
    storage
        .save_chat(&serde_json::from_value(chat).expect("a chat"))
        .expect("saves");
    let item = json!({"id": format!("q-{id}"), "content": format!("next for {id}")});
    storage
        .save_queue(id, &[serde_json::from_value(item).expect("an item")])
        .expect("queues");
}

fn run_of(storage: &Storage, id: &str, chat_id: &str) {
    let page = SourceSave {
        id: "s1".into(),
        status: "read".into(),
        text: Some(format!("compass {id}")),
        ..SourceSave::default()
    };
    storage
        .save_research_run(&RunSave {
            id: id.into(),
            chat_id: Some(chat_id.into()),
            question: "Why is the sky blue?".into(),
            depth: "quick".into(),
            status: "done".into(),
            plan_json: "{}".into(),
            hosts_json: "[]".into(),
            sources: vec![page],
            ..RunSave::default()
        })
        .expect("saves");
}

/// All that is stored: rows of the tables chats fill, what search finds, and the attached files.
fn stored(storage: &Storage, dir: &Path) -> Value {
    let rows = |sql: &str| -> Vec<String> {
        let conn = Connection::open(dir.join("draggy.db")).expect("opens");
        let mut statement = conn.prepare(sql).expect("prepares");
        let rows = statement.query_map([], |row| row.get(0)).expect("reads");
        rows.collect::<Result<_, _>>().expect("rows")
    };
    let mut files = Vec::new();
    let mut folders = vec![dir.join("blobs")];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).expect("lists") {
            let path = entry.expect("an entry").path();
            if path.is_dir() {
                folders.push(path);
            } else {
                files.push(path.display().to_string());
            }
        }
    }
    files.sort();
    let mut found: Vec<_> = storage
        .search_chats("lantern")
        .into_iter()
        .map(|hit| hit.chat_id)
        .collect();
    found.sort();
    json!({
        "chats": storage.load_chats().expect("loads"),
        "queues": rows("SELECT chat_id || payload FROM chat_queues ORDER BY 1"),
        "found": found,
        "indexed": rows("SELECT c0 || c1 || c2 FROM message_search_content ORDER BY 1"),
        "runs": rows("SELECT id || ' of ' || chat_id FROM research_runs ORDER BY 1"),
        "pages": rows("SELECT markdown FROM research_snapshots ORDER BY 1"),
        "research indexed": rows("SELECT c0 || c1 FROM research_search_content ORDER BY 1"),
        "files": files,
    })
}

fn other_side(storage: &Storage) {
    save(
        storage,
        "code-1",
        "project",
        "r-code",
        &["shared", "of code"],
    );
    save(storage, "code-2", "project", "r-shown", &[]);
    run_of(storage, "r-code", "code-1");
}

#[test]
fn one_side_goes_and_the_other_is_as_if_it_had_been_alone() {
    let (dir, alone) = (
        tempfile::tempdir().expect("dir"),
        tempfile::tempdir().expect("dir"),
    );
    let storage = Storage::open(dir.path()).expect("opens");
    other_side(&storage);
    save(
        &storage,
        "chat-1",
        "default",
        "r-chat",
        &["shared", "of chat"],
    );
    save(&storage, "chat-2", "default", "r-shown", &[]);
    run_of(&storage, "r-chat", "chat-1");
    run_of(&storage, "r-shown", "chat-2");
    storage
        .delete_chats(&["chat-1", "chat-2"])
        .expect("deletes");

    // A run that a chat of the other side shows too stays, and is that chat's own from now on.
    let expected = Storage::open(alone.path()).expect("opens");
    other_side(&expected);
    run_of(&expected, "r-shown", "code-2");
    let shown = |storage: &Storage, dir: &Path| {
        let mut all = stored(storage, dir);
        for file in all["files"].as_array_mut().expect("files") {
            *file = json!(
                file.as_str()
                    .expect("a path")
                    .replace(&dir.display().to_string(), "")
            );
        }
        all
    };
    let left = shown(&storage, dir.path());
    assert_eq!(left["files"].as_array().map(Vec::len), Some(2));
    assert_eq!(left, shown(&expected, alone.path()));
}

#[test]
fn a_delete_that_fails_at_the_last_chat_keeps_all_of_them() {
    let dir = tempfile::tempdir().expect("dir");
    let storage = Storage::open(dir.path()).expect("opens");
    other_side(&storage);
    save(&storage, "chat-1", "default", "r-chat", &["of chat"]);
    save(&storage, "chat-2", "default", "none", &[]);
    run_of(&storage, "r-chat", "chat-1");
    let before = stored(&storage, dir.path());
    let other = Connection::open(dir.path().join("draggy.db")).expect("opens");
    other
        .execute_batch("CREATE TRIGGER refuse BEFORE DELETE ON chats WHEN OLD.id = 'chat-2' BEGIN SELECT RAISE(ABORT, 'no'); END;")
        .expect("a trigger");
    assert!(storage.delete_chats(&["chat-1", "chat-2"]).is_err());
    assert_eq!(stored(&storage, dir.path()), before);
}

#[test]
fn the_other_side_can_be_read_and_saved_during_the_delete() {
    let dir = tempfile::tempdir().expect("dir");
    let storage = Storage::open(dir.path()).expect("opens");
    other_side(&storage);
    let ids: Vec<String> = (0..30).map(|n| format!("chat-{n}")).collect();
    for id in &ids {
        save(&storage, id, "default", "none", &["of chat"]);
    }
    // Holds the delete up right before its end, when the last chat goes.
    let other = Connection::open(dir.path().join("draggy.db")).expect("opens");
    other
        .execute_batch(
            "CREATE TRIGGER slow BEFORE DELETE ON chats WHEN OLD.id = 'chat-29' BEGIN
               SELECT COUNT(*) FROM (WITH RECURSIVE n(x) AS (SELECT 1 UNION ALL SELECT x + 1 FROM n WHERE x < 6000000)
                 SELECT x FROM n);
             END;",
        )
        .expect("a trigger");
    let deleted = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            storage.delete_chats(&ids).expect("deletes");
            deleted.store(true, Ordering::SeqCst);
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(storage.load_chat("code-1").expect("reads").is_some());
        assert_eq!(
            storage.list_chats().expect("lists").len(),
            32,
            "all or none"
        );
        assert!(!deleted.load(Ordering::SeqCst), "the reads did not wait");
        save(&storage, "code-3", "project", "none", &[]);
    });
    assert_eq!(storage.list_chats().expect("lists").len(), 3);
}
