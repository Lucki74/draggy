//! The ports a turn needs besides the model and the tools: the editor that answers questions, the event log, the
//! skills on disk, and stand-ins for the engine, ids and the clock, which a turn against a provider does not use.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;
use std::time::Instant;

use draggy_agent::agent_loop::{
    ApprovalAnswer, ApprovalRequest, Clock, DraggyRef, Engine, FixedContext, IdSource, MessageRefs,
    PlanItem, ToolCall, TurnEvent, TurnHost, TurnObserver,
};
use draggy_agent::hooks::{HookDecision, HookEvent};
use draggy_agent::permissions::Grant;
use draggy_agent::resume::SearchStep;
use draggy_agent::skills::{LoadedSkill, SkillLookup, SkillReader, SkillSource};
use draggy_agent::task_manager::Message;
use draggy_agent_tools::skills::FsSkillSource;
use serde_json::Value;

use crate::hooks::Hooks;
use crate::stream::{Event, Sink};

/// How often a wait that cannot see a stop, on the network or the editor, looks for one.
pub const STOP_POLL: Duration = Duration::from_millis(50);

/// Whoever answers a turn's permission questions: the editor.
pub trait Asker {
    /// `remembers` says whether an "always" may be offered. `None` means nobody could be asked, which refuses.
    fn ask(&mut self, request: &ApprovalRequest, remembers: bool) -> Option<ApprovalAnswer>;

    /// A grant the answer made for good, which the asker may keep for later turns.
    fn on_grant(&mut self, _grant: &Grant) {}
}

/// The loop's host: asks through an `Asker` and logs every question with its answer.
pub struct Host {
    sink: Rc<Sink>,
    asker: Box<dyn Asker>,
    /// Tools that run commands. Their questions offer no "always", since command prefixes cannot be read safely yet.
    commands: Vec<String>,
    /// Tools of the editor's MCP servers. No "always" either: what such a tool does is only the server's word.
    server_tools: Vec<String>,
    /// Where those commands run, for their questions: the engine's reason says the user's computer either way.
    place: &'static str,
    /// The plan as the model last wrote it, so a later pass of the turn sees it unchanged.
    plan: Option<Vec<PlanItem>>,
    hooks: Hooks,
}

impl Host {
    pub fn new(
        sink: Rc<Sink>,
        asker: Box<dyn Asker>,
        commands: Vec<String>,
        server_tools: Vec<String>,
        place: &'static str,
        hooks: Hooks,
    ) -> Self {
        Self {
            sink,
            asker,
            commands,
            server_tools,
            place,
            plan: None,
            hooks,
        }
    }
}

impl TurnHost for Host {
    fn text(&self, key: &str) -> String {
        key.to_owned()
    }

    /// Always true: a refusal for want of someone to ask goes through `request_approval`, so the log shows it.
    fn can_ask(&self) -> bool {
        true
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let command = self.commands.contains(&request.tool);
        let remembers = !command && !self.server_tools.contains(&request.tool);
        let mut request = request.clone();
        if command {
            request.reason = format!(
                "This runs a command {}, so you are asked first.",
                self.place
            );
        }
        let request = &request;
        let answer = self.asker.ask(request, remembers);
        self.sink.emit(&Event::PermissionRequest {
            allowed: !matches!(answer, Some(ApprovalAnswer::No) | None),
        });
        answer
    }

    fn on_grant(&mut self, grant: &Grant) {
        self.asker.on_grant(grant);
    }

    fn run_tool_hook(
        &mut self,
        event: HookEvent,
        tool: &str,
        input: &Value,
        response: Option<&str>,
    ) -> HookDecision {
        self.hooks
            .run(event, Some(tool), Some(input), response, None)
    }

    fn run_lifecycle_hook(&mut self, event: HookEvent, stop_hook_active: bool) -> HookDecision {
        self.hooks
            .run(event, None, None, None, Some(stop_hook_active))
    }

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        self.plan.clone()
    }

    fn on_plan(&mut self, items: &[PlanItem]) {
        self.plan = Some(items.to_vec());
    }
}

/// Turns the loop's tool hooks into log lines. The timeline snapshots are the app's, and are dropped.
pub struct Observer {
    pub sink: Rc<Sink>,
    /// Whether each call the tools ran failed, oldest first. A refusal never ran, so it takes none.
    pub failed: Rc<RefCell<VecDeque<bool>>>,
    /// What the session-start hooks said, once they ran.
    pub start_context: Option<String>,
    pub so_far: SoFar,
}

/// What a turn wrote and gathered so far, which is all that is left of one that fails.
#[derive(Default)]
pub struct SoFar {
    pub text: String,
    pub steps: Vec<SearchStep>,
    pub tool_results: Vec<String>,
}

impl TurnObserver for Observer {
    fn on_events(&mut self, events: &[TurnEvent]) {
        for event in events {
            match event {
                TurnEvent::StartContext(context) => self.start_context = Some(context.clone()),
                TurnEvent::Patch(patch) => {
                    self.so_far.text.clone_from(&patch.text_content);
                    self.so_far.steps.clone_from(&patch.steps);
                }
                TurnEvent::Steps(steps) => self.so_far.steps.clone_from(steps),
                _ => {}
            }
        }
    }

    fn on_tool_call(&mut self, call: &ToolCall) {
        self.sink.emit(&Event::ToolCall {
            name: call.name.clone(),
            arguments: call.arguments.clone(),
        });
    }

    fn on_tool_result(&mut self, _call: &ToolCall, result: &str) {
        self.so_far.tool_results.push(result.to_owned());
        self.sink.emit(&Event::ToolResult {
            output: result.to_owned(),
            failed: self.failed.borrow_mut().pop_front().unwrap_or(false),
        });
    }
}

/// A provider's model has no local engine; the loop still asks for a window, which only sizes its estimates.
pub struct NoEngine;

impl Engine for NoEngine {
    fn context_size(
        &mut self,
        _model: &str,
        _chars: i64,
        max_context: Option<i64>,
        _fixed: Option<FixedContext>,
    ) -> i64 {
        max_context.unwrap_or(0)
    }

    fn is_loaded_at(&mut self, _model: &str, _num_ctx: i64, _exact: bool) -> Option<bool> {
        None
    }

    fn start(&mut self, _model: &str, _num_ctx: i64, _exact: bool) -> Result<(), String> {
        Ok(())
    }

    fn gpu_percent(&mut self, _model: &str) -> Option<f64> {
        None
    }
}

/// The switched-on skills on disk, for a message that starts with a skill's slash command.
pub struct FsSkillReader(pub FsSkillSource);

impl SkillReader for FsSkillReader {
    fn read(&mut self, workspace_id: &str, id: &str) -> Option<LoadedSkill> {
        match self.0.lookup(workspace_id, id, None) {
            SkillLookup::Found { skill, .. } => Some(skill),
            SkillLookup::Missing { .. } => None,
        }
    }
}

/// These requests carry no message references, so the reference is the id alone.
pub struct PlainRefs;

impl MessageRefs for PlainRefs {
    fn reference(&mut self, message: &Message) -> DraggyRef {
        DraggyRef {
            id: message.id.clone(),
            hash: String::new(),
        }
    }
}

/// Step ids, counted from one.
#[derive(Default)]
pub struct Counter(u64);

impl IdSource for Counter {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("s{}", self.0)
    }
}

/// Milliseconds since the turn started.
pub struct Elapsed(pub Instant);

impl Clock for Elapsed {
    fn now_ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }

    fn wall_ms(&self) -> f64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0
    }
}
