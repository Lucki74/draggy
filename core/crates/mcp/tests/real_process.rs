//! A crash and a stopped call against a real child process, which the scripted doubles only imitate.
#![cfg(unix)]

mod client_support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use client_support::{Fake, FakeHttp, FakeProvisioner, Recorder, ports};
use draggy_mcp::child_process::StdioLauncher;
use draggy_mcp::definition::ServerConfig;
use draggy_mcp::net::MAX_ANSWER_BYTES;
use draggy_mcp::server::{CallOptions, Servers};
use serde_json::{Map, Value, json};

/// Answers the handshake, writes down every call and cancellation, crashes on `crash` and stays silent on `hang`.
const SERVER: &str = r#"
while read -r line; do
  id=${line#*\"id\":}; id=${id%%,*}
  answer() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$1"; }
  case "$line" in
    *'"method":"initialize"'*) answer '{"capabilities":{}}' ;;
    *tools/list*) answer '{"tools":[{"name":"crash"},{"name":"hang"},{"name":"work"}]}' ;;
    *'"name":"crash"'*) echo crash >> "$SEEN"; exit 7 ;;
    *'"name":"hang"'*) echo hang >> "$SEEN" ;;
    *notifications/cancelled*) echo "${line#*params}" >> "$SEEN" ;;
    *'"name":"work"'*) echo work >> "$SEEN"; answer '{"content":[{"type":"text","text":"done"}]}' ;;
  esac
done
"#;

#[tokio::test]
async fn a_real_server_survives_a_crash_and_a_stopped_call() {
    let seen = std::env::temp_dir().join(format!("draggy-mcp-seen-{}", std::process::id()));
    let _ = std::fs::remove_file(&seen);
    let servers = Servers::new(
        FakeHttp {
            fake: Fake::default(),
        },
        StdioLauncher::new(PathBuf::new()),
        Arc::new(Recorder::default()),
        ports(FakeProvisioner::new(false, false, &[])),
    );
    let config = ServerConfig {
        command: Some("/bin/sh".to_owned()),
        args: Some(vec!["-c".to_owned(), SERVER.to_owned()]),
        env: Map::from_iter([("SEEN".to_owned(), json!(seen.display().to_string()))]),
        ..ServerConfig::default()
    };
    let options = CallOptions::default();
    let state = servers.start("shell", &config).await;
    assert_eq!(state.status, "ready", "{state:?}");

    let crashed = servers
        .call_tool("shell", "crash", json!({}), &options)
        .await;
    assert_eq!(
        crashed.error.as_deref(),
        Some("The shell server stopped (exit code 7).")
    );
    let worked = servers
        .call_tool("shell", "work", json!({}), &options)
        .await;
    assert_eq!(worked.text.as_deref(), Some("done"), "{worked:?}");

    let hung = servers.call_tool("shell", "hang", json!({}), &options);
    assert!(
        tokio::time::timeout(Duration::from_millis(300), hung)
            .await
            .is_err()
    );
    let worked = servers
        .call_tool("shell", "work", json!({}), &options)
        .await;
    assert_eq!(worked.text.as_deref(), Some("done"), "{worked:?}");
    servers.stop_all().await;

    let log = std::fs::read_to_string(&seen).unwrap_or_default();
    let _ = std::fs::remove_file(&seen);
    assert_eq!(
        log.lines().collect::<Vec<_>>(),
        ["crash", "work", "hang", "\":{\"requestId\":4}}", "work"]
    );
}

/// Answers `large` with as many bytes of text as `$SIZE` says.
const LARGE_ANSWERS: &str = r#"
while read -r line; do
  id=${line#*\"id\":}; id=${id%%,*}
  answer() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$1"; }
  case "$line" in
    *'"method":"initialize"'*) answer '{"capabilities":{}}' ;;
    *tools/list*) answer '{"tools":[{"name":"large"},{"name":"small"}]}' ;;
    *'"name":"small"'*) answer '{"content":[{"type":"text","text":"done"}]}' ;;
    *'"name":"large"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"' "$id"
      head -c "$SIZE" /dev/zero | tr '\0' a
      printf '"}]}}\n' ;;
  esac
done
"#;

#[tokio::test]
async fn an_answer_over_the_limit_fails_the_call_and_the_server_goes_on() {
    // The rest of the message takes about 80 bytes.
    for (size, fits) in [(MAX_ANSWER_BYTES - 200, true), (MAX_ANSWER_BYTES, false)] {
        let servers = Servers::new(
            FakeHttp {
                fake: Fake::default(),
            },
            StdioLauncher::new(PathBuf::new()),
            Arc::new(Recorder::default()),
            ports(FakeProvisioner::new(false, false, &[])),
        );
        let config = ServerConfig {
            command: Some("/bin/sh".to_owned()),
            args: Some(vec!["-c".to_owned(), LARGE_ANSWERS.to_owned()]),
            env: Map::from_iter([("SIZE".to_owned(), json!(size.to_string()))]),
            ..ServerConfig::default()
        };
        let options = CallOptions::default();
        servers.start("shell", &config).await;

        let large = servers
            .call_tool("shell", "large", json!({}), &options)
            .await;
        if fits {
            assert_eq!(large.text.map(|text| text.len()), Some(size));
        } else {
            assert_eq!(
                large.error.as_deref(),
                Some(
                    "The shell server's answer is larger than 32 MB, the most Draggy reads from one answer."
                )
            );
        }
        let small = servers
            .call_tool("shell", "small", json!({}), &options)
            .await;
        assert_eq!(small.text.as_deref(), Some("done"), "{small:?}");
        servers.stop_all().await;
    }
}

/// Before it answers `ask`, it pings its client and asks it for something, both with ids of its own that Draggy uses as
/// well, and writes down what comes back.
const ASKING: &str = r#"
while read -r line; do
  id=${line#*\"id\":}; id=${id%%,*}
  answer() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$1"; }
  case "$line" in
    *'"method":"initialize"'*) answer '{"capabilities":{}}' ;;
    *tools/list*) answer '{"tools":[{"name":"ask"}]}' ;;
    *'"name":"ask"'*)
      printf '{"jsonrpc":"2.0","id":%s,"method":"ping"}\n' "$id"
      read -r ping; echo "$ping" >> "$SEEN"
      printf '{"jsonrpc":"2.0","id":"s-2","method":"sampling/createMessage","params":{}}\n'
      read -r refusal; echo "$refusal" >> "$SEEN"
      answer '{"content":[{"type":"text","text":"done"}]}' ;;
  esac
done
"#;

#[tokio::test]
async fn a_server_that_asks_its_client_gets_an_answer() {
    let seen = std::env::temp_dir().join(format!("draggy-mcp-asked-{}", std::process::id()));
    let _ = std::fs::remove_file(&seen);
    let servers = Servers::new(
        FakeHttp {
            fake: Fake::default(),
        },
        StdioLauncher::new(PathBuf::new()),
        Arc::new(Recorder::default()),
        ports(FakeProvisioner::new(false, false, &[])),
    );
    let config = ServerConfig {
        command: Some("/bin/sh".to_owned()),
        args: Some(vec!["-c".to_owned(), ASKING.to_owned()]),
        env: Map::from_iter([("SEEN".to_owned(), json!(seen.display().to_string()))]),
        ..ServerConfig::default()
    };
    servers.start("shell", &config).await;

    let options = CallOptions::default();
    let call = servers.call_tool("shell", "ask", json!({}), &options);
    let called = tokio::time::timeout(Duration::from_secs(10), call).await;
    servers.stop_all().await;

    let log = std::fs::read_to_string(&seen).unwrap_or_default();
    let _ = std::fs::remove_file(&seen);
    let called = called.unwrap_or_else(|_| panic!("the server got no answer: {log}"));
    assert_eq!(called.text.as_deref(), Some("done"), "{called:?}");
    let answers: Vec<Value> = log
        .lines()
        .filter_map(|line| serde_json::from_str(line).ok())
        .collect();
    assert_eq!(answers.len(), 2, "{log}");
    assert_eq!(answers[0]["result"], json!({}));
    assert_eq!(answers[1]["id"], json!("s-2"));
    assert_eq!(answers[1]["error"]["code"], json!(-32601));
}
