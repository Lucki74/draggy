//! Its own test binary: the bridge is installed as the process-wide subscriber, as the app and the CLI install it.

use std::sync::{Arc, LazyLock};

use draggy_diagnostics::{Config, Diagnostics, Level, LogFile, SystemClock, TracingBridge};

struct Log {
    _dir: tempfile::TempDir,
    diagnostics: Arc<Diagnostics>,
}

static LOG: LazyLock<Log> = LazyLock::new(|| {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = Config {
        app_level: Level::Info,
        debug_level: Level::Debug,
        scopes: Vec::new(),
        session_id: "test".into(),
        pid: 1,
        max_bytes: draggy_diagnostics::DEFAULT_MAX_BYTES,
    };
    let diagnostics = Arc::new(Diagnostics::open(
        dir.path(),
        config,
        Arc::new(SystemClock::default()),
    ));
    assert!(TracingBridge::new(Arc::clone(&diagnostics)).install());
    Log {
        _dir: dir,
        diagnostics,
    }
});

fn app_log() -> String {
    LOG.diagnostics.read_tail(LogFile::App, None)
}

fn debug_log() -> String {
    LOG.diagnostics.read_tail(LogFile::Debug, None)
}

#[test]
fn the_engine_install_and_other_crates_warnings_reach_app_log_under_their_targets() {
    LazyLock::force(&LOG);
    tracing::info!(target: "engine.binary", asset = "llama-b1-bin.zip", "checksum verified");
    tracing::info!(target: "engine.update", tag = "b2", "engine staged for the next launch");
    tracing::warn!(target: "storage.open", "could not read the schema version");

    let app = app_log();
    assert!(app.contains("[engine.binary] checksum verified"), "{app}");
    assert!(app.contains("llama-b1-bin.zip"), "{app}");
    assert!(
        app.contains("[engine.update] engine staged for the next launch"),
        "{app}"
    );
    assert!(
        app.contains("[storage.open] could not read the schema version"),
        "{app}"
    );
}

#[test]
fn info_lines_from_other_targets_stay_out() {
    LazyLock::force(&LOG);
    tracing::info!(target: "engine.llama", "outside-info llama-server ready");
    tracing::info!(target: "net.api", "outside-info request served");

    let debug = debug_log();
    assert!(!debug.contains("outside-info"), "{debug}");
}

#[test]
fn debug_lines_stay_out_even_from_a_kept_target() {
    LazyLock::force(&LOG);
    tracing::debug!(target: "engine.binary", "debug-line download progress");

    let debug = debug_log();
    assert!(!debug.contains("debug-line"), "{debug}");
}

#[test]
fn a_second_install_is_refused_and_lines_are_written_once() {
    LazyLock::force(&LOG);
    assert!(!TracingBridge::new(Arc::clone(&LOG.diagnostics)).install());
    tracing::warn!(target: "tools.spawn", "twice-check process spawn failed");

    let app = app_log();
    assert_eq!(app.matches("twice-check").count(), 1, "{app}");
}
