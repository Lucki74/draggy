//! Damaged databases: what is kept aside, what is rescued, and what the store promises to its callers.

use std::fs;
use std::path::Path;

use draggy_storage::{Chat, CheckpointInput, SCHEMA_VERSION, Storage, StorageError};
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
fn a_database_another_writer_holds_during_an_upgrade_is_left_in_place() {
    let dir = tempfile::tempdir().expect("temp dir");
    saved_with_old_columns(dir.path());
    let holder = rusqlite::Connection::open(dir.path().join("draggy.db")).expect("holder");
    holder
        .execute_batch("BEGIN IMMEDIATE; UPDATE kv SET value = value WHERE key = 'schema_version'")
        .expect("hold the write lock");

    let refused = Storage::open(dir.path())
        .err()
        .expect("the locked open is refused");

    assert!(!refused.is_damage(), "a lock is not damage: {refused}");
    assert!(quarantined(dir.path()).is_empty(), "nothing set aside");
    holder
        .execute_batch("COMMIT")
        .expect("the holder still commits");
    let store = Storage::open(dir.path()).expect("opens once the lock is gone");
    assert_eq!(store.load_chats().expect("chats load").len(), 1);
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
