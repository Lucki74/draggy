//! The tools a headless run offers: the file tools, `run_command` and read-only git, over `draggy-tools`.
//! Names, descriptions and schemas come from `shared/tools/cli.json`, which a vitest test holds to the app's.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use draggy_agent::agent_loop::{ToolContext, ToolRuntime};
use draggy_agent::permissions::ToolAnnotations;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent::tool_channel::ToolDefinition;
use draggy_tools::files::{
    Checkpoint, CheckpointStore, ContentKind, FileOps, NewCheckpoint, Recycler, StoreError,
    content_hash,
};
use draggy_tools::fs_guard::Guard;
use draggy_tools::git::{Git, GitError, RepoState, Status};
use draggy_tools::shell::{CommandRequest, run_command, timeout_for};
use draggy_tools::spawn::CancelToken;
use serde::Deserialize;
use serde_json::Value;
use tokio::runtime::Handle;

/// The specs the model is sent, shared with the app's TypeScript definitions.
const SPECS: &str = include_str!("../../../../shared/tools/cli.json");

/// The workspace id the file tools file everything under. The CLI has one folder, so one id.
const WORKSPACE: &str = "cli";

/// How often a running command looks for a stop.
const CANCEL_POLL: Duration = Duration::from_millis(50);

type Handler = fn(&Workspace, &Value, &CancelSignal) -> String;

/// Every tool the CLI can run. A name here without a spec in the shared file, or the reverse, fails a test.
const HANDLERS: [(&str, Handler); 6] = [
    ("read_file", read_file),
    ("write_file", write_file),
    ("edit_file", edit_file),
    ("run_command", command),
    ("git_status", git_status),
    ("git_diff", git_diff),
];

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Flags {
    read_only: bool,
    destructive: bool,
    idempotent: bool,
    open_world: bool,
    sandboxed: bool,
    executes: bool,
}

#[derive(Deserialize)]
struct SharedSpec {
    #[serde(flatten)]
    definition: ToolDefinition,
    annotations: Flags,
}

/// One tool: what the model is told, what the permission engine reads, and what runs.
#[derive(Clone)]
pub struct Tool {
    pub definition: ToolDefinition,
    pub annotations: ToolAnnotations,
    run: Handler,
}

impl Tool {
    pub fn name(&self) -> &str {
        &self.definition.function.name
    }
}

/// The shared specs joined to their handlers, in the order of the shared file.
pub fn catalog() -> Vec<Tool> {
    let specs: Vec<SharedSpec> =
        serde_json::from_str(SPECS).expect("shared/tools/cli.json is valid, a test reads it");
    specs
        .into_iter()
        .filter_map(|spec| {
            let (_, run) = HANDLERS
                .iter()
                .find(|(name, _)| *name == spec.definition.function.name)?;
            let flags = spec.annotations;
            Some(Tool {
                annotations: ToolAnnotations {
                    read_only: flags.read_only,
                    destructive: flags.destructive,
                    idempotent: flags.idempotent,
                    open_world: flags.open_world,
                    sandboxed: flags.sandboxed,
                    executes: flags.executes,
                },
                definition: spec.definition,
                run: *run,
            })
        })
        .collect()
}

/// The tools `--tools` names: `all`, `none`, or a comma list of names.
pub fn choose(list: &str) -> Result<Vec<Tool>, String> {
    todo!("{list}")
}

/// The project folder and the services the tools run on.
pub struct Workspace {
    root: PathBuf,
    files: FileOps<Checkpoints, NoRecycler, Box<dyn Fn(&str) -> Vec<PathBuf>>>,
    guard: Guard,
    git: Git,
    runtime: Handle,
}

impl Workspace {
    pub fn new(root: PathBuf, runtime: Handle) -> Self {
        let folder = root.clone();
        Self {
            files: FileOps::new(
                Guard::new([]),
                Checkpoints::default(),
                NoRecycler,
                Box::new(move |_: &str| vec![folder.clone()]),
            ),
            guard: Guard::new([]),
            git: Git::default(),
            root,
            runtime,
        }
    }
}

/// The `ToolRuntime` of a run: the chosen tools over one workspace.
pub struct CliTools {
    offered: Vec<Tool>,
    workspace: Workspace,
}

impl CliTools {
    pub fn new(offered: Vec<Tool>, workspace: Workspace) -> Self {
        Self { offered, workspace }
    }
}

impl ToolRuntime for CliTools {
    fn annotations(&self, name: &str) -> ToolAnnotations {
        todo!("{name}")
    }

    fn run(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> String {
        todo!("{name} {args} {}", ctx.cancel.is_aborted())
    }
}

/// Checkpoints held for the run only. The CLI writes nothing to the app's database, so nothing outlives the process.
#[derive(Default)]
pub struct Checkpoints {
    blobs: Mutex<BTreeMap<String, Vec<u8>>>,
    rows: Mutex<Vec<Option<NewCheckpoint>>>,
}

impl CheckpointStore for Checkpoints {
    fn keep(&self, bytes: &[u8]) -> Result<String, StoreError> {
        todo!("{}", bytes.len())
    }

    fn read(&self, hash: &str) -> Option<Vec<u8>> {
        todo!("{hash}")
    }

    fn add(&self, entry: &NewCheckpoint) -> Result<i64, StoreError> {
        todo!("{entry:?}")
    }

    fn get(&self, id: i64) -> Result<Option<Checkpoint>, StoreError> {
        todo!("{id}")
    }

    fn drop_checkpoint(&self, id: i64) -> Result<(), StoreError> {
        todo!("{id}")
    }
}

/// No CLI tool deletes, so nothing is ever recycled; a call would be a bug, and it refuses.
pub struct NoRecycler;

impl Recycler for NoRecycler {
    fn recycle(&self, path: &Path) -> io::Result<()> {
        Err(io::Error::other(format!(
            "the CLI does not delete files: {}",
            path.display()
        )))
    }
}

fn read_file(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> String {
    todo!("{} {args} {:?} {}", ws.root.display(), ContentKind::Text, content_hash(b""))
}

fn write_file(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> String {
    todo!("{} {args}", ws.root.display())
}

fn edit_file(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> String {
    todo!("{} {args}", ws.root.display())
}

fn command(ws: &Workspace, args: &Value, cancel: &CancelSignal) -> String {
    let _ = (CANCEL_POLL, timeout_for(None), CancelToken::new());
    let _: Option<CommandRequest> = None;
    let _ = run_command;
    todo!("{} {args} {}", ws.root.display(), cancel.is_aborted())
}

fn git_status(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> String {
    let _: Option<(RepoState, Status, GitError)> = None;
    todo!("{} {args} {}", ws.root.display(), ws.guard.is_readable(&ws.root))
}

fn git_diff(ws: &Workspace, args: &Value, _cancel: &CancelSignal) -> String {
    let _ = (&ws.git, &ws.runtime, &ws.files);
    todo!("{} {args}", ws.root.display())
}
