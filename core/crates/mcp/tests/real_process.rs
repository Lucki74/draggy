//! A crash and a stopped call against a real child process, which the scripted doubles only imitate.
#![cfg(unix)]

mod client_support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use client_support::{Fake, FakeHttp, FakeProvisioner, Recorder, ports};
use draggy_mcp::child_process::StdioLauncher;
use draggy_mcp::definition::ServerConfig;
use draggy_mcp::server::{CallOptions, Servers};
use serde_json::{Map, json};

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
    let mut servers = Servers::new(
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
