//! Damaged databases: what is kept aside, what is rescued, and what the store promises to its callers.

use std::fs;
use std::path::Path;

use draggy_storage::{
    Chat, CheckpointInput, SCHEMA_VERSION, Storage, StorageError, Workspace, WorkspaceKind,
};
use serde_json::json;

fn assert_send_sync<T: Send + Sync>() {}

#[test]
fn storage_can_be_shared_across_threads() {
    assert_send_sync::<Storage>();
}

#[test]
fn a_file_that_is_not_a_database_is_kept_aside() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::write(
        dir.path().join("draggy.db"),
        "this is not a database at all",
    )
    .expect("write garbage");

    let store = Storage::open(dir.path()).expect("open starts clean");
    store
        .save_chat(&chat("fresh"))
        .expect("the fresh database takes a save");

    let kept = quarantined(dir.path());
    assert_eq!(
        kept.len(),
        1,
        "exactly one quarantined file, found {kept:?}"
    );
    assert_eq!(
        fs::read_to_string(dir.path().join(&kept[0])).expect("read the kept file"),
        "this is not a database at all",
        "the damaged bytes are kept, not deleted"
    );
    assert_eq!(store.load_chats().expect("chats load").len(), 1);
    assert_eq!(
        store.set_aside(),
        Some(dir.path().join(&kept[0]).as_path()),
        "the open says where the damaged file went"
    );
}

#[test]
fn a_rebuild_keeps_the_damaged_file_and_rescues_its_chats() {
    let dir = tempfile::tempdir().expect("temp dir");
    {
        let store = Storage::open(dir.path()).expect("open");
        store.save_chat(&chat("keep")).expect("save");
    }
    {
        let conn = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("open file");
        conn.execute_batch("DROP TABLE message_search_data")
            .expect("break the search index");
    }

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(
        quarantined(dir.path()).len(),
        1,
        "the damaged file is kept beside the new one"
    );
    let chats = store.load_chats().expect("chats load");
    assert_eq!(
        chats
            .iter()
            .map(|chat| chat.id.as_deref().unwrap_or_default())
            .collect::<Vec<_>>(),
        ["keep"]
    );
    assert_eq!(
        chats[0].workspace_id, "default",
        "a rescued chat lands in the default workspace"
    );
}

#[test]
fn a_rebuild_keeps_the_checkpoints_and_never_hands_out_their_ids_again() {
    let dir = tempfile::tempdir().expect("temp dir");
    let change = |path: &str| CheckpointInput {
        workspace_id: Some("ws".to_owned()),
        chat_id: Some("keep".to_owned()),
        path: path.to_owned(),
        action: Some("write".to_owned()),
        before_hash: Some("b".repeat(64)),
        after_hash: Some("a".repeat(64)),
        created_at: 1000.0,
        ..CheckpointInput::default()
    };
    let (kept, undone) = {
        let store = saved(dir.path());
        let kept = store.add_checkpoint(&change("/p/a.txt")).expect("add");
        let undone = store.add_checkpoint(&change("/p/b.txt")).expect("add");
        store
            .drop_checkpoint(undone)
            .expect("the newest change undone");
        (
            store.get_checkpoint(kept).expect("read").expect("a row"),
            undone,
        )
    };
    rusqlite::Connection::open(dir.path().join("draggy.db"))
        .expect("open file")
        .execute_batch("DROP TABLE message_search_data")
        .expect("break the search index");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(quarantined(dir.path()).len(), 1, "it was rebuilt");
    assert_eq!(store.get_checkpoint(kept.id).expect("read"), Some(kept));
    // A saved step still names the undone change's id, so a new change must not get it.
    let next = store.add_checkpoint(&change("/p/c.txt")).expect("add");
    assert!(next > undone, "new id {next}, undone id {undone}");
}

#[test]
fn a_clean_open_keeps_no_quarantined_file() {
    let dir = tempfile::tempdir().expect("temp dir");
    {
        let store = Storage::open(dir.path()).expect("open");
        store.save_chat(&chat("a")).expect("save");
    }
    let _reopened = Storage::open(dir.path()).expect("reopen");

    assert!(quarantined(dir.path()).is_empty());
}

#[test]
fn a_database_from_a_newer_build_is_refused_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(saved(dir.path()));
    let db = dir.path().join("draggy.db");
    rusqlite::Connection::open(&db)
        .expect("open file")
        .execute("UPDATE kv SET value = '9' WHERE key = 'schema_version'", [])
        .expect("mark a newer schema");
    let before = fs::read(&db).expect("read");

    let refused = Storage::open(dir.path())
        .err()
        .expect("a newer schema is refused");

    assert!(
        matches!(refused, StorageError::NewerSchema { found, known } if found == 9.0 && known == SCHEMA_VERSION),
        "{refused}"
    );
    assert_eq!(
        fs::read(&db).expect("read"),
        before,
        "the file is not changed"
    );
    assert!(quarantined(dir.path()).is_empty());
}

#[test]
fn a_read_only_database_that_needs_a_column_is_left_in_place() {
    let dir = tempfile::tempdir().expect("temp dir");
    saved_with_old_columns(dir.path());
    let db = dir.path().join("draggy.db");
    let mut permissions = fs::metadata(&db).expect("metadata").permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&db, permissions.clone()).expect("make read-only");
    // Root writes through a read-only mode, so there is nothing to test there.
    if fs::OpenOptions::new().write(true).open(&db).is_ok() {
        return;
    }

    let outcome = Storage::open(dir.path());

    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&db, permissions).expect("make writable again");
    assert!(outcome.is_err(), "the open is refused");
    assert!(quarantined(dir.path()).is_empty(), "nothing set aside");
}

#[test]
fn a_folder_at_the_database_path_is_left_in_place() {
    let dir = tempfile::tempdir().expect("temp dir");
    fs::create_dir(dir.path().join("draggy.db")).expect("a folder where the file goes");

    assert!(Storage::open(dir.path()).is_err());
    assert!(dir.path().join("draggy.db").is_dir());
    assert!(quarantined(dir.path()).is_empty());
}

#[test]
fn only_sqlite_damage_codes_count_as_damage() {
    let code = |code| {
        StorageError::Sql(rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(code),
            None,
        ))
        .is_damage()
    };
    assert!(code(rusqlite::ffi::SQLITE_CORRUPT));
    assert!(code(rusqlite::ffi::SQLITE_NOTADB));
    for other in [
        rusqlite::ffi::SQLITE_BUSY,
        rusqlite::ffi::SQLITE_LOCKED,
        rusqlite::ffi::SQLITE_FULL,
        rusqlite::ffi::SQLITE_READONLY,
        rusqlite::ffi::SQLITE_PERM,
        rusqlite::ffi::SQLITE_CANTOPEN,
        rusqlite::ffi::SQLITE_IOERR,
    ] {
        assert!(!code(other), "code {other} is not damage");
    }
}

/// A database with one saved chat, as an older build left it: without the `plan` column.
fn saved_with_old_columns(dir: &Path) {
    drop(saved(dir));
    rusqlite::Connection::open(dir.join("draggy.db"))
        .expect("open file")
        .execute_batch("ALTER TABLE chats DROP COLUMN plan")
        .expect("drop a column a later build added");
}

fn saved(dir: &Path) -> Storage {
    let store = Storage::open(dir).expect("open");
    store.save_chat(&chat("keep")).expect("save");
    store
}

fn chat(id: &str) -> Chat {
    serde_json::from_value(json!({
        "id": id,
        "title": format!("Chat {id}"),
        "updatedAt": 1000,
        "messages": [{"id": "m1", "role": "user", "content": "important message"}]
    }))
    .expect("a chat deserialises")
}

fn quarantined(dir: &Path) -> Vec<String> {
    fs::read_dir(dir)
        .expect("read the folder")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains(".corrupt-"))
        .collect()
}

/// A database with one of everything the app stores: a project with a grant and a chat in it, a message with an
/// attachment, settings, a provider, a memory, a finished and an interrupted research run, a video, a queue, a
/// statistics row and a checkpoint.
fn filled(dir: &Path) -> Storage {
    let store = Storage::open(dir).expect("open");
    let project: draggy_storage::Workspace = serde_json::from_value(json!({
        "id": "proj", "name": "Project", "kind": "project", "rootPath": "/p",
        "permissionMode": "ask", "grants": [{"tool": "run_command", "scope": "always"}]
    }))
    .expect("a workspace");
    store.save_workspace(&project).expect("project");
    let chat: Chat = serde_json::from_value(json!({
        "id": "keep", "title": "Chat keep", "updatedAt": 1000, "workspaceId": "proj", "pinned": true,
        "plan": {"items": ["one"]}, "generation": {"model": "m"},
        "messages": [
            {"id": "m1", "role": "user", "content": "important message",
             "attachments": [{"name": "a.txt", "type": "text/plain", "content": "data:text/plain;base64,aGk="}]},
            {"id": "m2", "role": "assistant", "content": "a reply"}
        ]
    }))
    .expect("a chat");
    store.save_chat(&chat).expect("chat");
    for (key, value) in [
        ("draggy_settings", r#"{"theme":"dark"}"#),
        ("providers", r#"[{"id":"p1","type":"openai"}]"#),
        ("memory.user", r#"[{"text":"likes tea"}]"#),
        ("onboarding", r#"{"done":true}"#),
        ("metrics_backfilled", "done"),
        ("research_library_migrated_v1", "1"),
    ] {
        store.set_value(key, value).expect("a setting");
    }
    for (id, status) in [("done-run", "done"), ("open-run", "gathering")] {
        store
            .save_research_run(&draggy_storage::RunSave {
                id: id.to_owned(),
                chat_id: Some("keep".to_owned()),
                workspace_id: Some("proj".to_owned()),
                question: format!("question of {id}"),
                depth: "standard".to_owned(),
                status: status.to_owned(),
                plan_json: "{}".to_owned(),
                started_at: 1000,
                hosts_json: "[]".to_owned(),
                sources: vec![draggy_storage::SourceSave {
                    id: "s1".to_owned(),
                    url: "https://example.com".to_owned(),
                    canonical_url: "https://example.com".to_owned(),
                    status: "read".to_owned(),
                    text: Some("page text".to_owned()),
                    ..Default::default()
                }],
                notes: vec![draggy_storage::NoteSave {
                    id: "n1".to_owned(),
                    claim: "a claim".to_owned(),
                    quote: "a quote".to_owned(),
                    source_id: "s1".to_owned(),
                    confidence: "high".to_owned(),
                    ..Default::default()
                }],
                ..Default::default()
            })
            .expect("a research run");
        store
            .append_research_event(id, 1001, "note", "{}", Some(("event page", "{}")), None)
            .expect("a research event");
    }
    let (video, _) = store.import_video_bytes(b"video bytes").expect("a video");
    store
        .put_video_index(&video, 1, r#"{"frames":1}"#)
        .expect("its index");
    store
        .save_queue(
            "keep",
            &[draggy_storage::StoredQueueItem {
                id: "q1".to_owned(),
                content: "send later".to_owned(),
                attachments: None,
                typed_text: None,
                agent: None,
            }],
        )
        .expect("a queue");
    let metric: draggy_storage::MetricInput = serde_json::from_value(
        json!({"recordedAt": 1000, "chatId": "keep", "model": "m", "responseTokens": 5}),
    )
    .expect("a metric");
    store.record_metric(&metric).expect("statistics");
    store
        .add_checkpoint(&draggy_storage::CheckpointInput {
            workspace_id: Some("proj".to_owned()),
            path: "/p/a.txt".to_owned(),
            action: Some("write".to_owned()),
            created_at: 1000.0,
            ..Default::default()
        })
        .expect("a checkpoint");
    store
}

/// Fills a database, damages its search index and opens it again, which rebuilds it.
fn rebuilt(dir: &Path) -> Storage {
    drop(filled(dir));
    damage(dir, "DROP TABLE message_search_data");
    let store = Storage::open(dir).expect("open rebuilds");
    assert_eq!(quarantined(dir).len(), 1, "it was rebuilt");
    store
}

fn damage(dir: &Path, sql: &str) {
    rusqlite::Connection::open(dir.join("draggy.db"))
        .expect("open file")
        .execute_batch(sql)
        .expect("damage");
}

/// Overwrites the start of a table's first page, so nothing in it can be read.
fn make_unreadable(dir: &Path, table: &str) {
    let file = dir.join("draggy.db");
    let (root, page) = {
        let conn = rusqlite::Connection::open(&file).expect("open file");
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .expect("checkpoint");
        let root: i64 = conn
            .query_row(
                "SELECT rootpage FROM sqlite_master WHERE name = ?1",
                [table],
                |row| row.get(0),
            )
            .expect("root page");
        let page: i64 = conn
            .query_row("PRAGMA page_size", [], |row| row.get(0))
            .expect("page size");
        (root, page)
    };
    let mut bytes = fs::read(&file).expect("read file");
    let start = usize::try_from((root - 1) * page).expect("offset");
    bytes[start..start + 100].fill(0xEE);
    fs::write(&file, bytes).expect("scribble the table");
}

/// Overwrites one of the pages a table's rows are on, leaving the rest readable.
fn make_one_page_unreadable(dir: &Path, table: &str) {
    let file = dir.join("draggy.db");
    let root: i64 = {
        let conn = rusqlite::Connection::open(&file).expect("open file");
        conn.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)")
            .expect("checkpoint");
        conn.query_row(
            "SELECT rootpage FROM sqlite_master WHERE name = ?1",
            [table],
            |row| row.get(0),
        )
        .expect("root page")
    };
    let mut bytes = fs::read(&file).expect("read file");
    let page = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
    let start = (usize::try_from(root).expect("page number") - 1) * page;
    assert_eq!(bytes[start], 5, "the table spans more than one page");
    // The second of the pages below the root: a cell starts with the number of its page.
    let cell = start + usize::from(u16::from_be_bytes([bytes[start + 14], bytes[start + 15]]));
    let child = u32::from_be_bytes(bytes[cell..cell + 4].try_into().expect("page number"));
    let start = (child as usize - 1) * page;
    bytes[start..start + 100].fill(0xEE);
    fs::write(&file, bytes).expect("scribble the page");
}

/// Every row of every table a person's data lives in, as text, by table. A search index's inner tables are left out.
fn rows(file: &Path) -> std::collections::BTreeMap<String, Vec<String>> {
    let conn = rusqlite::Connection::open(file).expect("open file");
    let tables: Vec<String> = conn
        .prepare(
            "SELECT name FROM sqlite_master t WHERE type = 'table' AND NOT EXISTS (
               SELECT 1 FROM sqlite_master v WHERE v.sql LIKE 'CREATE VIRTUAL TABLE%' AND t.name LIKE v.name || '\\_%' ESCAPE '\\')",
        )
        .expect("tables")
        .query_map([], |row| row.get(0))
        .expect("tables")
        .collect::<rusqlite::Result<_>>()
        .expect("tables");
    tables
        .into_iter()
        .map(|table| {
            let mut statement = conn
                .prepare(&format!("SELECT * FROM \"{table}\""))
                .expect("read");
            let width = statement.column_count();
            let mut found: Vec<String> = statement
                .query_map([], |row| {
                    (0..width)
                        .map(|i| row.get_ref(i).map(shown))
                        .collect::<rusqlite::Result<Vec<_>>>()
                        .map(|values| values.join(" | "))
                })
                .expect("rows")
                .collect::<rusqlite::Result<_>>()
                .expect("rows");
            found.sort();
            (table, found)
        })
        .collect()
}

/// A stored value as readable text, so a row can be told apart by its key.
fn shown(value: rusqlite::types::ValueRef<'_>) -> String {
    match value {
        rusqlite::types::ValueRef::Text(text) => format!("{:?}", String::from_utf8_lossy(text)),
        other => format!("{other:?}"),
    }
}

#[test]
fn a_rebuild_keeps_one_of_everything() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    let before = rows(&dir.path().join("draggy.db"));
    for (table, found) in &before {
        assert!(
            !found.is_empty(),
            "fill {table} in `filled` so the rebuild is checked for it"
        );
    }
    damage(dir.path(), "DROP TABLE message_search_data");
    drop(Storage::open(dir.path()).expect("open rebuilds"));

    assert_eq!(quarantined(dir.path()).len(), 1, "it was rebuilt");
    let after = rows(&dir.path().join("draggy.db"));
    for (table, found) in &before {
        assert_eq!(after.get(table), Some(found), "{table}");
    }
    assert_eq!(
        after.keys().collect::<Vec<_>>(),
        before.keys().collect::<Vec<_>>()
    );
}

#[test]
fn a_rebuilt_chat_stays_in_its_project_with_its_grants() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = rebuilt(dir.path());

    let chat = store.load_chat("keep").expect("read").expect("the chat");
    assert_eq!(chat.workspace_id, "proj");
    assert!(chat.pinned);
    let project = store
        .get_workspace("proj")
        .expect("read")
        .expect("the project");
    assert_eq!(project.grants.len(), 1);
    assert_eq!(store.search_chats("important").len(), 1, "found by search");
}

#[test]
fn a_rebuild_keeps_settings_providers_and_memories() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = rebuilt(dir.path());

    for key in ["draggy_settings", "providers", "memory.user", "onboarding"] {
        assert!(store.get_value(key).expect("read").is_some(), "{key}");
    }
    assert_eq!(
        store.get_value("schema_version").expect("read").as_deref(),
        Some(SCHEMA_VERSION.to_string().as_str())
    );
}

#[test]
fn a_rebuild_keeps_research_runs_listed_and_resumable() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = rebuilt(dir.path());

    assert_eq!(store.list_research_runs(None, 10).expect("list").len(), 2);
    let resumable = store
        .list_resumable_research_runs(None, 10)
        .expect("resumable");
    assert_eq!(
        resumable
            .iter()
            .map(|run| run.id.as_str())
            .collect::<Vec<_>>(),
        ["open-run"]
    );
    let run = store
        .get_research_run("done-run")
        .expect("read")
        .expect("the run");
    assert_eq!((run.sources.len(), run.notes.len()), (1, 1));
    assert_eq!(
        store
            .load_research_events("open-run", None)
            .expect("events")
            .len(),
        1
    );
    let next = store
        .append_research_event("open-run", 1002, "note", "{}", None, None)
        .expect("the run goes on");
    assert!(next > 2, "event {next} reuses an old number");
}

#[test]
fn a_rebuild_keeps_the_video_index_queues_and_statistics() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = rebuilt(dir.path());

    let (video, _) = store
        .import_video_bytes(b"video bytes")
        .expect("the same video");
    assert!(store.get_video_index(&video).expect("read").is_some());
    assert!(
        store.video_path(&video).expect("read").is_some(),
        "the video opens"
    );
    assert_eq!(store.load_queues().expect("queues")["keep"].len(), 1);
    assert_eq!(store.list_metrics(0.0).expect("statistics").len(), 1);
}

#[test]
fn a_table_that_cannot_be_read_is_dropped_and_the_rest_kept() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    make_unreadable(dir.path(), "metrics");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(quarantined(dir.path()).len(), 1, "it was rebuilt");
    assert!(store.list_metrics(0.0).expect("statistics").is_empty());
    assert_eq!(store.get_value("metrics_backfilled").expect("read"), None);
    assert!(
        store
            .get_value("research_library_migrated_v1")
            .expect("read")
            .is_some()
    );
    assert!(store.load_chat("keep").expect("read").is_some());
    assert!(store.get_value("providers").expect("read").is_some());
    assert_eq!(store.list_research_runs(None, 10).expect("list").len(), 2);
}

#[test]
fn one_unreadable_page_costs_only_the_rows_on_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    let many = |table: &str| {
        rusqlite::Connection::open(dir.path().join("draggy.db"))
            .expect("open file")
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
                row.get::<_, i64>(0)
            })
            .expect("count")
    };
    damage(
        dir.path(),
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400)
         INSERT INTO messages (id, chat_id, position, role, payload)
           SELECT 'more-' || i, 'keep', 1000 + i, 'user', json_object('id', 'more-' || i, 'role', 'user', 'content', hex(zeroblob(200))) FROM n;
         WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 400)
         INSERT INTO kv (key, value) SELECT 'more-' || i, hex(zeroblob(100)) FROM n;",
    );
    let before = (many("messages"), many("kv"));
    make_one_page_unreadable(dir.path(), "messages");
    make_one_page_unreadable(dir.path(), "kv");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(quarantined(dir.path()).len(), 1, "it was rebuilt");
    let after = (many("messages"), many("kv"));
    assert!(
        after.0 < before.0 && after.0 > before.0 - 20,
        "{before:?} {after:?}"
    );
    assert!(
        after.1 < before.1 && after.1 > before.1 - 40,
        "{before:?} {after:?}"
    );
    assert_eq!(store.list_metrics(0.0).expect("statistics").len(), 1);
    for key in ["metrics_backfilled", "research_library_migrated_v1"] {
        assert!(store.get_value(key).expect("read").is_some(), "{key}");
    }
}

#[test]
fn research_that_only_partly_came_back_is_copied_from_the_library_again() {
    let dir = tempfile::tempdir().expect("temp dir");
    let before = {
        let store = filled(dir.path());
        for n in 0..200 {
            store
                .save_research_run(&draggy_storage::RunSave {
                    id: format!("more-{n}"),
                    question: "why ".repeat(50),
                    depth: "deep".into(),
                    status: "done".into(),
                    plan_json: "{}".into(),
                    hosts_json: "[]".into(),
                    ..Default::default()
                })
                .expect("save");
        }
        store.list_research_runs(None, 999).expect("list").len()
    };
    make_one_page_unreadable(dir.path(), "research_runs");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    let after = store.list_research_runs(None, 999).expect("list").len();
    assert!(after > 0 && after < before, "{before} {after}");
    let flag = store.get_value("research_library_migrated_v1");
    assert_eq!(flag.expect("read"), None);
}

#[test]
fn a_lost_settings_table_leaves_the_passes_marked_done_for_the_tables_that_came_back() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    make_unreadable(dir.path(), "kv");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(store.get_value("providers").expect("read"), None);
    assert_eq!(store.list_metrics(0.0).expect("statistics").len(), 1);
    for key in ["metrics_backfilled", "research_library_migrated_v1"] {
        assert_eq!(
            store.get_value(key).expect("read").as_deref(),
            Some("done"),
            "{key}"
        );
    }
}

#[test]
fn a_pass_stays_done_when_the_old_file_never_had_its_table() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    damage(
        dir.path(),
        "PRAGMA foreign_keys = OFF; DROP TABLE research_runs; DROP TABLE message_search_data",
    );

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(
        store
            .get_value("research_library_migrated_v1")
            .expect("read")
            .as_deref(),
        Some("1")
    );
}

#[test]
fn a_chat_whose_project_was_lost_moves_to_the_default_workspace() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    make_unreadable(dir.path(), "workspaces");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert!(store.get_workspace("proj").expect("read").is_none());
    let chat = store.load_chat("keep").expect("read").expect("the chat");
    assert!(
        store
            .get_workspace(&chat.workspace_id)
            .expect("read")
            .is_some(),
        "{} exists",
        chat.workspace_id
    );
}

#[test]
fn one_message_that_cannot_be_read_leaves_the_others_in_the_search_index() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    damage(
        dir.path(),
        "UPDATE messages SET payload = '{' WHERE id = 'm2'; DROP TABLE message_search_data",
    );

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(store.search_chats("important").len(), 1);
}

#[test]
fn a_rebuild_that_was_cut_short_starts_over() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    damage(dir.path(), "DROP TABLE message_search_data");
    // What a stop part way leaves behind: a new file with the tables made and nothing in them.
    let other = tempfile::tempdir().expect("temp dir");
    drop(Storage::open(other.path()).expect("open"));
    for name in ["draggy.db.rebuilding", "draggy.db.rebuilt"] {
        fs::copy(other.path().join("draggy.db"), dir.path().join(name)).expect("copy");
    }

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert!(store.set_aside().is_some());
    assert_eq!(store.search_chats("important").len(), 1);
    drop(store);
    let left: Vec<String> = fs::read_dir(dir.path())
        .expect("read the folder")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| name.contains(".rebuil"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn a_finished_rebuild_that_was_not_moved_into_place_is_used() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(rebuilt(dir.path()));
    let kept = dir.path().join(quarantined(dir.path()).remove(0));
    fs::rename(
        dir.path().join("draggy.db"),
        dir.path().join("draggy.db.rebuilt"),
    )
    .expect("rename");

    let store = Storage::open(dir.path()).expect("open");

    assert_eq!(store.set_aside(), Some(kept.as_path()));
    assert_eq!(store.search_chats("important").len(), 1);
}

#[test]
fn messages_whose_chat_was_lost_come_back_in_a_chat_named_after_them() {
    for lost in ["one chat", "every chat"] {
        let dir = tempfile::tempdir().expect("temp dir");
        drop(filled(dir.path()));
        if lost == "one chat" {
            damage(
                dir.path(),
                "PRAGMA foreign_keys = OFF; DELETE FROM chats; DROP TABLE message_search_data",
            );
        } else {
            make_unreadable(dir.path(), "chats");
        }

        let store = Storage::open(dir.path()).expect("open rebuilds");

        let chat = store.load_chat("keep").expect("read").expect("the chat");
        let messages = chat.messages.expect("messages");
        assert_eq!(messages.len(), 2, "{lost}");
        assert_eq!(chat.title, "important message", "{lost}");
        assert_eq!(messages[0].attachments.len(), 1, "{lost}");
        assert_eq!(store.search_chats("important").len(), 1, "{lost}");
        let conn = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("open file");
        let broken: i64 = conn
            .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .expect("check");
        assert_eq!(broken, 0, "{lost}");
    }
}

#[test]
fn rows_of_lost_research_runs_do_not_stay_behind() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    make_unreadable(dir.path(), "research_runs");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert!(store.load_chat("keep").expect("read").is_some());
    let conn = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("open file");
    let broken: i64 = conn
        .query_row("SELECT COUNT(*) FROM pragma_foreign_key_check", [], |row| {
            row.get(0)
        })
        .expect("check");
    assert_eq!(broken, 0);
}

#[test]
fn a_message_that_is_not_text_leaves_the_others_in_the_search_index() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    damage(
        dir.path(),
        "UPDATE messages SET payload = CAST(x'ff' AS TEXT) WHERE id = 'm2'; DROP TABLE message_search_data",
    );

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(store.search_chats("important").len(), 1);
}

#[test]
fn a_message_whose_text_is_cut_loose_costs_only_itself() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    damage(
        dir.path(),
        "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 9)
         INSERT INTO messages (id, chat_id, position, role, payload)
           SELECT 'long-' || i, 'keep', 1000 + i, 'user', json_object('id', 'long-' || i, 'role', 'user', 'content', replace(hex(zeroblob(20000)), '0', char(96 + i))) FROM n;
         PRAGMA wal_checkpoint(TRUNCATE);",
    );
    let file = dir.path().join("draggy.db");
    let mut bytes = fs::read(&file).expect("read file");
    let size = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
    // A page the fifth message goes on in starts with the number of the next one.
    let page = bytes
        .chunks(size)
        .position(|page| page[..4] != [0; 4] && page[4..].iter().all(|byte| *byte == b'e'))
        .expect("a page of the fifth message");
    bytes[page * size..page * size + 4].fill(0x7E);
    fs::write(&file, bytes).expect("scribble the page number");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    let chat = store.load_chat("keep").expect("load").expect("the chat");
    let left: Vec<String> = chat
        .messages
        .unwrap_or_default()
        .into_iter()
        .map(|message| message.id)
        .filter(|id| id.starts_with("long-"))
        .collect();
    let want: Vec<String> = (1..10)
        .filter(|i| *i != 5)
        .map(|i| format!("long-{i}"))
        .collect();
    assert_eq!(left, want);
}

#[test]
fn a_damaged_byte_hides_no_chat_and_a_save_keeps_what_is_left() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = filled(dir.path());
    let chats = store.load_chats().expect("load").len();
    damage(
        dir.path(),
        r#"UPDATE chats SET title = CAST(x'4869ff' AS TEXT) WHERE id = 'keep';
         INSERT INTO messages (id, chat_id, position, role, payload) VALUES
           ('byte', 'keep', 1001, 'user', CAST(CAST('{"id":"byte","role":"user","content":"one ' AS BLOB) || x'ff' || CAST(' two"}' AS BLOB) AS TEXT)),
           ('control', 'keep', 1002, 'user', '{"id":"control","role":"user","content":"one ' || char(1) || ' two"}'),
           ('broken', 'keep', 1003, 'assistant', '{"id":"broken","role":"assistant,"content":"words"}');"#,
    );

    let loaded = store.load_chats().expect("load");
    assert_eq!(loaded.len(), chats);
    assert_eq!(store.load_chat_summaries().expect("load").len(), chats);
    let shown = |chat: &Chat| -> Vec<(String, String, String)> {
        let messages = chat.messages.as_deref().unwrap_or_default();
        messages[messages.len() - 3..]
            .iter()
            .map(|message| {
                let text = |value: &serde_json::Value| value.as_str().unwrap_or("").to_owned();
                (
                    message.id.clone(),
                    text(&message.role),
                    text(&message.fields["content"]),
                )
            })
            .collect()
    };
    let chat = store.load_chat("keep").expect("load").expect("the chat");
    assert_eq!(chat.title, "Hi\u{FFFD}");
    let want = [
        ("byte", "user", "one \u{FFFD} two"),
        ("control", "user", "one \u{FFFD} two"),
        (
            "broken",
            "assistant",
            r#"{"id":"broken","role":"assistant,"content":"words"}"#,
        ),
    ]
    .map(|(id, role, text)| (id.to_owned(), role.to_owned(), text.to_owned()));
    assert_eq!(shown(&chat), want);

    store.save_chat(&chat).expect("save");
    let again = store.load_chat("keep").expect("load").expect("the chat");
    assert_eq!(shown(&again), want);
}

#[test]
fn a_value_of_another_type_or_a_damaged_project_hides_nothing_else() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = filled(dir.path());
    let project = |id: &str| Workspace {
        id: id.to_owned(),
        name: id.to_owned(),
        kind: WorkspaceKind::Project,
        root_path: Some(format!("/p/{id}")),
        permission_mode: "auto".to_owned(),
        ..Workspace::default()
    };
    store.save_workspace(&project("one")).expect("save");
    store.save_workspace(&project("two")).expect("save");
    let (chats, projects) = (
        store.load_chats().expect("load").len(),
        store.list_workspaces().expect("list").len(),
    );
    damage(
        dir.path(),
        r#"UPDATE chats SET title = x'4869ff', updated_at = 'soon', pinned = 'yes', is_out_of_context = x'01' WHERE id = 'keep';
         INSERT INTO messages (id, chat_id, position, role, payload) VALUES
           ('broken', 'keep', 1003, 'assistant', x'7b22ff');
         UPDATE workspaces SET name = CAST(x'6fff' AS TEXT), root_path = CAST(x'2fff' AS TEXT), permission_mode = CAST(x'6175ff6f' AS TEXT),
           settings = CAST(x'7bff' AS TEXT), created_at = 'then', kind = x'70ff' WHERE id = 'one';"#,
    );

    assert_eq!(store.load_chats().expect("load").len(), chats);
    assert_eq!(store.load_chat_summaries().expect("load").len(), chats);
    let chat = store.load_chat("keep").expect("load").expect("the chat");
    assert_eq!((chat.title.as_str(), chat.updated_at), ("Hi\u{FFFD}", 0.0));

    let listed = store.list_workspaces().expect("list");
    assert_eq!(listed.len(), projects);
    let one = listed.iter().find(|one| one.id == "one").expect("damaged");
    assert_eq!(
        (one.name.as_str(), one.permission_mode.as_str()),
        ("o\u{FFFD}", "ask")
    );
    assert_eq!(one.kind, WorkspaceKind::Project);
    let two = listed.iter().find(|one| one.id == "two").expect("whole");
    assert_eq!(two.root_path.as_deref(), Some("/p/two"));

    let exported = store
        .session_json("keep")
        .expect("export")
        .expect("the chat");
    assert!(exported.contains(r#""id":"broken""#), "{exported}");
}

/// The chats whose message a search for its text finds.
fn found(store: &Storage) -> Vec<String> {
    store
        .search_chats("important")
        .into_iter()
        .map(|hit| hit.chat_id)
        .collect()
}

#[test]
fn a_healthy_database_is_never_set_aside() {
    // An index without a single term, and table names that need quoting or look like a number.
    let states = [
        ("nothing saved yet", ""),
        (
            "a message without a word",
            "INSERT INTO message_search VALUES ('keep', 'm9', '!!! ...')",
        ),
        (
            "everything deleted",
            "DELETE FROM message_search; DELETE FROM messages; DELETE FROM chats",
        ),
        (
            "odd table names",
            "CREATE TABLE \"odd \"\"name'); --\" (value TEXT); CREATE TABLE \"12\" (value TEXT)",
        ),
    ];
    for (state, sql) in states {
        let dir = tempfile::tempdir().expect("temp dir");
        if state == "nothing saved yet" || state == "a message without a word" {
            drop(Storage::open(dir.path()).expect("open"));
        } else {
            drop(filled(dir.path()));
        }
        damage(dir.path(), sql);

        let store = Storage::open(dir.path()).expect("reopen");

        assert_eq!(store.set_aside(), None, "{state}");
        store.save_chat(&chat("later")).expect("a later save");
        assert!(found(&store).contains(&"later".to_owned()), "{state}");
    }
}

#[test]
fn an_unreadable_page_of_any_table_is_found() {
    let dir = tempfile::tempdir().expect("temp dir");
    for table in [
        "chats",
        "messages",
        "workspaces",
        "checkpoints",
        "metrics",
        "message_search_data",
        "message_search_idx",
        "message_search_content",
        "message_search_docsize",
    ] {
        let folder = dir.path().join(table);
        drop(filled(&folder));
        make_unreadable(&folder, table);

        let store = Storage::open(&folder).expect("open rebuilds");

        assert_eq!(quarantined(&folder).len(), 1, "{table}");
        store.save_chat(&chat("later")).expect("a later save");
    }
}

#[test]
fn a_search_index_that_would_fail_later_saves_is_rebuilt() {
    let dir = tempfile::tempdir().expect("temp dir");
    // Every page here is sound, so only reading the index itself shows the damage.
    let broken = [
        ("no entries", "DROP TABLE message_search_data"),
        ("no term lookup", "DROP TABLE message_search_idx"),
        ("no text", "DROP TABLE message_search_content"),
        ("no lengths", "DROP TABLE message_search_docsize"),
        ("no totals", "DELETE FROM message_search_data WHERE id = 1"),
        (
            "no structure",
            "DELETE FROM message_search_data WHERE id = 10",
        ),
        (
            "scrambled entries",
            "UPDATE message_search_data SET block = zeroblob(length(block)) WHERE id > 10",
        ),
    ];
    for (state, sql) in broken {
        let folder = dir.path().join(state);
        drop(filled(&folder));
        damage(&folder, sql);

        let store = Storage::open(&folder).expect("open rebuilds");

        assert_eq!(quarantined(&folder).len(), 1, "{state}");
        assert_eq!(found(&store), ["keep"], "{state}");
        store.save_chat(&chat("later")).expect("a later save");
    }
}

#[test]
fn damaged_free_pages_are_found() {
    let dir = tempfile::tempdir().expect("temp dir");
    drop(filled(dir.path()));
    damage(
        dir.path(),
        "CREATE TABLE gone (value BLOB); INSERT INTO gone VALUES (zeroblob(100000));
         DROP TABLE gone; PRAGMA wal_checkpoint(TRUNCATE)",
    );
    let file = dir.path().join("draggy.db");
    let mut bytes = fs::read(&file).expect("read file");
    // The header names the first free page at byte 32. No table has that page, so none of their checks read it.
    let first_free = u32::from_be_bytes(bytes[32..36].try_into().expect("four bytes"));
    assert!(first_free > 0, "the file has free pages");
    let page = usize::from(u16::from_be_bytes([bytes[16], bytes[17]]));
    let start = (first_free as usize - 1) * page;
    bytes[start..start + 100].fill(0xEE);
    fs::write(&file, bytes).expect("scribble the free page");

    let store = Storage::open(dir.path()).expect("open rebuilds");

    assert_eq!(quarantined(dir.path()).len(), 1);
    assert_eq!(store.load_chats().expect("chats load").len(), 1);
}

#[test]
fn a_cut_or_overwritten_file_is_set_aside() {
    let dir = tempfile::tempdir().expect("temp dir");
    for state in ["header", "cut in half", "cut inside the header"] {
        let folder = dir.path().join(state);
        drop(filled(&folder));
        let file = folder.join("draggy.db");
        let mut bytes = fs::read(&file).expect("read file");
        match state {
            "header" => bytes[..100].fill(0xEE),
            "cut in half" => bytes.truncate(bytes.len() / 2),
            _ => bytes.truncate(60),
        }
        fs::write(&file, bytes).expect("spoil the file");

        let store = Storage::open(&folder).expect("open rebuilds");

        assert_eq!(quarantined(&folder).len(), 1, "{state}");
        store.save_chat(&chat("later")).expect("a later save");
    }
}

#[test]
fn a_missing_table_is_made_again_without_a_rebuild() {
    let dir = tempfile::tempdir().expect("temp dir");
    for table in ["metrics", "message_search"] {
        let folder = dir.path().join(table);
        drop(filled(&folder));
        damage(&folder, &format!("DROP TABLE {table}"));

        let store = Storage::open(&folder).expect("reopen");

        assert_eq!(store.set_aside(), None, "{table}");
        store.save_chat(&chat("later")).expect("a later save");
    }
}
