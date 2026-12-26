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
        link: Arc::new(tokio::sync::Mutex::new(Link::Gate(Arc::new(
            tokio::sync::Notify::new(),
        )))),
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
