//! What a program that only reads the app's database is told: nothing saved, or that it cannot be read.

use std::fs;
use std::time::Duration;

use draggy_storage::{Storage, read_projects, try_read_value};
use rusqlite::Connection;

#[test]
fn a_missing_database_table_or_key_holds_nothing() {
    let work = tempfile::tempdir().expect("temp dir");
    let data = work.path();
    let nothing = || {
        assert_eq!(
            try_read_value(data, "draggy_settings").expect("value"),
            None
        );
        assert!(read_projects(data).expect("projects").is_empty());
    };
    nothing();
    assert!(!data.join("draggy.db").exists(), "reading made a database");
    fs::write(data.join("draggy.db"), "").expect("empty file");
    nothing();
    drop(Storage::open(data).expect("storage"));
    nothing();
}

#[test]
fn a_database_that_cannot_be_read_is_an_error() {
    let work = tempfile::tempdir().expect("temp dir");
    let data = work.path();
    fs::write(data.join("draggy.db"), "not a database ".repeat(400)).expect("damaged file");
    assert!(try_read_value(data, "draggy_settings").is_err());
    assert!(read_projects(data).is_err());
}

#[test]
fn a_database_another_program_holds_for_a_moment_is_waited_for() {
    let work = tempfile::tempdir().expect("temp dir");
    let data = work.path();
    let holder = Connection::open(data.join("draggy.db")).expect("open");
    holder
        .execute_batch(
            "CREATE TABLE kv (key TEXT PRIMARY KEY, value TEXT); INSERT INTO kv VALUES ('draggy_settings', '{}'); BEGIN EXCLUSIVE;",
        )
        .expect("lock");
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        holder.execute_batch("COMMIT").expect("release");
    });
    let read = try_read_value(data, "draggy_settings").expect("value");
    assert_eq!(read.as_deref(), Some("{}"));
    release.join().expect("holder");
}
