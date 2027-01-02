//! Client behavior the recorded sessions cannot express: a crash nobody asked about, an oversized interface, the bearer
//! header, and what stays out of the log. Everything runs on paused time against the doubles in `client_support`.

mod client_support;

use std::collections::VecDeque;
use std::future::Future;
use std::sync::{Arc, Mutex, PoisonError, mpsc as std_mpsc};
use std::time::Duration;

use client_support::{
    Answer, Fake, FakeHttp, FakeLauncher, FakeProvisioner, Recorder, ScriptedProcess, Session,
    Stream, ports, reply,
};
use draggy_mcp::definition::ServerConfig;
use draggy_mcp::log::{Level, Log};
use draggy_mcp::net::{Http, NetError, Request, Response};
use draggy_mcp::ports::{MemoryVault, Ports, Vault};
use draggy_mcp::process::{Event, Launcher, Process};
use draggy_mcp::server::{CALL_TIMEOUT, CallOptions, HANDSHAKE_TIMEOUT, Limits, Servers};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex as AsyncMutex, Notify, mpsc};

/// The argument value that must never reach the log, not even in a hashed form.
const SECRET_ARGUMENT: &str = "sk-argument-value-never-logged";

/// The package the memory server runs. It is on disk, so no test here installs anything.
const MEMORY_PACKAGE: &str = "@modelcontextprotocol/server-memory";

fn memory_config() -> ServerConfig {
    ServerConfig {
        package: Some(MEMORY_PACKAGE.to_owned()),
        ..Default::default()
    }
}

/// Ports with the memory package installed and npm available.
fn installed_ports() -> Ports {
    ports(FakeProvisioner::new(true, true, &[MEMORY_PACKAGE]))
}

/// Paused time, so the client's timers fire the moment nothing else is happening.
fn run<F: Future>(future: F) -> F::Output {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .unwrap_or_else(|error| panic!("cannot start a runtime: {error}"))
        .block_on(future)
}

fn session(value: Value) -> Session {
    Session::from_json(&value)
}

fn init() -> Value {
    json!({"method": "initialize", "result": {
        "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "memory", "version": "1"}}})
}

fn list(names: &[&str]) -> Value {
    let tools: Vec<Value> = names.iter().map(|name| json!({"name": name})).collect();
    json!({"method": "tools/list", "result": {"tools": tools}})
}

#[test]
fn the_timeouts_are_the_reference_limits() {
    assert_eq!(HANDSHAKE_TIMEOUT, Duration::from_millis(60_000));
    assert_eq!(CALL_TIMEOUT, Duration::from_millis(120_000));
}

#[test]
fn a_crash_nobody_asked_about_is_logged_and_leaves_the_server_idle() {
    run(async {
        let recorder = Arc::new(Recorder::default());
        let fake = Fake::new(Vec::new());
        let servers = Servers::new(
            FakeHttp { fake },
            DyingLauncher,
            recorder.clone(),
            installed_ports(),
        );

        let state = servers.start("memory", &memory_config()).await;
        assert_eq!(state.status, "ready", "{state:?}");

        // The exit arrives on its own, with no request pending. Let the reader task see it.
        tokio::time::sleep(Duration::from_millis(1)).await;

        assert_eq!(servers.list()[0].status, "idle");
        let lines = recorder.lines();
        let crash = lines
            .iter()
            .find(|line| line["msg"] == "server exited unexpectedly")
            .unwrap_or_else(|| panic!("no crash line in {lines:?}"));
        assert_eq!(crash["level"], "error");
        assert_eq!(crash["data"]["code"], 9);
    });
}

#[test]
fn a_crash_nobody_asked_about_is_announced() {
    run(async {
        let fake = Fake::new(Vec::new());
        let servers = Servers::new(
            FakeHttp { fake },
            DyingLauncher,
            Arc::new(Recorder::default()),
            installed_ports(),
        );
        let changes = servers.changes();

        let state = servers.start("memory", &memory_config()).await;
        assert_eq!(state.status, "ready", "{state:?}");

        tokio::time::timeout(Duration::from_secs(5), changes.notified())
            .await
            .expect("the crash is announced");
        assert_eq!(servers.list()[0].status, "idle");
    });
}

#[test]
fn a_stop_is_not_announced_as_a_crash() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [init(), list(&["note"])]}))]);
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            installed_ports(),
        );
        let changes = servers.changes();
        fake.begin_session();
        let state = servers.start("memory", &memory_config()).await;
        assert_eq!(state.status, "ready", "{state:?}");

        servers.stop("memory").await;
        assert!(
            tokio::time::timeout(Duration::from_secs(5), changes.notified())
                .await
                .is_err()
        );
    });
}

#[test]
fn an_interface_past_the_size_limit_is_not_handed_over() {
    run(async {
        let markup = "x".repeat(256 * 1024 + 1);
        let fake = Fake::new(vec![session(json!({"replies": [
            init(),
            list(&["board"]),
            {"method": "tools/call", "result": {"content": [
                {"type": "resource", "resource": {"uri": "ui://board/1", "text": "<div/>"}}]}},
            {"method": "resources/read", "result": {"contents": [
                {"uri": "ui://board/1", "mimeType": "text/html", "text": markup}]}},
        ]}))]);
        let recorder = Arc::new(Recorder::default());
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            recorder.clone(),
            installed_ports(),
        );
        fake.begin_session();
        servers.start("memory", &memory_config()).await;

        let outcome = servers
            .call_tool("memory", "board", json!({}), &CallOptions::default())
            .await;

        assert!(outcome.success);
        assert_eq!(outcome.app, None);
        assert_eq!(outcome.text.as_deref(), Some("[interface: ui://board/1]"));
        let lines = recorder.lines();
        assert!(
            lines
                .iter()
                .any(|line| line["msg"] == "widget too large to show"
                    && line["data"]["chars"] == 256 * 1024 + 1),
            "{lines:?}"
        );
    });
}

#[test]
fn a_held_token_goes_out_as_a_bearer_header() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [init(), list(&[])]}))]);
        let ports = installed_ports();
        ports
            .vault
            .set("oauth:docs", json!({"access_token": "tok-123"}));
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            ports,
        );
        fake.begin_session();
        let config = ServerConfig {
            url: Some("https://tools.example/mcp".to_owned()),
            ..ServerConfig::default()
        };

        let state = servers.start("docs", &config).await;
        assert_eq!(state.status, "ready", "{state:?}");

        let first = &fake.wire()[0];
        assert_eq!(first["headers"]["authorization"], "Bearer tok-123");
    });
}

#[test]
fn an_argument_never_reaches_the_log_in_any_form_but_its_short_hash() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [
            init(),
            list(&["read"]),
            {"method": "tools/call", "result": {"content": [{"type": "text", "text": "ok"}]}},
        ]}))]);
        let recorder = Arc::new(Recorder::default());
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            recorder.clone(),
            installed_ports(),
        );
        fake.begin_session();
        servers.start("memory", &memory_config()).await;

        let mut args = Map::new();
        args.insert("path".to_owned(), json!(SECRET_ARGUMENT));
        let outcome = servers
            .call_tool(
                "memory",
                "read",
                Value::Object(args),
                &CallOptions::default(),
            )
            .await;
        assert!(outcome.success);

        let logged = Value::Array(recorder.lines()).to_string();
        assert!(!logged.contains(SECRET_ARGUMENT), "{logged}");
        assert!(logged.contains("argHash"), "{logged}");
    });
}

#[test]
fn a_session_that_answers_nothing_is_a_timeout_not_a_hang() {
    run(async {
        let fake = Fake::new(vec![Session {
            replies: VecDeque::from([reply(Answer::Silent)]),
            ..Session::default()
        }]);
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            installed_ports(),
        );
        fake.begin_session();

        let state = servers.start("memory", &memory_config()).await;

        assert_eq!(state.status, "error");
        assert!(
            state
                .error
                .as_deref()
                .is_some_and(|error| error.contains("did not answer initialize in time")),
            "{state:?}"
        );
    });
}

#[test]
fn the_limits_come_in_as_parameters() {
    run(async {
        let fake = Fake::new(vec![Session {
            replies: VecDeque::from([reply(Answer::Silent)]),
            ..Session::default()
        }]);
        let limits = Limits {
            handshake: Duration::from_millis(250),
            call: CALL_TIMEOUT,
        };
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            installed_ports(),
        )
        .with_limits(limits);
        fake.begin_session();

        let started = tokio::time::Instant::now();
        let state = servers.start("memory", &memory_config()).await;

        assert_eq!(state.status, "error");
        assert_eq!(started.elapsed(), Duration::from_millis(250));
    });
}

/// Starts a process that answers the handshake and then exits on its own, with nothing asking it to.
struct DyingLauncher;

impl Launcher for DyingLauncher {
    type Process = Dying;

    fn program_name(&self) -> String {
        "node".to_owned()
    }

    fn spawn(&self, _args: &[String], _env: &Map<String, Value>) -> Result<Dying, String> {
        let (events, receiver) = mpsc::unbounded_channel();
        Ok(Dying {
            events,
            receiver: AsyncMutex::new(receiver),
        })
    }
}

struct Dying {
    events: mpsc::UnboundedSender<Event>,
    receiver: AsyncMutex<mpsc::UnboundedReceiver<Event>>,
}

impl Process for Dying {
    fn write_line(&self, line: String) -> bool {
        let message: Value = serde_json::from_str(line.trim()).unwrap_or(Value::Null);
        if let Some(id) = message.get("id").cloned() {
            let is_list = message["method"] == "tools/list";
            let result = if is_list {
                json!({"tools": []})
            } else {
                json!({"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "dying"}})
            };
            let _ = self.events.send(Event::Stdout(format!(
                "{}\n",
                json!({"jsonrpc": "2.0", "id": id, "result": result})
            )));
            if is_list {
                let _ = self.events.send(Event::Exited(Some(9)));
            }
        }
        true
    }

    async fn next_event(&self) -> Event {
        let mut receiver = self.receiver.lock().await;
        receiver.recv().await.unwrap_or(Event::Exited(None))
    }

    fn stop(&self) {}
}

/// The package the sessions run, and the path it is found at once installed.
const MEMORY_ENTRY: &str = "/fake/node_modules/@modelcontextprotocol/server-memory/index.js";

/// A launcher that remembers the arguments each process was started with, then starts it as the fake would.
#[derive(Clone)]
struct RecordingLauncher {
    inner: FakeLauncher,
    started_with: Arc<Mutex<Vec<Vec<String>>>>,
}

impl Launcher for RecordingLauncher {
    type Process = ScriptedProcess;

    fn program_name(&self) -> String {
        "node".to_owned()
    }

    fn spawn(&self, args: &[String], env: &Map<String, Value>) -> Result<ScriptedProcess, String> {
        self.started_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(args.to_vec());
        self.inner.spawn(args, env)
    }

    fn spawn_program(
        &self,
        program: &str,
        args: &[String],
        env: &Map<String, Value>,
        _cwd: Option<&str>,
    ) -> Result<ScriptedProcess, String> {
        let mut line = vec![program.to_owned()];
        line.extend(args.iter().cloned());
        self.started_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(line);
        self.inner.spawn(args, env)
    }
}

#[test]
fn a_local_server_runs_its_own_command_without_npm() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [init(), list(&[])]}))]);
        let provisioner = FakeProvisioner::new(true, true, &[]);
        let (launcher, started_with) = recording(&fake);
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            launcher,
            Arc::new(Recorder::default()),
            ports(provisioner.clone()),
        );
        fake.begin_session();
        let config = ServerConfig {
            command: Some("/opt/tool/serve".to_owned()),
            args: Some(vec!["--stdio".to_owned()]),
            ..Default::default()
        };

        let state = servers.start("tool", &config).await;

        assert_eq!(state.status, "ready", "{state:?}");
        let started = started_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        assert_eq!(
            started,
            vec![vec!["/opt/tool/serve".to_owned(), "--stdio".to_owned()]]
        );
        let installs = provisioner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .installs
            .clone();
        assert!(installs.is_empty());
    });
}

fn recording(fake: &Fake) -> (RecordingLauncher, Arc<Mutex<Vec<Vec<String>>>>) {
    let started_with = Arc::new(Mutex::new(Vec::new()));
    let launcher = RecordingLauncher {
        inner: FakeLauncher { fake: fake.clone() },
        started_with: started_with.clone(),
    };
    (launcher, started_with)
}

#[test]
fn a_package_that_is_not_installed_is_installed_then_run_from_its_entry_point() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [init(), list(&[])]}))]);
        let provisioner = FakeProvisioner::new(true, true, &[]);
        let (launcher, started_with) = recording(&fake);
        let recorder = Arc::new(Recorder::default());
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            launcher,
            recorder.clone(),
            ports(provisioner.clone()),
        );
        fake.begin_session();

        let state = servers.start("memory", &memory_config()).await;

        assert_eq!(state.status, "ready", "{state:?}");
        let installs = provisioner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .installs
            .clone();
        assert_eq!(
            installs,
            vec![vec!["install".to_owned(), MEMORY_PACKAGE.to_owned()]]
        );
        let started = started_with
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        assert_eq!(started, vec![vec![MEMORY_ENTRY.to_owned()]]);
        let messages: Vec<String> = recorder
            .lines()
            .iter()
            .filter_map(|line| line["msg"].as_str().map(str::to_owned))
            .collect();
        assert!(
            messages.contains(&"installing server package".to_owned()),
            "{messages:?}"
        );
        assert!(
            messages.contains(&"installed server package".to_owned()),
            "{messages:?}"
        );
    });
}

#[test]
fn a_failed_install_is_logged_and_its_stderr_is_the_error() {
    run(async {
        let fake = Fake::new(Vec::new());
        let provisioner = FakeProvisioner::new(true, true, &[]);
        provisioner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .install_outcome = Some(Err("npm ERR! 404 Not Found".to_owned()));
        let (launcher, started_with) = recording(&fake);
        let recorder = Arc::new(Recorder::default());
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            launcher,
            recorder.clone(),
            ports(provisioner),
        );

        let state = servers.start("memory", &memory_config()).await;

        assert_eq!(state.status, "error");
        assert_eq!(
            state.error.as_deref(),
            Some(
                "@modelcontextprotocol/server-memory could not be installed: npm ERR! 404 Not Found."
            )
        );
        assert!(
            started_with
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        );
        let lines = recorder.lines();
        let failure = lines
            .iter()
            .find(|line| line["msg"] == "server package install failed")
            .unwrap_or_else(|| panic!("no install failure in {lines:?}"));
        assert_eq!(failure["level"], "warn");
        assert_eq!(failure["data"]["detail"], "npm ERR! 404 Not Found");
    });
}

#[test]
fn an_install_that_leaves_no_entry_point_says_so_and_starts_nothing() {
    run(async {
        let fake = Fake::new(Vec::new());
        let provisioner = FakeProvisioner::new(true, true, &[]);
        provisioner
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .adds_on_install = false;
        let (launcher, started_with) = recording(&fake);
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            launcher,
            Arc::new(Recorder::default()),
            ports(provisioner),
        );

        let state = servers.start("memory", &memory_config()).await;

        assert_eq!(
            state.error.as_deref(),
            Some(
                "@modelcontextprotocol/server-memory installed but does not say which file to run."
            )
        );
        assert!(
            started_with
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .is_empty()
        );
    });
}

#[test]
fn extensions_that_are_not_set_up_yet_are_refused_before_anything_else() {
    run(async {
        let fake = Fake::new(Vec::new());
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            ports(FakeProvisioner::new(false, true, &[MEMORY_PACKAGE])),
        );

        let state = servers.start("memory", &memory_config()).await;

        assert_eq!(
            state.error.as_deref(),
            Some("Extensions are not ready yet.")
        );
    });
}

#[test]
fn a_sign_out_forgets_the_token_before_the_server_stops() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [init(), list(&[])]}))]);
        let ports = installed_ports();
        ports.vault.set(
            "oauth:docs",
            json!({"access_token": "tok-123", "refresh_token": "rt"}),
        );
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            ports.clone(),
        );
        fake.begin_session();
        let config = ServerConfig {
            url: Some("https://tools.example/mcp".to_owned()),
            ..ServerConfig::default()
        };
        assert_eq!(servers.start("docs", &config).await.status, "ready");

        assert!(servers.sign_out("docs").await);

        assert_eq!(ports.vault.get("oauth:docs"), None);
        assert!(servers.list().is_empty());
    });
}

/// A server's renewal held open at the token address, until the vault forgets the record it would replace.
#[derive(Default)]
struct HeldRenewal {
    asked: Notify,
    release: Notify,
}

#[derive(Clone)]
struct RenewingHttp {
    server: FakeHttp,
    renewal: Arc<HeldRenewal>,
}

impl Http for RenewingHttp {
    async fn send(&self, request: Request) -> Result<Response, NetError> {
        if !request.url.ends_with("/token") {
            return self.server.send(request).await;
        }
        self.renewal.asked.notify_one();
        self.renewal.release.notified().await;
        Ok(Response {
            status: 200,
            headers: Vec::new(),
            body: json!({"access_token": "renewed"}).to_string(),
        })
    }
}

/// Lets the renewal end right after the record is removed, before the sign-out goes on to stop the server.
struct OvertakenVault {
    records: MemoryVault,
    renewal: Arc<HeldRenewal>,
    ended: Mutex<std_mpsc::Receiver<()>>,
}

impl Vault for OvertakenVault {
    fn get(&self, key: &str) -> Option<Value> {
        self.records.get(key)
    }

    fn set(&self, key: &str, value: Value) -> bool {
        self.records.set(key, value)
    }

    fn remove(&self, key: &str) -> bool {
        let removed = self.records.remove(key);
        self.renewal.release.notify_one();
        let ended = self.ended.lock().unwrap_or_else(PoisonError::into_inner);
        ended
            .recv_timeout(Duration::from_secs(20))
            .expect("the renewal ends");
        removed
    }
}

/// Tells when a renewal has ended, whichever way.
struct RenewalLog(std_mpsc::Sender<()>);

impl Log for RenewalLog {
    fn line(&self, _level: Level, _scope: &str, message: &str, _data: Value) {
        if ["refreshed sign-in", "could not refresh sign-in"].contains(&message) {
            let _ = self.0.send(());
        }
    }
}

#[test]
fn a_renewal_that_ends_during_a_sign_out_saves_nothing() {
    let fake = Fake::new(vec![session(json!({"replies": [
        init(),
        list(&["read"]),
        {"status": 401},
    ]}))]);
    let renewal = Arc::new(HeldRenewal::default());
    let (ends, ended) = std_mpsc::channel();
    let vault = Arc::new(OvertakenVault {
        records: MemoryVault::default(),
        renewal: Arc::clone(&renewal),
        ended: Mutex::new(ended),
    });
    vault.set(
        "oauth:docs",
        json!({"access_token": "old", "refresh_token": "rt"}),
    );
    let servers = Servers::new(
        RenewingHttp {
            server: FakeHttp { fake: fake.clone() },
            renewal: Arc::clone(&renewal),
        },
        FakeLauncher { fake: fake.clone() },
        Arc::new(RenewalLog(ends)),
        Ports {
            vault: vault.clone(),
            ..installed_ports()
        },
    );
    fake.begin_session();
    let config = ServerConfig {
        url: Some("https://tools.example/mcp".to_owned()),
        ..ServerConfig::default()
    };
    assert_eq!(run(servers.start("docs", &config)).status, "ready");

    let options = CallOptions::default();
    std::thread::scope(|scope| {
        let call = scope.spawn(|| run(servers.call_tool("docs", "read", json!({}), &options)));
        run(async {
            renewal.asked.notified().await;
            assert!(servers.sign_out("docs").await);
        });
        assert!(!call.join().expect("the call ends").success);
    });

    assert_eq!(vault.get("oauth:docs"), None);
}

#[test]
fn a_process_error_during_a_call_fails_the_call_and_lists_the_server_as_failed() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [
            init(),
            list(&["read"]),
            {"process_error": "pipe broke"},
        ]}))]);
        let recorder = Arc::new(Recorder::default());
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            recorder.clone(),
            installed_ports(),
        );
        fake.begin_session();
        assert_eq!(
            servers.start("memory", &memory_config()).await.status,
            "ready"
        );

        let outcome = servers
            .call_tool("memory", "read", json!({}), &CallOptions::default())
            .await;

        assert!(!outcome.success);
        assert_eq!(outcome.error.as_deref(), Some("pipe broke"));
        let listed = servers.list();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].status, "error");
        assert_eq!(listed[0].error.as_deref(), Some("pipe broke"));
        assert!(
            recorder
                .lines()
                .iter()
                .any(|line| line["msg"] == "process error" && line["level"] == "error"),
            "{:?}",
            recorder.lines()
        );
    });
}

#[test]
fn a_direct_server_named_like_a_catalogue_entry_runs_what_it_was_given() {
    run(async {
        let fake = Fake::new(vec![session(
            json!({"replies": [init(), list(&["search"])]}),
        )]);
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            installed_ports(),
        );
        let config = ServerConfig {
            url: Some("https://tools.example/mcp".to_owned()),
            ..ServerConfig::default()
        };

        // The catalogue's github is an npm package that needs a token, so a catalogue start refuses.
        assert_eq!(servers.start("github", &config).await.status, "error");
        fake.begin_session();
        let state = servers.start_direct("github", &config).await;

        assert_eq!(state.status, "ready", "{state:?}");
        assert_eq!(state.tools[0].qualified_name, "github__search");
        assert_eq!(fake.wire()[0]["http"], "POST");
    });
}

#[test]
fn a_direct_server_sends_its_headers_on_every_post_and_on_the_delete() {
    run(async {
        let initialized = json!({"method": "initialize", "headers": {"mcp-session-id": "s-1"}, "result": {
            "protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "docs", "version": "1"}}});
        let fake = Fake::new(vec![session(json!({"replies": [initialized, list(&[])]}))]);
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            installed_ports(),
        );
        fake.begin_session();
        let config = ServerConfig {
            url: Some("https://tools.example/mcp".to_owned()),
            headers: vec![("X-Auth".to_owned(), "editor-secret".to_owned())],
            ..ServerConfig::default()
        };

        assert_eq!(servers.start_direct("docs", &config).await.status, "ready");
        servers.stop_all().await;

        let wire = fake.wire();
        let methods: Vec<&str> = wire
            .iter()
            .filter_map(|entry| entry["http"].as_str())
            .collect();
        assert_eq!(methods, ["POST", "POST", "POST", "DELETE"], "{wire:?}");
        for entry in &wire {
            assert_eq!(entry["headers"]["x-auth"], "editor-secret", "{entry}");
        }
    });
}

/// The remote server the session tests reach, with the `initialize` answer that opens session `id`.
fn remote_config() -> ServerConfig {
    ServerConfig {
        url: Some("https://tools.example/mcp".to_owned()),
        ..ServerConfig::default()
    }
}

fn opens_session(id: &str) -> Value {
    let mut hello = init();
    hello["headers"] = json!({"mcp-session-id": id});
    hello
}

fn says(text: &str) -> Value {
    json!({"method": "tools/call", "result": {"content": [{"type": "text", "text": text}]}})
}

const CHANGED: &str = r#"{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}"#;

/// The servers under test, with the one session `replies` scripts begun.
fn scripted(replies: Value) -> (Fake, Arc<Recorder>, Servers<FakeHttp, FakeLauncher>) {
    let fake = Fake::new(vec![session(json!({"replies": replies}))]);
    let recorder = Arc::new(Recorder::default());
    let servers = Servers::new(
        FakeHttp { fake: fake.clone() },
        FakeLauncher { fake: fake.clone() },
        recorder.clone(),
        installed_ports(),
    );
    fake.begin_session();
    (fake, recorder, servers)
}

fn tool_names(servers: &Servers<FakeHttp, FakeLauncher>) -> Vec<String> {
    servers.list()[0]
        .tools
        .iter()
        .map(|tool| tool.qualified_name.clone())
        .collect()
}

#[test]
fn a_call_in_an_ended_session_opens_a_new_one_and_is_sent_there_once() {
    run(async {
        let (fake, _, servers) = scripted(json!([
            opens_session("s-1"),
            list(&["note"]),
            {"status": 404, "body": "session not found"},
            opens_session("s-2"),
            says("kept"),
            list(&["note", "search"]),
            says("again"),
        ]));
        assert_eq!(
            servers.start("docs", &remote_config()).await.status,
            "ready"
        );

        let options = CallOptions::default();
        let outcome = servers.call_tool("docs", "note", json!({}), &options).await;

        assert_eq!(outcome.text.as_deref(), Some("kept"), "{outcome:?}");
        assert_eq!(
            fake.methods(),
            [
                "initialize",
                "notifications/initialized",
                "tools/list",
                "tools/call",
                "initialize",
                "notifications/initialized",
                "tools/call",
            ]
        );
        let posts = fake.posts();
        let sent: Vec<Option<&str>> = posts
            .iter()
            .map(|(session, _)| session.as_deref())
            .collect();
        let (old, new) = (Some("s-1"), Some("s-2"));
        assert_eq!(sent, [None, old, old, old, None, new, new]);

        // The new session may offer other tools, so they are listed again.
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(tool_names(&servers), ["docs__note", "docs__search"]);
        let outcome = servers.call_tool("docs", "note", json!({}), &options).await;
        assert_eq!(outcome.text.as_deref(), Some("again"), "{outcome:?}");
    });
}

#[test]
fn a_call_refused_in_the_new_session_too_is_not_sent_a_third_time() {
    run(async {
        let gone = json!({"status": 404, "body": "session not found"});
        let (fake, _, servers) = scripted(json!([
            opens_session("s-1"),
            list(&["note"]),
            gone,
            opens_session("s-2"),
            gone,
        ]));
        servers.start("docs", &remote_config()).await;

        let outcome = servers
            .call_tool("docs", "note", json!({}), &CallOptions::default())
            .await;

        assert!(!outcome.success);
        let calls = fake.methods();
        let calls = calls.iter().filter(|method| *method == "tools/call");
        assert_eq!(calls.count(), 2);
    });
}

#[test]
fn a_call_that_may_have_reached_the_server_is_never_sent_again() {
    for failure in [
        json!({"fail": "connection closed before message completed"}),
        json!({"status": 500, "body": "oops"}),
        json!({"status": 502, "body": ""}),
    ] {
        run(async {
            let (fake, _, servers) =
                scripted(json!([opens_session("s-1"), list(&["note"]), failure]));
            servers.start("docs", &remote_config()).await;

            let outcome = servers
                .call_tool("docs", "note", json!({}), &CallOptions::default())
                .await;

            assert!(!outcome.success, "{failure}");
            assert_eq!(
                fake.methods().last().map(String::as_str),
                Some("tools/call")
            );
            assert_eq!(fake.methods().len(), 4, "{failure}");
        });
    }
}

#[test]
fn a_404_without_a_session_is_a_wrong_address() {
    run(async {
        let (fake, _, servers) = scripted(json!([
            init(),
            list(&["note"]),
            {"status": 404, "body": "no such page"},
        ]));
        servers.start("docs", &remote_config()).await;

        let outcome = servers
            .call_tool("docs", "note", json!({}), &CallOptions::default())
            .await;

        assert!(!outcome.success);
        assert_eq!(fake.methods().len(), 4, "{:?}", fake.methods());
    });
}

#[test]
fn a_session_that_could_not_be_renewed_is_renewed_by_the_next_call() {
    run(async {
        let (_, _, servers) = scripted(json!([
            opens_session("s-1"),
            list(&["note"]),
            {"status": 404, "body": "session not found"},
            {"status": 503, "body": "restarting"},
            opens_session("s-2"),
            says("back"),
        ]));
        servers.start("docs", &remote_config()).await;
        let options = CallOptions::default();

        let first = servers.call_tool("docs", "note", json!({}), &options).await;
        assert_eq!(
            first.error.as_deref(),
            Some("The server answered 503: restarting.")
        );
        let second = servers.call_tool("docs", "note", json!({}), &options).await;
        assert_eq!(second.text.as_deref(), Some("back"), "{second:?}");
    });
}

fn page(names: &[&str], next: &str) -> Value {
    let mut listed = list(names);
    listed["result"]["nextCursor"] = json!(next);
    listed
}

#[test]
fn every_page_of_tools_is_listed() {
    run(async {
        let (fake, _, servers) = scripted(json!([
            init(),
            page(&["one", "two"], "p2"),
            page(&[], "p3"),
            list(&["three"]),
        ]));

        servers.start("memory", &memory_config()).await;

        assert_eq!(
            tool_names(&servers),
            ["memory__one", "memory__two", "memory__three"]
        );
        let cursors: Vec<Value> = fake
            .wire()
            .iter()
            .filter(|message| message["method"] == "tools/list")
            .map(|message| message["params"]["cursor"].clone())
            .collect();
        assert_eq!(cursors, [Value::Null, json!("p2"), json!("p3")]);
    });
}

#[test]
fn a_server_that_always_names_another_page_is_asked_a_limited_number_of_times() {
    run(async {
        let endless = (0..500).map(|at| page(&["one"], &format!("p{at}")));
        let replies: Vec<Value> = [init()].into_iter().chain(endless).collect();
        let (fake, recorder, servers) = scripted(json!(replies));

        let state = servers.start("memory", &memory_config()).await;

        assert_eq!(state.status, "ready");
        assert_eq!(tool_names(&servers), ["memory__one"]);
        let asked = fake.methods();
        let asked = asked.iter().filter(|method| *method == "tools/list");
        assert_eq!(asked.count(), 100);
        let lines = recorder.lines();
        assert!(
            lines
                .iter()
                .any(|line| line["msg"] == "tool list is not complete"),
            "{lines:?}"
        );
    });
}

#[test]
fn a_repeated_page_ends_the_list_and_a_failed_one_keeps_what_came_before() {
    for (replies, asked) in [
        (
            json!([
                init(),
                page(&["one"], "p"),
                page(&["two"], "p"),
                list(&["never"])
            ]),
            2,
        ),
        (
            json!([init(), page(&["one"], "p"), page(&["two"], "q"), {"error": {"message": "bad cursor"}}]),
            3,
        ),
        (
            json!([init(), page(&["one"], "p"), page(&["two"], "q"), {"silent": true}]),
            3,
        ),
    ] {
        run(async {
            let (fake, _, servers) = scripted(replies);

            let state = servers.start("memory", &memory_config()).await;

            assert_eq!(state.status, "ready", "{state:?}");
            assert_eq!(tool_names(&servers), ["memory__one", "memory__two"]);
            let methods = fake.methods();
            let lists = methods.iter().filter(|method| *method == "tools/list");
            assert_eq!(lists.count(), asked);
        });
    }
}

#[test]
fn a_changed_tool_list_is_read_again_and_announced() {
    for config in [memory_config(), remote_config()] {
        run(async {
            let mut call = says("ok");
            // Over HTTP each entry is one message, over stdio one chunk of output.
            call["before"] = json!([CHANGED, "\n"]);
            let (_, _, servers) = scripted(json!([init(), list(&["old"]), call, list(&["new"])]));
            servers.start("any", &config).await;
            let changes = servers.changes();
            assert_eq!(tool_names(&servers), ["any__old"]);

            let outcome = servers
                .call_tool("any", "old", json!({}), &CallOptions::default())
                .await;
            assert_eq!(outcome.text.as_deref(), Some("ok"), "{outcome:?}");

            tokio::time::timeout(Duration::from_secs(1), changes.notified())
                .await
                .expect("the new list is announced");
            assert_eq!(tool_names(&servers), ["any__new"]);
        });
    }
}

#[test]
fn a_server_that_announces_a_change_on_every_look_is_asked_less_and_less() {
    run(async {
        let noisy = (0..1000).map(|_| {
            let mut listed = list(&["same"]);
            listed["before"] = json!([format!("{CHANGED}\n")]);
            listed
        });
        let replies: Vec<Value> = [init()].into_iter().chain(noisy).collect();
        let (fake, _, servers) = scripted(json!(replies));
        servers.start("memory", &memory_config()).await;

        tokio::time::sleep(Duration::from_secs(600)).await;

        let methods = fake.methods();
        let asked = methods.iter().filter(|method| *method == "tools/list");
        assert!(
            (3..20).contains(&asked.clone().count()),
            "{}",
            asked.count()
        );
    });
}

#[test]
fn a_failed_look_at_a_changed_list_keeps_the_tools() {
    run(async {
        let mut call = says("ok");
        call["before"] = json!([format!("{CHANGED}\n")]);
        let (_, recorder, servers) = scripted(json!([
            init(),
            list(&["old"]),
            call,
            {"error": {"message": "busy"}},
        ]));
        servers.start("memory", &memory_config()).await;
        servers
            .call_tool("memory", "old", json!({}), &CallOptions::default())
            .await;
        tokio::time::sleep(Duration::from_secs(1)).await;

        assert_eq!(tool_names(&servers), ["memory__old"]);
        let lines = recorder.lines();
        assert!(
            lines
                .iter()
                .any(|line| line["msg"] == "could not refresh tools"),
            "{lines:?}"
        );
    });
}

/// A remote server that says it announces changes, in a session of its own.
fn announcing(tools: Value, streams: Vec<Stream>) -> (Fake, Servers<FakeHttp, FakeLauncher>) {
    let mut hello = opens_session("s-1");
    hello["result"]["capabilities"] = json!({"tools": {"listChanged": true}});
    let mut replies = vec![hello];
    replies.extend(tools.as_array().cloned().unwrap_or_default());
    let (fake, _, servers) = scripted(json!(replies));
    fake.offer_streams(streams);
    (fake, servers)
}

fn stream(status: u16, text: &str, lasts: u64) -> Stream {
    Stream {
        status,
        text: text.to_owned(),
        lasts: Duration::from_secs(lasts),
        breaks: false,
    }
}

fn broken_stream(lasts: u64) -> Stream {
    Stream {
        breaks: true,
        ..stream(200, "", lasts)
    }
}

#[test]
fn a_change_a_remote_server_announces_on_its_own_stream_is_heard() {
    run(async {
        let text = format!("event: message\r\ndata: {CHANGED}\r\n\r\n");
        let (_, servers) = announcing(
            json!([list(&["old"]), list(&["new"])]),
            vec![stream(200, &text, 86_400)],
        );
        servers.start("docs", &remote_config()).await;
        assert_eq!(tool_names(&servers), ["docs__old"]);

        tokio::time::sleep(Duration::from_secs(1)).await;

        assert_eq!(tool_names(&servers), ["docs__new"]);
    });
}

#[test]
fn a_ping_on_a_remote_servers_own_stream_is_answered_in_the_session() {
    run(async {
        let text = format!(
            "data: {}\n\ndata: {CHANGED}\n\n",
            r#"{"jsonrpc":"2.0","id":"p-1","method":"ping"}"#
        );
        let (fake, servers) = announcing(
            json!([list(&["old"]), list(&["new"])]),
            vec![stream(200, &text, 86_400)],
        );
        servers.start("docs", &remote_config()).await;

        tokio::time::sleep(Duration::from_secs(1)).await;

        let answers: Vec<Value> = fake
            .wire()
            .into_iter()
            .map(|sent| sent["message"].clone())
            .collect();
        assert!(
            answers.contains(&json!({"jsonrpc": "2.0", "id": "p-1", "result": {}})),
            "{answers:?}"
        );
        assert!(
            fake.posts()
                .iter()
                .skip(1)
                .all(|(session, _)| session.as_deref() == Some("s-1"))
        );
        // What comes behind the ping is heard as well.
        assert_eq!(tool_names(&servers), ["docs__new"]);
    });
}

#[test]
fn a_stream_the_server_ends_is_opened_again_and_a_missed_change_is_found() {
    run(async {
        let (fake, servers) = announcing(
            json!([list(&["old"]), list(&["new"])]),
            vec![
                stream(503, "", 0),
                stream(200, "", 30),
                stream(200, "", 86_400),
            ],
        );
        servers.start("docs", &remote_config()).await;

        tokio::time::sleep(Duration::from_secs(120)).await;

        assert_eq!(fake.streams_opened(), 3);
        assert_eq!(tool_names(&servers), ["docs__new"]);
    });
}

#[test]
fn a_change_missed_while_a_broken_stream_was_down_is_found() {
    run(async {
        let restarting = json!({"error": {"message": "restarting"}});
        let (fake, servers) = announcing(
            json!([list(&["old"]), restarting, restarting, list(&["new"])]),
            vec![
                broken_stream(30),
                broken_stream(0),
                stream(503, "", 0),
                stream(200, "", 86_400),
            ],
        );
        servers.start("docs", &remote_config()).await;

        tokio::time::sleep(Duration::from_secs(120)).await;

        assert_eq!(fake.streams_opened(), 4);
        assert_eq!(tool_names(&servers), ["docs__new"]);
    });
}

#[test]
fn a_stream_that_breaks_again_and_again_is_looked_after_less_and_less() {
    run(async {
        let lists = vec![list(&["same"]); 1000];
        let (fake, servers) = announcing(json!(lists), vec![broken_stream(0); 1000]);
        servers.start("docs", &remote_config()).await;

        tokio::time::sleep(Duration::from_secs(3600)).await;

        let methods = fake.methods();
        let asked = methods.iter().filter(|method| *method == "tools/list");
        assert!(
            (3..20).contains(&asked.clone().count()),
            "{}",
            asked.count()
        );
    });
}

#[test]
fn a_server_without_a_stream_is_asked_for_one_once_and_a_quiet_server_never() {
    run(async {
        let (fake, servers) = announcing(json!([list(&["note"])]), Vec::new());
        servers.start("docs", &remote_config()).await;
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert_eq!(fake.streams_opened(), 1);

        let (fake, _, servers) = scripted(json!([opens_session("s-1"), list(&["note"])]));
        servers.start("docs", &remote_config()).await;
        tokio::time::sleep(Duration::from_secs(3600)).await;
        assert_eq!(fake.streams_opened(), 0);
    });
}

#[test]
fn a_stopped_server_is_not_listened_to_any_more() {
    run(async {
        let endless = vec![stream(200, "", 60); 1000];
        let (fake, servers) = announcing(json!([list(&["note"])]), endless);
        servers.start("docs", &remote_config()).await;
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(fake.streams_opened(), 1);

        servers.stop("docs").await;
        tokio::time::sleep(Duration::from_secs(3600)).await;

        assert_eq!(fake.streams_opened(), 1);
    });
}

#[test]
fn a_remote_call_may_take_as_long_as_a_local_one() {
    run(async {
        let (fake, _, servers) = scripted(json!([init(), list(&["note"]), says("ok")]));
        servers.start("docs", &remote_config()).await;
        servers
            .call_tool("docs", "note", json!({}), &CallOptions::default())
            .await;

        let limits: Vec<Duration> = fake.posts().iter().map(|(_, limit)| *limit).collect();
        assert_eq!(limits.len(), 4);
        assert_eq!(limits[..2], [HANDSHAKE_TIMEOUT; 2]);
        assert_eq!(limits[3], CALL_TIMEOUT);
    });
}

/// Runs a call until everything it can do for now is done, then stops waiting for it, as Stop does.
async fn give_up_on<F: Future>(call: F) {
    let waited = tokio::time::timeout(Duration::from_secs(1), call).await;
    assert!(
        waited.is_err(),
        "the call was answered before it was stopped"
    );
    // The cancellation of a remote call goes out on a task of its own.
    tokio::time::sleep(Duration::from_millis(1)).await;
}

fn cancelled(wire: &[Value]) -> Vec<Value> {
    wire.iter()
        .map(|entry| entry.get("message").unwrap_or(entry))
        .filter(|message| message["method"] == "notifications/cancelled")
        .map(|message| message["params"]["requestId"].clone())
        .collect()
}

#[test]
fn a_stopped_call_is_cancelled_and_the_next_one_gets_its_own_answer_at_once() {
    for config in [memory_config(), remote_config()] {
        run(async {
            let mut next = says("fresh");
            if config.url.is_none() {
                let late = json!({"jsonrpc": "2.0", "id": 3, "result": {"content": [{"type": "text", "text": "late"}]}});
                next["before"] = json!([format!("{late}\n")]);
            }
            let (fake, _, servers) = scripted(json!([
                opens_session("s-1"),
                list(&["slow"]),
                {"silent": true},
                next,
            ]));
            servers.start("any", &config).await;
            let options = CallOptions::default();

            give_up_on(servers.call_tool("any", "slow", json!({}), &options)).await;
            assert_eq!(cancelled(&fake.wire()), [json!(3)]);
            let started = tokio::time::Instant::now();
            let outcome = servers.call_tool("any", "slow", json!({}), &options).await;

            assert_eq!(outcome.text.as_deref(), Some("fresh"), "{outcome:?}");
            assert_eq!(started.elapsed(), Duration::ZERO);
            assert_eq!(cancelled(&fake.wire()), [json!(3)], "an answered call");
            if config.url.is_some() {
                let sessions: Vec<_> = fake.posts().into_iter().map(|(id, _)| id).collect();
                assert_eq!(sessions[4].as_deref(), Some("s-1"));
            }
        });
    }
}

#[test]
fn a_call_past_its_limit_is_cancelled_and_a_handshake_never_is() {
    for config in [memory_config(), remote_config()] {
        run(async {
            let (fake, _, servers) = scripted(json!([init(), list(&["slow"]), {"silent": true}]));
            servers.start("any", &config).await;

            let started = tokio::time::Instant::now();
            let outcome = servers
                .call_tool("any", "slow", json!({}), &CallOptions::default())
                .await;
            tokio::time::sleep(Duration::from_millis(1)).await;

            assert!(!outcome.success);
            assert!(started.elapsed() >= CALL_TIMEOUT);
            assert_eq!(cancelled(&fake.wire()), [json!(3)]);

            let (fake, _, servers) = scripted(json!([{"silent": true}]));
            assert_eq!(servers.start("any", &config).await.status, "error");
            tokio::time::sleep(Duration::from_millis(1)).await;
            assert_eq!(fake.methods(), ["initialize"]);
        });
    }
}

/// The servers under test with one scripted session for each start. The first one has begun.
fn restartable(sessions: Vec<Value>) -> (Fake, Servers<FakeHttp, FakeLauncher>) {
    let fake = Fake::new(sessions.into_iter().map(session).collect());
    let servers = Servers::new(
        FakeHttp { fake: fake.clone() },
        FakeLauncher { fake: fake.clone() },
        Arc::new(Recorder::default()),
        installed_ports(),
    );
    fake.begin_session();
    (fake, servers)
}

fn count(fake: &Fake, wanted: &str) -> usize {
    let methods = fake.methods();
    methods.iter().filter(|method| *method == wanted).count()
}

#[test]
fn a_call_the_server_crashed_on_is_not_repeated_and_the_next_one_starts_it_again() {
    run(async {
        let (fake, servers) = restartable(vec![
            json!({"replies": [init(), list(&["note"]), {"exit": 3}]}),
            json!({"replies": [init(), list(&["note", "search"]), says("back")]}),
        ]);
        servers.start("memory", &memory_config()).await;
        let options = CallOptions::default();

        let crashed = servers
            .call_tool("memory", "note", json!({}), &options)
            .await;
        fake.begin_session();
        assert_eq!(
            crashed.error.as_deref(),
            Some("The memory server stopped (exit code 3).")
        );
        assert_eq!(count(&fake, "tools/call"), 1);
        assert_eq!(count(&fake, "initialize"), 1);
        let listed = &servers.list()[0];
        assert_eq!((listed.status, listed.tools.len()), ("idle", 1));
        assert!(listed.takes_calls());

        let changes = servers.changes();
        changes.notified().await;
        let next = servers
            .call_tool("memory", "note", json!({}), &options)
            .await;
        assert_eq!(next.text.as_deref(), Some("back"), "{next:?}");
        assert_eq!(count(&fake, "tools/call"), 2);
        assert_eq!(count(&fake, "initialize"), 2);
        assert_eq!(servers.list().len(), 1);
        assert_eq!(servers.list()[0].status, "ready");
        assert_eq!(tool_names(&servers), ["memory__note", "memory__search"]);
        tokio::time::timeout(Duration::from_secs(1), changes.notified())
            .await
            .expect("the restart is announced");
    });
}

#[test]
fn a_server_that_will_not_start_again_is_tried_once_and_leaves_the_list() {
    run(async {
        let (fake, servers) = restartable(vec![
            json!({"replies": [init(), list(&["note"]), {"exit": 3}]}),
            json!({"replies": [{"exit": 4}]}),
            json!({"replies": [init(), list(&["note"]), says("never")]}),
        ]);
        servers.start("memory", &memory_config()).await;
        let options = CallOptions::default();
        servers
            .call_tool("memory", "note", json!({}), &options)
            .await;
        fake.begin_session();

        let next = servers
            .call_tool("memory", "note", json!({}), &options)
            .await;

        assert_eq!(
            next.error.as_deref(),
            Some(
                "The memory server had stopped and could not be started again: The memory server stopped (exit code 4)."
            )
        );
        assert_eq!(count(&fake, "initialize"), 2);
        assert_eq!(count(&fake, "tools/call"), 1);
        assert!(servers.list().is_empty());
    });
}

#[test]
fn a_restart_the_user_stops_can_be_tried_again() {
    run(async {
        let (fake, servers) = restartable(vec![
            json!({"replies": [init(), list(&["note"]), {"exit": 3}]}),
            json!({"replies": [{"silent": true}]}),
            json!({"replies": [init(), list(&["note"]), says("back")]}),
        ]);
        servers.start("memory", &memory_config()).await;
        let options = CallOptions::default();
        servers
            .call_tool("memory", "note", json!({}), &options)
            .await;
        fake.begin_session();

        give_up_on(servers.call_tool("memory", "note", json!({}), &options)).await;
        assert_eq!(servers.list()[0].status, "idle");

        fake.begin_session();
        let next = servers
            .call_tool("memory", "note", json!({}), &options)
            .await;
        assert_eq!(next.text.as_deref(), Some("back"), "{next:?}");
    });
}

#[test]
fn a_stopped_server_is_never_started_by_a_call() {
    run(async {
        let (fake, servers) = restartable(vec![
            json!({"replies": [init(), list(&["note"]), {"exit": 3}]}),
            json!({"replies": [init(), list(&["note"]), says("never")]}),
        ]);
        servers.start("memory", &memory_config()).await;
        let options = CallOptions::default();
        servers
            .call_tool("memory", "note", json!({}), &options)
            .await;
        fake.begin_session();

        servers.stop("memory").await;
        assert!(servers.list().is_empty());
        let next = servers
            .call_tool("memory", "note", json!({}), &options)
            .await;

        assert_eq!(
            next.error.as_deref(),
            Some("The memory server is not running.")
        );
        assert_eq!(count(&fake, "initialize"), 1);
    });
}

#[test]
fn a_restart_that_hangs_holds_up_no_other_server_and_ends_when_stopped() {
    run(async {
        let (fake, servers) = restartable(vec![
            json!({"replies": [init(), list(&["note"]), {"exit": 3}]}),
            json!({"replies": [init(), list(&["ping"])]}),
            json!({"replies": [{"method": "initialize", "silent": true}, says("pong")]}),
        ]);
        let options = CallOptions::default();
        servers.start("memory", &memory_config()).await;
        servers
            .call_tool("memory", "note", json!({}), &options)
            .await;
        fake.begin_session();
        servers.start("docs", &remote_config()).await;
        fake.begin_session();

        let soon = Duration::from_secs(1);
        let meanwhile = async {
            tokio::time::sleep(Duration::from_millis(1)).await;
            let answer = servers.call_tool("docs", "ping", json!({}), &options);
            let answer = tokio::time::timeout(soon, answer).await;
            tokio::time::timeout(soon, servers.stop("memory"))
                .await
                .expect("a stop must not wait for the restart");
            answer.expect("another server must answer during the restart")
        };
        let (first, second, answer) = tokio::join!(
            servers.call_tool("memory", "note", json!({}), &options),
            servers.call_tool("memory", "note", json!({}), &options),
            meanwhile,
        );

        assert_eq!(answer.text.as_deref(), Some("pong"));
        let stopped = "The memory server had stopped and could not be started again: The memory server was stopped.";
        assert_eq!(first.error.as_deref(), Some(stopped));
        assert_eq!(second.error.as_deref(), Some(stopped));
        // Each server once, and one restart for the two calls.
        assert_eq!(count(&fake, "initialize"), 3);
        let listed: Vec<String> = servers.list().into_iter().map(|state| state.id).collect();
        assert_eq!(listed, ["docs"]);
    });
}

#[test]
fn a_stop_ends_a_start_that_waits_for_its_package_and_the_next_start_uses_the_whole_one() {
    run(async {
        let fake = Fake::new(vec![session(json!({"replies": [init(), list(&["note"])]}))]);
        fake.begin_session();
        let provisioner = FakeProvisioner::new(true, true, &[]);
        let hold = Arc::new(tokio::sync::Notify::new());
        let state = Arc::clone(&provisioner.state);
        state.lock().expect("state").hold = Some(Arc::clone(&hold));
        let servers = Servers::new(
            FakeHttp { fake: fake.clone() },
            FakeLauncher { fake: fake.clone() },
            Arc::new(Recorder::default()),
            ports(provisioner),
        );
        let config = memory_config();
        let moment = || tokio::time::sleep(Duration::from_millis(1));

        let (given_up, ()) = tokio::join!(servers.start("memory", &config), async {
            moment().await;
            tokio::time::timeout(Duration::from_secs(1), servers.stop("memory"))
                .await
                .expect("a stop must not wait for the install");
        });
        assert_eq!(
            given_up.error.as_deref(),
            Some("The memory server was stopped.")
        );

        // The install is still running, and its files are there before it is done.
        let half = MEMORY_PACKAGE.to_owned();
        state.lock().expect("state").installed.push(half);
        let (started, ()) = tokio::join!(servers.start("memory", &config), async {
            moment().await;
            assert_eq!(count(&fake, "initialize"), 0, "a half package was started");
            hold.notify_one();
        });
        assert_eq!(started.status, "ready", "{started:?}");
        assert_eq!(state.lock().expect("state").installs.len(), 1);
    });
}
