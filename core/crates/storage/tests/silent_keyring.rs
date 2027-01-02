//! The desktop's keyring when there is none or when it does not answer: an error in seconds, and never "no entry".
#![cfg(target_os = "linux")]

use std::os::unix::net::UnixListener;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use draggy_storage::secrets::KeyringError;
use draggy_storage::secrets::keyring::{Ask, Keyring, system_keyring};

const CHILD: &str = "DRAGGY_TEST_ASK_KEYRING";

/// Runs only as the child of the tests below, since the bus's address comes from the environment.
#[test]
fn a_process_that_asks_the_keyring() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    let keyring = system_keyring(Ask::Never);
    for answer in [
        keyring.read("0123456789abcdef").map(drop),
        keyring.write("0123456789abcdef", b"secret"),
    ] {
        assert!(
            matches!(answer, Err(KeyringError::Unreachable(_))),
            "{answer:?}"
        );
    }
}

/// Asks twice, once to read and once to write, over the bus at `socket`.
fn ask_over(socket: &Path) -> Duration {
    let started = Instant::now();
    let output = Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "a_process_that_asks_the_keyring"])
        .env(CHILD, "1")
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:path={}", socket.display()),
        )
        .output()
        .expect("child");
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{text}");
    assert!(text.contains("1 passed"), "{text}");
    started.elapsed()
}

#[test]
fn without_a_bus_the_keyring_is_unreachable() {
    let dir = tempfile::tempdir().expect("tempdir");
    ask_over(&dir.path().join("no-bus"));
}

#[test]
fn a_bus_that_never_answers_is_given_up_after_seconds() {
    let dir = tempfile::tempdir().expect("tempdir");
    let socket = dir.path().join("bus");
    // It takes connections and says nothing.
    let _listener = UnixListener::bind(&socket).expect("listener");

    let took = ask_over(&socket);

    assert!(took >= Duration::from_secs(9), "gave up early: {took:?}");
    assert!(took < Duration::from_secs(30), "waited {took:?}");
}
