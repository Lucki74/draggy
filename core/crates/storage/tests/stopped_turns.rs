//! A turn the user stopped is kept: it spent money, so the budget counts it, but it measured no speed. A request beside a
//! reply, such as the one for a chat's name, spent money too and is no reply at all.

use std::fs;
use std::path::Path;

use draggy_storage::{MetricInput, Storage};
use draggy_testkit::fixtures_root;
use rusqlite::Connection;
use serde_json::json;

/// 2026-07-15 12:00 UTC: far from midnight in every time zone the test might run in.
const NOON: f64 = 1_784_116_800_000.0;

fn flag_columns(db: &Path) -> usize {
    let conn = Connection::open(db).expect("raw open");
    let mut statement = conn
        .prepare("PRAGMA table_info(metrics)")
        .expect("table info");
    statement
        .query_map([], |row| row.get::<_, String>(1))
        .expect("columns")
        .filter(|name| matches!(name.as_deref(), Ok("aborted" | "background")))
        .count()
}

fn finished_rows(db: &Path) -> (i64, i64) {
    let conn = Connection::open(db).expect("raw open");
    conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(aborted = 0), 0) FROM metrics",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )
    .expect("counts")
}

#[test]
fn an_older_database_gains_the_column_keeps_its_rows_as_finished_and_reopens_unchanged() {
    let work = tempfile::tempdir().expect("temp dir");
    let db = work.path().join("draggy.db");
    fs::copy(fixtures_root().join("storage").join("electron-2.0.db"), &db)
        .expect("copy the fixture");
    let before: i64 = Connection::open(&db)
        .expect("raw open")
        .query_row("SELECT COUNT(*) FROM metrics", [], |row| row.get(0))
        .expect("count");
    assert!(before > 0, "the fixture holds a turn to carry over");
    assert_eq!(flag_columns(&db), 0);

    for _ in 0..2 {
        let store = Storage::open(work.path()).expect("the store opens");
        let rows = store.list_metrics(0.0).expect("rows");
        assert_eq!(rows.len() as i64, before);
        assert!(rows.iter().all(|row| !row.aborted && !row.background));
        drop(store);
        assert_eq!(flag_columns(&db), 2);
        assert_eq!(finished_rows(&db), (before, before));
    }
}

fn turn(aborted: bool, cost: i64, written: f64, writing_ms: f64, first_ms: f64) -> MetricInput {
    serde_json::from_value(json!({
        "recordedAt": NOON,
        "chatId": "c1",
        "model": "@openai/gpt-4o",
        "promptTokens": 1000,
        "responseTokens": written,
        "responseMs": writing_ms,
        "firstTokenMs": first_ms,
        "loops": 2,
        "providerId": "openai",
        "kind": "billed",
        "costMicros": cost,
        "costSource": "table",
        "aborted": aborted,
    }))
    .expect("a row the window sends")
}

#[test]
fn a_stopped_turn_counts_toward_spend_but_not_toward_speed() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Storage::open(dir.path()).expect("the store opens");
    store
        .record_metric(&turn(false, 10_000, 100.0, 2000.0, 400.0))
        .expect("recorded");
    store
        .record_metric(&turn(true, 4_000, 50.0, 9000.0, 5000.0))
        .expect("recorded");

    let rows = store.list_metrics(0.0).expect("rows");
    assert_eq!(rows.iter().filter(|row| row.aborted).count(), 1);
    assert_eq!(
        rows.iter().filter_map(|row| row.cost_micros).sum::<i64>(),
        14_000
    );
    let listed = serde_json::to_value(&rows).expect("json");
    let flags: Vec<_> = listed
        .as_array()
        .expect("a list")
        .iter()
        .map(|row| row.get("aborted").cloned())
        .collect();
    assert!(flags.contains(&Some(json!(true))));
    assert!(
        flags.contains(&None),
        "a finished turn reads back as before"
    );

    let summary = store
        .summarize_metrics(NOON - 1.0, NOON + 1.0)
        .expect("summary");
    assert_eq!(summary.groups.len(), 1);
    let group = &summary.groups[0];
    assert_eq!(group.replies, 2);
    assert_eq!(group.cost_micros, Some(14_000));
    assert_eq!(group.response_tokens, 150.0);
    assert_eq!(group.timed_replies, 1);
    assert_eq!(group.timed_tokens, 100.0);
    assert_eq!(group.response_ms, 2000.0);
    assert_eq!(group.first_token_ms, 400.0);
    assert_eq!(group.first_token_count, 1);
}

#[test]
fn a_request_beside_a_reply_counts_toward_spend_but_is_no_reply() {
    let dir = tempfile::tempdir().expect("temp dir");
    let store = Storage::open(dir.path()).expect("the store opens");
    store
        .record_metric(&turn(false, 10_000, 100.0, 2000.0, 400.0))
        .expect("recorded");
    let mut name = turn(false, 40, 6.0, 90.0, 80.0);
    name.background = true;
    store.record_metric(&name).expect("recorded");

    let rows = store.list_metrics(0.0).expect("rows");
    assert_eq!(rows.iter().filter(|row| row.background).count(), 1);

    let summary = store
        .summarize_metrics(NOON - 1.0, NOON + 1.0)
        .expect("summary");
    let group = &summary.groups[0];
    assert_eq!(group.replies, 1);
    assert_eq!(group.cost_micros, Some(10_040));
    assert_eq!(group.response_tokens, 106.0);
    assert_eq!(group.timed_replies, 1);
    assert_eq!(group.timed_tokens, 100.0);
    assert_eq!(group.response_ms, 2000.0);
    assert_eq!(group.first_token_count, 1);
}
