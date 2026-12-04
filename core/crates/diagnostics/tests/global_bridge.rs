//! Its own test binary: the bridge is installed as the process-wide subscriber, which would reach every other test.

use std::sync::{Arc, mpsc};
use std::time::Duration;

use draggy_diagnostics::{Config, Diagnostics, Level, SystemClock, TracingBridge};

#[test]
fn a_failed_log_write_does_not_hang_the_writer_once_the_bridge_is_global() {
    let dir = tempfile::tempdir().expect("temp dir");
    let config = Config {
        app_level: Level::Info,
        debug_level: Level::Debug,
        scopes: Vec::new(),
        session_id: "test".into(),
        pid: 1,
        max_bytes: 300,
    };
    let diagnostics = Arc::new(Diagnostics::open(
        dir.path(),
        config,
        Arc::new(SystemClock::default()),
    ));
    // A folder where the oldest archive goes makes the next rotation of app.log fail, on every platform.
    std::fs::create_dir_all(dir.path().join("app.log.3").join("busy")).expect("blocker");
    assert!(TracingBridge::new(Arc::clone(&diagnostics)).install());

    let (done, finished) = mpsc::channel();
    let writer = Arc::clone(&diagnostics);
    std::thread::spawn(move || {
        writer.warn("test", &"x".repeat(400), None);
        let _ = done.send(());
    });
    assert!(
        finished.recv_timeout(Duration::from_secs(5)).is_ok(),
        "the writer hung or panicked on its own write-failure warning"
    );
}
