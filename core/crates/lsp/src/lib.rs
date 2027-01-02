//! Diagnostics from language servers: after an edit the agent hears about type errors in the files it touched,
//! without running a build. Servers are found on PATH and started hidden, one per language and project folder, and
//! stopped once idle.

pub mod client;
pub mod servers;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use serde::Serialize;
use serde_json::Value;
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub use client::Client;
pub use servers::{SERVERS, Server};

/// How long an edit waits for diagnostics.
pub const EDIT_TIMEOUT: Duration = Duration::from_secs(3);
/// How long `lsp_diagnostics` waits, since the model asked for them.
pub const TOOL_TIMEOUT: Duration = Duration::from_secs(10);
/// A server nobody asked for this long is stopped.
pub const IDLE_STOP: Duration = Duration::from_secs(10 * 60);
/// A server that failed to start is not tried again for this long.
const RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
/// The most diagnostics a tool result carries.
pub const MAX_REPORTED: usize = 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Error,
    Warning,
    Info,
    Hint,
}

impl Severity {
    fn from_lsp(value: Option<i64>) -> Self {
        match value {
            Some(2) => Self::Warning,
            Some(3) => Self::Info,
            Some(4) => Self::Hint,
            // The protocol leaves a missing severity to the client; an error is the safe reading.
            _ => Self::Error,
        }
    }

    fn word(self) -> &'static str {
        match self {
            Self::Error => "error",
            Self::Warning => "warning",
            Self::Info => "info",
            Self::Hint => "hint",
        }
    }
}

/// One problem a language server found, with 1-based line and column.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Diagnostic {
    pub path: PathBuf,
    pub line: u32,
    pub column: u32,
    pub severity: Severity,
    pub message: String,
    pub code: Option<String>,
    pub source: String,
}

impl Diagnostic {
    pub(crate) fn from_lsp(path: &Path, server: &str, raw: &Value) -> Option<Self> {
        let start = raw.get("range")?.get("start")?;
        let number = |value: Option<&Value>| value.and_then(Value::as_u64).unwrap_or(0) as u32 + 1;
        let code = match raw.get("code") {
            Some(Value::String(code)) => Some(code.clone()),
            Some(Value::Number(code)) => Some(code.to_string()),
            _ => None,
        };
        Some(Self {
            path: path.to_path_buf(),
            line: number(start.get("line")),
            column: number(start.get("character")),
            severity: Severity::from_lsp(raw.get("severity").and_then(Value::as_i64)),
            message: raw.get("message")?.as_str()?.trim().to_owned(),
            code,
            source: raw
                .get("source")
                .and_then(Value::as_str)
                .unwrap_or(server)
                .to_owned(),
        })
    }
}

/// The lines a tool result carries: errors, and warnings when asked, sorted by file and line, at most `cap`,
/// paths relative to `root`. None when there is nothing to report.
pub fn report(
    diagnostics: &[Diagnostic],
    root: &Path,
    warnings: bool,
    cap: usize,
) -> Option<String> {
    let mut shown: Vec<&Diagnostic> = diagnostics
        .iter()
        .filter(|found| {
            found.severity == Severity::Error || (warnings && found.severity == Severity::Warning)
        })
        .collect();
    if shown.is_empty() {
        return None;
    }
    shown.sort_by(|a, b| {
        (&a.path, a.line, a.column, a.severity).cmp(&(&b.path, b.line, b.column, b.severity))
    });
    shown.dedup_by(|a, b| {
        a.path == b.path && a.line == b.line && a.column == b.column && a.message == b.message
    });
    let total = shown.len();
    let mut lines: Vec<String> = shown
        .iter()
        .take(cap)
        .map(|found| {
            let path = found.path.strip_prefix(root).unwrap_or(&found.path);
            let code = found
                .code
                .as_deref()
                .map(|code| format!(" [{code}]"))
                .unwrap_or_default();
            // A message may span lines; the first carries the point.
            let message = found.message.lines().next().unwrap_or_default();
            format!(
                "{}:{}:{} {}{code}: {message} ({})",
                path.display().to_string().replace('\\', "/"),
                found.line,
                found.column,
                found.severity.word(),
                found.source
            )
        })
        .collect();
    if total > cap {
        lines.push(format!("...and {} more.", total - cap));
    }
    Some(lines.join("\n"))
}

/// The heading a tool result puts before the report.
pub const EDIT_HEADING: &str = "Language server diagnostics for the files just changed:";
/// What an edit's result says when the server gave no answer, since silence reads as "no errors".
pub const EDIT_NOT_CHECKED: &str =
    "Not checked for errors: the language server did not answer in time.";

/// The files of one check that go to one server.
type Files<'a> = Vec<&'a (PathBuf, String)>;

/// How far a server for one project folder got.
#[derive(Clone)]
enum Stage {
    Starting,
    Running(Arc<Client>),
    Failed(Instant),
}

/// A server for one project folder. It starts on a task of its own, so whoever asked for it can stop waiting.
struct Slot {
    stage: watch::Receiver<Stage>,
    start: JoinHandle<()>,
}

impl Slot {
    fn start(server: &'static Server, program: PathBuf, root: PathBuf) -> Self {
        let (tell, stage) = watch::channel(Stage::Starting);
        let start = tokio::spawn(async move {
            let started = match Client::start(server, &program, &root).await {
                Ok(client) => Stage::Running(client),
                Err(error) => {
                    tracing::warn!(server = server.id, %error, "language server did not start");
                    Stage::Failed(Instant::now())
                }
            };
            tell.send_replace(started);
        });
        Self { stage, start }
    }

    /// Whether to go on with this server, or with its failure, and not to start another one.
    fn holds(&self) -> bool {
        match &*self.stage.borrow() {
            Stage::Starting => !self.start.is_finished(),
            Stage::Running(client) => !client.stopped(),
            Stage::Failed(at) => at.elapsed() < RETRY_AFTER,
        }
    }

    fn stale(&self, idle: Duration) -> bool {
        matches!(&*self.stage.borrow(), Stage::Running(client) if client.idle_for() >= idle || client.stopped())
    }

    /// Ends the server. One that is still starting is killed with its task.
    async fn stop(self) {
        self.start.abort();
        let _ = self.start.await;
        let stage = self.stage.borrow().clone();
        if let Stage::Running(client) = stage {
            client.stop().await;
        }
    }
}

type Slots = HashMap<(PathBuf, &'static str), Slot>;

/// Language servers per project folder and language, started on first use.
#[derive(Default)]
pub struct Manager {
    slots: Mutex<Slots>,
    programs: Mutex<HashMap<&'static str, Option<PathBuf>>>,
}

/// What the servers said within the timeout. A file without an answer may still have problems.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Checked {
    pub diagnostics: Vec<Diagnostic>,
    pub unanswered: Vec<PathBuf>,
}

/// How a check runs: the sandbox keeps servers that run the project's own code from starting on this computer.
#[derive(Debug, Clone, Copy)]
pub struct Check {
    pub sandboxed: bool,
    pub timeout: Duration,
}

impl Manager {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn program(&self, server: &'static Server) -> Option<PathBuf> {
        self.programs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .entry(server.id)
            .or_insert_with(|| servers::find_on_path(server.program))
            .clone()
    }

    /// Whether a server on this computer would check `path`.
    pub fn covers(&self, path: &Path, sandboxed: bool) -> bool {
        Server::for_path(path).is_some_and(|server| {
            !(sandboxed && server.runs_project_code) && self.program(server).is_some()
        })
    }

    /// Forgets where servers were found, so one installed since is picked up.
    pub fn rescan(&self) {
        self.programs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
    }

    fn slots(&self) -> MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The running server for `root`, started when there is none. None when it failed, or is not up by the deadline: it
    /// goes on starting then, for the next check.
    async fn client(
        &self,
        root: &Path,
        server: &'static Server,
        deadline: Instant,
    ) -> Option<Arc<Client>> {
        let program = self.program(server)?;
        let mut stage = {
            let mut slots = self.slots();
            let key = (root.to_path_buf(), server.id);
            if !slots.get(&key).is_some_and(Slot::holds) {
                let slot = Slot::start(server, program, root.to_path_buf());
                slots.insert(key.clone(), slot);
            }
            slots.get(&key)?.stage.clone()
        };
        let settled = stage.wait_for(|stage| !matches!(stage, Stage::Starting));
        match &*tokio::time::timeout_at(deadline.into(), settled)
            .await
            .ok()?
            .ok()?
        {
            Stage::Running(client) => Some(client.clone()),
            _ => None,
        }
    }

    /// Sends each file's text to its language server and collects what the servers report, within the timeout.
    /// Files with no server or one held back by the sandbox are skipped; a missing or silent server leaves its
    /// files unanswered.
    pub async fn check(&self, root: &Path, files: &[(PathBuf, String)], check: Check) -> Checked {
        let deadline = Instant::now() + check.timeout;
        let idle = self.take_idle(IDLE_STOP);
        if !idle.is_empty() {
            // Stopping one can take seconds, which this check does not wait for.
            tokio::spawn(stop(idle));
        }
        let mut by_server: HashMap<&'static str, (&'static Server, Files<'_>)> = HashMap::new();
        for file in files {
            let Some(server) = Server::for_path(&file.0) else {
                continue;
            };
            if check.sandboxed && server.runs_project_code {
                continue;
            }
            by_server
                .entry(server.id)
                .or_insert((server, Vec::new()))
                .1
                .push(file);
        }
        let mut checked = Checked::default();
        for (server, files) in by_server.into_values() {
            let Some(client) = self.client(root, server, deadline).await else {
                checked
                    .unanswered
                    .extend(files.iter().map(|(path, _)| path.clone()));
                continue;
            };
            let answer = client.check(&files, deadline).await;
            checked.diagnostics.extend(answer.diagnostics);
            checked.unanswered.extend(answer.unanswered);
        }
        checked
    }

    /// Takes out the servers nobody used for `idle`, for the caller to stop.
    fn take_idle(&self, idle: Duration) -> Vec<Slot> {
        self.slots()
            .extract_if(|_, slot| slot.stale(idle))
            .map(|(_, slot)| slot)
            .collect()
    }

    /// Stops every server, also those still starting.
    pub async fn stop_all(&self) {
        let all: Vec<Slot> = self.slots().drain().map(|(_, slot)| slot).collect();
        stop(all).await;
    }
}

async fn stop(slots: Vec<Slot>) {
    for slot in slots {
        slot.stop().await;
    }
}

#[cfg(all(test, unix))]
mod starting;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn found(path: &str, line: u32, severity: Severity, message: &str) -> Diagnostic {
        Diagnostic {
            path: PathBuf::from("/p").join(path),
            line,
            column: 1,
            severity,
            message: message.to_owned(),
            code: None,
            source: "ts".to_owned(),
        }
    }

    #[test]
    fn a_diagnostic_reads_from_the_protocol() {
        let raw = json!({
            "range": {"start": {"line": 2, "character": 4}, "end": {"line": 2, "character": 9}},
            "severity": 1, "code": 2322, "source": "typescript",
            "message": "Type 'string' is not assignable to type 'number'.\n  more",
        });
        let found = Diagnostic::from_lsp(Path::new("/p/a.ts"), "typescript-language-server", &raw)
            .expect("parsed");
        assert_eq!(
            (found.line, found.column, found.severity),
            (3, 5, Severity::Error)
        );
        assert_eq!(found.code.as_deref(), Some("2322"));
        assert_eq!(found.source, "typescript");
    }

    #[test]
    fn a_report_keeps_errors_sorted_and_capped() {
        let all = [
            found("b.ts", 9, Severity::Error, "late"),
            found("a.ts", 3, Severity::Warning, "unused"),
            found("a.ts", 2, Severity::Error, "first\nsecond line"),
            found("a.ts", 2, Severity::Error, "first\nsecond line"),
            found("c.ts", 1, Severity::Error, "third"),
        ];
        assert_eq!(
            report(&all, Path::new("/p"), false, 2).as_deref(),
            Some("a.ts:2:1 error: first (ts)\nb.ts:9:1 error: late (ts)\n...and 1 more.")
        );
        assert_eq!(
            report(&all[1..2], Path::new("/p"), true, 5).as_deref(),
            Some("a.ts:3:1 warning: unused (ts)")
        );
        assert_eq!(report(&all[1..2], Path::new("/p"), false, 5), None);
    }
}
