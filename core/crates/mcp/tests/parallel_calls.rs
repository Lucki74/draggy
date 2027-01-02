//! Calls that share one stdio server at the same time, against a real child process.
#![cfg(unix)]

mod client_support;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use client_support::{Fake, FakeHttp, FakeProvisioner, Recorder, ports};
use draggy_mcp::child_process::StdioLauncher;
use draggy_mcp::definition::ServerConfig;
use draggy_mcp::net::MAX_ANSWER_BYTES;
use draggy_mcp::server::{CallOptions, CallOutcome, Limits, Servers};
use serde_json::{Map, Value, json};
use tokio::task::{JoinHandle, JoinSet};

const PARALLEL_CALLS: usize = 16;

/// Far less than the call limit, and far more than a loaded machine needs to notice that a server is gone.
const PROMPTLY: Duration = Duration::from_secs(20);

/// Runs `wait` calls side by side and `queue` calls one by one. `hang` never answers, and neither does a second
/// `tools/list`, which `announce` asks for. `large` answers with more than is read, then answers the call `hold` left waiting.
const SERVER: &str = r#"
listed=
while read -r line; do
  id=${line#*\"id\":}; id=${id%%,*}
  seconds=${line#*\"seconds\":\"}; seconds=${seconds%%\"*}
  answer() { printf '{"jsonrpc":"2.0","id":%s,"result":%s}\n' "$id" "$1"; }
  say() { answer "{\"content\":[{\"type\":\"text\",\"text\":\"$1\"}]}"; }
  case "$line" in
    *'"method":"initialize"'*) answer '{"capabilities":{}}' ;;
    *tools/list*) echo list >> "$SEEN"; [ -n "$listed" ] || answer '{"tools":[{"name":"wait"}]}'; listed=1 ;;
    *notifications/cancelled*) echo cancelled >> "$SEEN" ;;
    *'"name":"wait"'*) (sleep "$seconds"; say "$seconds") & ;;
    *'"name":"queue"'*) sleep "$seconds"; say "$seconds" ;;
    *'"name":"hang"'*) echo hang >> "$SEEN" ;;
    *'"name":"hold"'*) held=$id; echo hold >> "$SEEN" ;;
    *'"name":"large"'*)
      printf '{"jsonrpc":"2.0","id":%s,"result":"' "$id"
      head -c "$SIZE" /dev/zero | tr '\0' a
      printf '"}\n'
      id=$held; say held ;;
    *'"name":"announce"'*) printf '{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}\n'; say announced ;;
    *'"name":"crash"'*) exit 7 ;;
    *'"name":"mute"'*) exec >&- ;;
  esac
done
"#;

type RealServers = Servers<FakeHttp, StdioLauncher>;

/// A running server and the file it writes down what it was asked in.
struct Running {
    servers: RealServers,
    config: ServerConfig,
    seen: PathBuf,
}

impl Running {
    async fn start(test: &str, limits: Limits) -> Self {
        let seen =
            std::env::temp_dir().join(format!("draggy-mcp-parallel-{test}-{}", std::process::id()));
        let _ = std::fs::remove_file(&seen);
        let config = ServerConfig {
            command: Some("/bin/sh".to_owned()),
            args: Some(vec!["-c".to_owned(), SERVER.to_owned()]),
            env: Map::from_iter([
                ("SEEN".to_owned(), json!(seen.display().to_string())),
                ("SIZE".to_owned(), json!(MAX_ANSWER_BYTES.to_string())),
            ]),
            ..ServerConfig::default()
        };
        let http = FakeHttp {
            fake: Fake::default(),
        };
        let servers = Servers::new(
            http,
            StdioLauncher::new(PathBuf::new()),
            Arc::new(Recorder::default()),
            ports(FakeProvisioner::new(false, false, &[])),
        )
        .with_limits(limits);
        let state = servers.start("shell", &config).await;
        assert_eq!(state.status, "ready", "{state:?}");
        Self {
            servers,
            config,
            seen,
        }
    }

    /// Sends a call on a task of its own, as each chat does.
    async fn call(&mut self, tool: &'static str, args: Value) -> JoinHandle<CallOutcome> {
        let options = CallOptions::default();
        let path = self.servers.call_path("shell", tool, &options).await;
        let link = path.unwrap_or_else(|refused| panic!("no path to the server: {refused:?}"));
        tokio::spawn(async move { link.call_tool(tool, args, &options).await })
    }

    async fn hang_all(&mut self) -> Vec<JoinHandle<CallOutcome>> {
        let mut calls = Vec::new();
        for _ in 0..PARALLEL_CALLS {
            calls.push(self.call("hang", json!({})).await);
        }
        self.saw("hang", PARALLEL_CALLS).await;
        calls
    }

    /// Waits until the server has written `entry` down `count` times.
    async fn saw(&self, entry: &str, count: usize) {
        let reached = async {
            loop {
                let text = std::fs::read_to_string(&self.seen).unwrap_or_default();
                if text.lines().filter(|line| *line == entry).count() >= count {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let waited = tokio::time::timeout(PROMPTLY, reached).await;
        waited.unwrap_or_else(|_| panic!("the server never saw {count} of {entry}"));
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.seen);
    }
}

fn seconds(text: &str) -> Value {
    json!({"seconds": text})
}

async fn outcome(call: JoinHandle<CallOutcome>) -> CallOutcome {
    tokio::time::timeout(PROMPTLY, call)
        .await
        .expect("the call ends promptly")
        .expect("the call does not panic")
}

async fn all_fail_with(calls: Vec<JoinHandle<CallOutcome>>, error: &str) {
    for call in calls {
        assert_eq!(outcome(call).await.error.as_deref(), Some(error));
    }
}

#[tokio::test]
async fn parallel_calls_overlap_and_each_gets_its_own_answer() {
    let mut running = Running::start("overlap", Limits::default()).await;
    let started = Instant::now();
    let mut calls = JoinSet::new();
    let mut in_a_row = Duration::ZERO;
    for index in 0..PARALLEL_CALLS {
        // The first call sent is the last one answered.
        let millis = 900 - 40 * index as u64;
        in_a_row += Duration::from_millis(millis);
        let wait = format!("0.{millis:03}");
        let call = running.call("wait", seconds(&wait)).await;
        calls.spawn(async move { (wait, outcome(call).await) });
    }

    let mut answered = Vec::new();
    while let Some(joined) = calls.join_next().await {
        let (wait, outcome) = joined.expect("the call does not panic");
        assert_eq!(outcome.text.as_deref(), Some(wait.as_str()));
        answered.push(wait);
    }

    assert_eq!(answered.len(), PARALLEL_CALLS);
    let place = |wait: &str| answered.iter().position(|answer| answer == wait);
    assert!(place("0.900") > place("0.300"), "{answered:?}");
    let took = started.elapsed();
    assert!(took < in_a_row / 3, "{took:?} of {in_a_row:?} in a row");
    running.servers.stop_all().await;
}

#[tokio::test]
async fn a_crash_ends_every_waiting_call_and_the_next_one_starts_the_server_again() {
    let mut running = Running::start("crash", Limits::default()).await;
    let mut calls = running.hang_all().await;
    calls.push(running.call("crash", json!({})).await);

    all_fail_with(calls, "The shell server stopped (exit code 7).").await;

    let next = running.call("wait", seconds("0")).await;
    assert_eq!(outcome(next).await.text.as_deref(), Some("0"));
    running.servers.stop_all().await;
}

#[tokio::test]
async fn a_server_that_closes_its_output_but_lives_on_ends_every_waiting_call() {
    let mut running = Running::start("mute", Limits::default()).await;
    let mut calls = running.hang_all().await;
    calls.push(running.call("mute", json!({})).await);

    for call in calls {
        let error = outcome(call).await.error.unwrap_or_default();
        assert!(error.starts_with("The shell server stopped"), "{error}");
    }

    let next = running.call("wait", seconds("0")).await;
    assert_eq!(outcome(next).await.text.as_deref(), Some("0"));
    running.servers.stop_all().await;
}

#[tokio::test]
async fn a_call_given_up_on_is_cancelled_alone() {
    let mut running = Running::start("cancel", Limits::default()).await;
    let given_up = running.call("hang", json!({})).await;
    let sibling = running.call("wait", seconds("0.5")).await;
    running.saw("hang", 1).await;

    given_up.abort();

    running.saw("cancelled", 1).await;
    assert_eq!(outcome(sibling).await.text.as_deref(), Some("0.5"));
    let next = running.call("wait", seconds("0")).await;
    assert_eq!(outcome(next).await.text.as_deref(), Some("0"));
    running.servers.stop_all().await;
}

#[tokio::test]
async fn an_answer_over_the_limit_fails_its_own_call_alone() {
    let mut running = Running::start("large", Limits::default()).await;
    let sibling = running.call("hold", json!({})).await;
    running.saw("hold", 1).await;

    let large = running.call("large", json!({})).await;

    let error = outcome(large).await.error.unwrap_or_default();
    assert!(error.contains("larger than 32 MB"), "{error}");
    assert_eq!(outcome(sibling).await.text.as_deref(), Some("held"));
    running.servers.stop_all().await;
}

#[tokio::test]
async fn a_restart_ends_every_waiting_call() {
    let mut running = Running::start("restart", Limits::default()).await;
    let calls = running.hang_all().await;

    let config = running.config.clone();
    let restarted = running.servers.restart("shell", &config);
    let state = tokio::time::timeout(PROMPTLY, restarted)
        .await
        .expect("a restart does not wait for the calls");

    assert_eq!(state.status, "ready", "{state:?}");
    all_fail_with(calls, "The shell server was stopped.").await;
    let next = running.call("wait", seconds("0")).await;
    assert_eq!(outcome(next).await.text.as_deref(), Some("0"));
    running.servers.stop_all().await;
}

#[tokio::test]
async fn a_stalled_look_at_the_tools_holds_up_no_call() {
    let mut running = Running::start("refresh", Limits::default()).await;
    let announced = running.call("announce", json!({})).await;
    assert_eq!(outcome(announced).await.text.as_deref(), Some("announced"));
    running.saw("list", 2).await;

    let next = running.call("wait", seconds("0")).await;
    assert_eq!(outcome(next).await.text.as_deref(), Some("0"));
    running.servers.stop_all().await;
}

fn call_limit(call: Duration) -> Limits {
    Limits {
        call,
        ..Limits::default()
    }
}

#[tokio::test]
async fn a_stalled_call_times_out_alone() {
    let limit = Duration::from_secs(1);
    let mut running = Running::start("stall", call_limit(limit)).await;
    let started = Instant::now();
    let stalled = running.call("hang", json!({})).await;
    let mut quick = Vec::new();
    for _ in 0..4 {
        quick.push(running.call("wait", seconds("0.1")).await);
    }

    for call in quick {
        assert_eq!(outcome(call).await.text.as_deref(), Some("0.1"));
    }
    assert!(!stalled.is_finished());
    assert_eq!(
        outcome(stalled).await.error.as_deref(),
        Some("The shell server did not answer tools/call in time.")
    );
    assert!(started.elapsed() >= limit);
    running.saw("cancelled", 1).await;
    running.servers.stop_all().await;
}

#[tokio::test]
async fn waiting_behind_other_calls_does_not_use_up_a_calls_time() {
    let limit = Duration::from_millis(1500);
    let mut running = Running::start("queue", call_limit(limit)).await;
    let started = Instant::now();
    let mut calls = Vec::new();
    for _ in 0..4 {
        calls.push(running.call("queue", seconds("0.5")).await);
    }

    for call in calls {
        assert_eq!(outcome(call).await.text.as_deref(), Some("0.5"));
    }
    assert!(started.elapsed() > limit);
    running.servers.stop_all().await;
}
