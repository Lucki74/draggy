use super::{LevelChange, Scopes, duration_of, recent_line};
use crate::config::Level;
use serde_json::{Value, json};

#[test]
fn duration_rounds_to_a_tenth_and_prefers_dur_ms() {
    assert_eq!(duration_of(&json!({"durMs": 412.34})), Some(412.3));
    assert_eq!(duration_of(&json!({"durationMs": 7})), Some(7.0));
    assert_eq!(duration_of(&json!({"durMs": "9", "durationMs": 7})), None);
}

#[test]
fn recent_lines_cut_long_messages() {
    let long = "m".repeat(130);
    let line = recent_line(
        "2026-01-01T10:20:30.456Z",
        Level::Info,
        "engine",
        Some("t1"),
        &long,
    );
    assert_eq!(
        line,
        format!("10:20:30.456 INFO engine [t1] {}...", "m".repeat(120))
    );
}

struct FixedClock;

impl crate::clock::Clock for FixedClock {
    fn unix_ms(&self) -> i64 {
        1_767_225_600_123
    }

    fn mono_ms(&self) -> f64 {
        0.0
    }
}

#[test]
fn dump_recent_lists_the_last_lines_and_leaves_itself_out() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = crate::config::Config::from_env(|_| None, "a1b2c3d4", 4242, true, None);
    let diagnostics = super::Diagnostics::open(dir.path(), config, std::sync::Arc::new(FixedClock));
    diagnostics.info("engine", "step one", Some(json!({"cid": "t1"})));
    diagnostics.warn("mcp", "step two", None);
    diagnostics.dump_recent("uncaughtException");

    let events = std::fs::read_to_string(dir.path().join("events.jsonl")).expect("events.jsonl");
    let dump: serde_json::Value =
        serde_json::from_str(events.lines().last().expect("a dump line")).expect("JSON");
    assert_eq!(dump["msg"], "recent events before failure");
    assert_eq!(dump["data"]["count"], 3);
    let recent = dump["data"]["recent"].as_array().expect("recent array");
    assert!(
        recent[0]
            .as_str()
            .unwrap_or_default()
            .ends_with("INFO boot session started")
    );
    assert!(
        recent[1]
            .as_str()
            .unwrap_or_default()
            .ends_with("INFO engine [t1] step one")
    );
    assert!(
        recent[2]
            .as_str()
            .unwrap_or_default()
            .ends_with("WARN mcp step two")
    );
}

#[test]
fn a_stream_chunk_is_recorded_by_length_and_its_text_never_reaches_disk() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = crate::config::Config::from_env(|_| None, "a1b2c3d4", 4242, true, None);
    let diagnostics = super::Diagnostics::open(dir.path(), config, std::sync::Arc::new(FixedClock));
    diagnostics.stream_chunk("llama", "chunk", Some("t1"), "secret chunk text".as_bytes());
    let debug = std::fs::read_to_string(dir.path().join("debug.log")).expect("debug.log");
    assert!(!debug.contains("secret chunk"));
    assert!(
        debug.ends_with(" DEBUG a1b2c3d4.2 [t1] [llama] chunk {\"bytes\":17,\"cid\":\"t1\"}\n"),
        "{debug}"
    );
}

#[test]
fn set_level_changes_the_app_level_and_an_unknown_name_returns_to_startup() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = crate::config::Config::from_env(
        |key| (key == "APP_LOG_LEVEL").then(|| "WARN".to_owned()),
        "s",
        1,
        true,
        None,
    );
    let diagnostics = super::Diagnostics::open(dir.path(), config, std::sync::Arc::new(FixedClock));
    diagnostics.set_level(LevelChange {
        level: Some("DEBUG"),
        scopes: Some(Scopes::Text("alpha")),
        ..LevelChange::default()
    });
    assert_eq!(diagnostics.level_state().level, Level::Debug);
    diagnostics.set_level(LevelChange {
        level: Some("nope"),
        ..LevelChange::default()
    });
    let state = diagnostics.level_state();
    assert_eq!(
        (state.level, state.scopes),
        (Level::Warn, vec!["alpha".to_owned()])
    );
}

#[test]
fn a_crash_logs_the_error_and_the_recent_lines() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = crate::config::Config::from_env(|_| None, "s", 1, true, None);
    let diagnostics = super::Diagnostics::open(dir.path(), config, std::sync::Arc::new(FixedClock));
    diagnostics.info("engine", "before", None);
    diagnostics.crash(
        "uncaughtException",
        &crate::ErrorInfo::new("TypeError", "boom"),
    );
    let app = std::fs::read_to_string(dir.path().join("app.log")).expect("app.log");
    assert!(
        app.contains("ERROR s.3 [system] [uncaughtException] \nTypeError: boom"),
        "{app}"
    );
    let events = std::fs::read_to_string(dir.path().join("events.jsonl")).expect("events.jsonl");
    let dump: Value = serde_json::from_str(events.lines().last().expect("dump")).expect("JSON");
    assert_eq!(dump["data"]["reason"], "uncaughtException");
}

#[test]
fn a_timer_warns_past_its_limit_and_reports_once() {
    struct Stepping(std::sync::Mutex<f64>);
    impl crate::clock::Clock for Stepping {
        fn unix_ms(&self) -> i64 {
            1_767_225_600_123
        }

        fn mono_ms(&self) -> f64 {
            let mut now = self
                .0
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            *now += 12.0;
            *now
        }
    }
    let dir = tempfile::tempdir().expect("temp dir");
    let config = crate::config::Config::from_env(|_| None, "s", 1, true, None);
    let diagnostics = super::Diagnostics::open(
        dir.path(),
        config,
        std::sync::Arc::new(Stepping(std::sync::Mutex::new(0.0))),
    );
    let options = super::TimeOptions {
        warn_ms: Some(5.0),
        ..super::TimeOptions::default()
    };
    let mut timer = diagnostics.time("engine.llama", "warm", None, options);
    timer.end(None);
    timer.end(None);
    let events = std::fs::read_to_string(dir.path().join("events.jsonl")).expect("events.jsonl");
    let timed: Vec<Value> = events
        .lines()
        .skip(1)
        .map(|line| serde_json::from_str(line).expect("JSON"))
        .collect();
    assert_eq!(timed.len(), 1, "a second end is ignored");
    assert_eq!(timed[0]["level"], "WARN");
    assert_eq!(timed[0]["msg"], "warm slow");
}
