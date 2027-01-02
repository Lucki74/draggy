//! Starting the switched-on servers when the app opens. Everything runs on paused time.

mod client_support;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use client_support::{Fake, FakeHttp, FakeProvisioner, Recorder, ports};
use draggy_mcp::definition::ServerConfig;
use draggy_mcp::process::{Event, Launcher, Process};
use draggy_mcp::server::{HANDSHAKE_TIMEOUT, Servers};
use serde_json::{Map, Value, json};
use tokio::sync::{Mutex as AsyncMutex, mpsc};
use tokio::time::Instant;

/// How long the program named `slow` takes to answer. The one named `mute` never does.
const SLOW: Duration = Duration::from_secs(1);

/// The programs that are still in their handshake now, and the most there ever were.
#[derive(Default)]
struct Starting {
    now: AtomicUsize,
    most: AtomicUsize,
}

struct ByName(Arc<Starting>);

impl Launcher for ByName {
    type Process = Named;

    fn program_name(&self) -> String {
        "test".to_owned()
    }

    fn spawn(&self, args: &[String], _env: &Map<String, Value>) -> Result<Named, String> {
        self.spawn_program(&args[0], &[], &Map::new(), None)
    }

    fn spawn_program(
        &self,
        program: &str,
        _args: &[String],
        _env: &Map<String, Value>,
        _cwd: Option<&str>,
    ) -> Result<Named, String> {
        let now = self.0.now.fetch_add(1, Ordering::SeqCst) + 1;
        self.0.most.fetch_max(now, Ordering::SeqCst);
        let (events, receiver) = mpsc::unbounded_channel();
        Ok(Named {
            program: program.to_owned(),
            starting: self.0.clone(),
            events,
            receiver: AsyncMutex::new(receiver),
        })
    }
}

struct Named {
    program: String,
    starting: Arc<Starting>,
    events: mpsc::UnboundedSender<Event>,
    receiver: AsyncMutex<mpsc::UnboundedReceiver<Event>>,
}

impl Process for Named {
    fn write_line(&self, line: String) -> bool {
        let asked: Value = serde_json::from_str(&line).expect("a message");
        let result = match asked["method"].as_str() {
            Some("initialize") => json!({"protocolVersion": "2025-06-18", "capabilities": {}}),
            Some("tools/list") => {
                self.starting.now.fetch_sub(1, Ordering::SeqCst);
                json!({"tools": [{"name": "work"}]})
            }
            _ => return true,
        };
        if self.program == "mute" {
            return true;
        }
        let answer = json!({"jsonrpc": "2.0", "id": asked["id"], "result": result});
        let events = self.events.clone();
        let takes = match asked["method"].as_str() {
            Some("initialize") if self.program == "slow" => SLOW,
            _ => Duration::ZERO,
        };
        tokio::spawn(async move {
            tokio::time::sleep(takes).await;
            let _ = events.send(Event::Stdout(format!("{answer}\n")));
        });
        true
    }

    async fn next_event(&self) -> Event {
        let next = self.receiver.lock().await.recv().await;
        next.unwrap_or(Event::Exited(None))
    }

    fn stop(&self) {
        let _ = self.events.send(Event::Exited(Some(0)));
    }
}

fn servers(starting: &Arc<Starting>) -> Servers<FakeHttp, ByName> {
    Servers::new(
        FakeHttp {
            fake: Fake::new(Vec::new()),
        },
        ByName(starting.clone()),
        Arc::new(Recorder::default()),
        ports(FakeProvisioner::new(true, true, &[])),
    )
}

/// One server per program, with the program's name and its place as its id.
fn configs(programs: &[&str]) -> Vec<(String, ServerConfig)> {
    let config = |program: &str| ServerConfig {
        command: Some(program.to_owned()),
        ..Default::default()
    };
    programs
        .iter()
        .enumerate()
        .map(|(at, program)| (format!("{program}-{at}"), config(program)))
        .collect()
}

#[tokio::test(start_paused = true)]
async fn a_server_that_never_answers_does_not_hold_up_the_rest() {
    let servers = servers(&Arc::default());
    let began = Instant::now();
    let seen = Mutex::new(Vec::new());

    servers
        .start_all(&configs(&["mute", "quick", "quick"]), || {
            let mut up: Vec<String> = servers.list().into_iter().map(|state| state.id).collect();
            up.sort();
            seen.lock().unwrap().push((began.elapsed(), up));
        })
        .await;

    let seen = seen.into_inner().unwrap();
    assert_eq!(seen.len(), 3, "one look after each server: {seen:?}");
    assert_eq!(seen[0].1.len(), 1, "{seen:?}");
    assert_eq!(seen[1].1, ["quick-1", "quick-2"]);
    assert!(seen[1].0 < SLOW, "{seen:?}");
    assert!(seen[2].0 >= HANDSHAKE_TIMEOUT, "{seen:?}");
    assert_eq!(seen[2].1, ["quick-1", "quick-2"]);
}

#[tokio::test(start_paused = true)]
async fn only_a_few_servers_start_at_the_same_time() {
    let starting = Arc::new(Starting::default());
    let servers = servers(&starting);
    let began = Instant::now();

    servers.start_all(&configs(&["slow"; 10]), || {}).await;

    assert_eq!(servers.list().len(), 10);
    assert_eq!(starting.most.load(Ordering::SeqCst), 4);
    assert!(began.elapsed() < SLOW * 4, "{:?}", began.elapsed());
}

#[tokio::test(start_paused = true)]
async fn servers_are_listed_in_the_order_they_were_given() {
    let servers = servers(&Arc::default());

    servers
        .start_all(&configs(&["slow", "quick", "slow", "quick"]), || {})
        .await;

    let listed: Vec<String> = servers.list().into_iter().map(|state| state.id).collect();
    assert_eq!(listed, ["slow-0", "quick-1", "slow-2", "quick-3"]);
}
