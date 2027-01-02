use super::*;
use crate::net::{NetError, Request, Response};
use crate::ports::{BoxFuture, Clock, MemoryVault, Provisioner};
use crate::provision::InstallCommand;
use std::future::{Future, ready};

#[derive(Clone)]
struct Offline;

impl Http for Offline {
    fn send(&self, _request: Request) -> impl Future<Output = Result<Response, NetError>> + Send {
        ready(Err(NetError::Failed("offline".to_owned())))
    }
}

struct Nothing;

impl Log for Nothing {
    fn line(&self, _level: Level, _scope: &str, _message: &str, _data: Value) {}
}

struct NoPackages;

impl Provisioner for NoPackages {
    fn ready(&self) -> bool {
        false
    }

    fn install_command(&self, _package: &str) -> Option<InstallCommand> {
        None
    }

    fn entry_point(&self, _package: &str) -> Option<String> {
        None
    }

    fn install(&self, _command: &InstallCommand) -> BoxFuture<'_, Result<(), String>> {
        Box::pin(ready(Err(String::new())))
    }
}

struct Zero;

impl Clock for Zero {
    fn now_ms(&self) -> f64 {
        0.0
    }
}

struct NoProcess;

impl Process for NoProcess {
    fn write_line(&self, _line: String) -> bool {
        false
    }

    fn next_event(&self) -> impl Future<Output = crate::process::Event> + Send {
        std::future::pending()
    }

    fn stop(&self) {}
}

struct NoLauncher;

impl Launcher for NoLauncher {
    type Process = NoProcess;

    fn program_name(&self) -> String {
        "none".to_owned()
    }

    fn spawn(
        &self,
        _args: &[String],
        _env: &serde_json::Map<String, Value>,
    ) -> Result<NoProcess, String> {
        Err("no processes in tests".to_owned())
    }
}

#[tokio::test]
async fn listing_and_stopping_proceed_while_a_call_is_in_flight() {
    let ports = Ports {
        vault: Arc::new(MemoryVault::default()),
        sign_outs: Arc::default(),
        provisioner: Arc::new(NoPackages),
        clock: Arc::new(Zero),
    };
    let servers = Servers::new(Offline, NoLauncher, Arc::new(Nothing), ports);
    let config = ServerConfig {
        command: Some("fake".to_owned()),
        ..ServerConfig::default()
    };
    servers.table().live.push(Live {
        id: "fake".to_owned(),
        launch: Arc::new(Launch {
            definition: direct_definition("fake", &config).expect("it names a program"),
            config,
        }),
        tools: Arc::new(Mutex::new(vec![json!({"name": "slow"})])),
        health: None,
        tools_changed: Arc::new(Notify::new()),
        link: Arc::new(Link::Gate(Arc::new(Notify::new()))),
        stopped: tokio::sync::watch::channel(false).0,
    });

    let handle = servers.link("fake").expect("the fake server is running");
    let options = CallOptions::default();
    let call = handle.call_tool("slow", json!({}), &options);
    let meanwhile = async {
        tokio::task::yield_now().await;
        assert_eq!(servers.list().len(), 1);
        assert!(servers.stop("fake").await);
    };

    let (outcome, ()) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(call, meanwhile)
    })
    .await
    .expect("listing and stopping must not wait for the call");
    assert!(!outcome.success);
}

/// A remote server that answers as long as its switch is on.
#[derive(Clone, Default)]
struct Switched {
    on: Arc<std::sync::atomic::AtomicBool>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Http for Switched {
    fn send(&self, request: Request) -> impl Future<Output = Result<Response, NetError>> + Send {
        let asked: Value =
            serde_json::from_str(request.body.as_deref().unwrap_or("null")).expect("json");
        let method = asked["method"].as_str().unwrap_or_default().to_owned();
        self.asked.lock().expect("the list").push(method);
        if !self.on.load(std::sync::atomic::Ordering::SeqCst) {
            return ready(Err(NetError::Refused));
        }
        let result = json!({"capabilities": {}, "tools": [{"name": "dig"}]});
        ready(Ok(Response {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: json!({"jsonrpc": "2.0", "id": asked["id"], "result": result}).to_string(),
        }))
    }
}

#[tokio::test]
async fn a_remote_server_is_asked_again_whether_it_answers() {
    let ports = Ports {
        vault: Arc::new(MemoryVault::default()),
        sign_outs: Arc::default(),
        provisioner: Arc::new(NoPackages),
        clock: Arc::new(Zero),
    };
    let http = Switched::default();
    let servers = Servers::new(http.clone(), NoLauncher, Arc::new(Nothing), ports);
    let config = ServerConfig {
        url: Some("https://tools.example/mcp".to_owned()),
        ..ServerConfig::default()
    };
    let turn = |on| http.on.store(on, std::sync::atomic::Ordering::SeqCst);
    let refused = Some("Nothing answers at that address.");

    let state = servers.reach("docs", &config).await;
    assert_eq!((state.status, state.error.as_deref()), ("error", refused));

    turn(true);
    assert_eq!(servers.reach("docs", &config).await.status, "ready");

    // Gone since: it says so, and stays listed for the next call.
    turn(false);
    let state = servers.reach("docs", &config).await;
    assert_eq!((state.status, state.error.as_deref()), ("error", refused));
    assert_eq!(servers.list().len(), 1);

    turn(true);
    http.asked.lock().expect("the list").clear();
    assert_eq!(servers.reach("docs", &config).await.status, "ready");
    assert_eq!(*http.asked.lock().expect("the list"), ["tools/list"]);
}

/// A remote server whose tool answers with more than is read.
#[derive(Clone)]
struct TooMuch;

impl Http for TooMuch {
    fn send(&self, request: Request) -> impl Future<Output = Result<Response, NetError>> + Send {
        let asked: Value =
            serde_json::from_str(request.body.as_deref().unwrap_or("null")).expect("json");
        let result = match asked["method"].as_str() {
            Some("tools/call") => return ready(Err(NetError::TooLarge)),
            Some("tools/list") => json!({"tools": [{"name": "large"}]}),
            _ => json!({"capabilities": {}}),
        };
        ready(Ok(Response {
            status: 200,
            headers: vec![("content-type".to_owned(), "application/json".to_owned())],
            body: json!({"jsonrpc": "2.0", "id": asked["id"], "result": result}).to_string(),
        }))
    }
}

#[tokio::test]
async fn a_remote_answer_over_the_limit_names_the_server_and_the_limit() {
    let ports = Ports {
        vault: Arc::new(MemoryVault::default()),
        sign_outs: Arc::default(),
        provisioner: Arc::new(NoPackages),
        clock: Arc::new(Zero),
    };
    let servers = Servers::new(TooMuch, NoLauncher, Arc::new(Nothing), ports);
    let config = ServerConfig {
        url: Some("https://tools.example/mcp".to_owned()),
        ..ServerConfig::default()
    };
    assert_eq!(servers.start("docs", &config).await.status, "ready");
    let outcome = servers
        .call_tool("docs", "large", json!({}), &CallOptions::default())
        .await;
    assert_eq!(
        outcome.error.as_deref(),
        Some(
            "The docs server's answer is larger than 32 MB, the most Draggy reads from one answer."
        )
    );
}
