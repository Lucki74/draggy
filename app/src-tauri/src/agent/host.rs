//! The ports a turn needs besides the model, the engine and the tools: the user it asks, the words it shows, the
//! skills on disk, message references, step ids and the clock.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::{
    ApprovalAnswer, ApprovalRequest, Clock, CommandPlaces, DraggyRef, GenerationMetrics, IdSource,
    MessageRefs, PlanItem, TurnHost, Unanswered,
};
use draggy_agent::hooks::{HookDecision, HookEvent};
use draggy_agent::permissions::{Grant, PermissionMode};
use draggy_agent::prompts::CommandSandbox;
use draggy_agent::skills::{LoadedSkill, SkillLookup, SkillReader, SkillSource};
use draggy_agent::task_inbox::TaskInboxItem;
use draggy_agent::task_manager::{CancelSignal, Message};
use draggy_agent_tools::skills::FsSkillSource;
use draggy_agent_tools::{EnglishText, TextLookup};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::RunContext;
use super::events::{EventBody, EventEmitter, SandboxAsk};
use super::hooks::TurnHooks;
use super::prompts::{Deadline, PromptBroker};
use super::spend::TurnSpend;

/// The user's language: the words the window sent, English for the rest.
#[derive(Debug, Clone, Default)]
pub struct AppText(pub Arc<HashMap<String, String>>);

impl TextLookup for AppText {
    fn text(&self, key: &str) -> String {
        self.0
            .get(key)
            .cloned()
            .unwrap_or_else(|| EnglishText.text(key))
    }
}

/// Where a running turn reads what the user changed since it started.
#[derive(Clone)]
pub struct Steering {
    /// The notes added since the last pass, each handed over once.
    pub notes: Arc<dyn Fn() -> Vec<String> + Send + Sync>,
    /// The project's mode now, or None for a chat with a mode of its own.
    pub mode: Arc<dyn Fn() -> Option<PermissionMode> + Send + Sync>,
    /// The chat's plan now, which the user edits in the window. None once a newer turn has started.
    pub plan: Arc<dyn Fn() -> Option<Vec<PlanItem>> + Send + Sync>,
}

impl std::fmt::Debug for Steering {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("Steering")
    }
}

/// The person driving the turn, reached through the window.
pub struct AppTurnHost {
    pub text: AppText,
    /// Nobody is there to answer, as for a scheduled task.
    pub unattended: bool,
    pub prompts: Arc<PromptBroker>,
    pub events: EventEmitter,
    pub cancel: CancelSignal,
    /// The plan as the model last wrote it.
    pub plan: Option<Vec<PlanItem>>,
    pub steering: Option<Steering>,
    pub places: WindowPlaces,
    /// The user's and the trusted project's hooks; None runs none.
    pub hooks: Option<TurnHooks>,
    /// Takes what the chat's background tasks reported since the last pass, each item once.
    pub inbox: Option<TaskInbox>,
    /// The turn's budget and prices; without it nothing is checked or priced here.
    pub spend: Option<Arc<TurnSpend>>,
}

/// The chat's ended background tasks, as the task manager keeps them for its next turn.
pub type TaskInbox = Box<dyn FnMut() -> Vec<Value>>;

/// How long the window has to say where commands run: it reads that from what it already holds.
const PLACE_LIMIT: Duration = Duration::from_secs(10);
/// How long a sandbox setup the turn waits on or starts may take before the turn reads the place again.
const SETUP_LIMIT: Duration = Duration::from_secs(30 * 60);

/// The window's `commandPlace`, `sandboxSettled` and `setUpSandbox`, which own the sandbox's state and its setup.
pub struct WindowPlaces {
    prompts: Arc<PromptBroker>,
    events: EventEmitter,
    /// The run whose stop ends a wait.
    run_id: String,
    /// Starts every request id, so a child's never matches its parent's.
    prefix: String,
    cancel: CancelSignal,
    clock: Box<dyn Clock + Send>,
    asked: u64,
}

impl WindowPlaces {
    /// The places for a turn of `run` whose step ids start with `prefix`, stopped by `cancel`.
    pub fn new(run: &RunContext, prefix: &str, cancel: CancelSignal) -> Self {
        Self {
            prompts: Arc::clone(&run.prompts),
            events: run.events.clone(),
            run_id: run.run_id.clone(),
            prefix: prefix.to_owned(),
            cancel,
            clock: Box::new(AppClock(Instant::now())),
            asked: 0,
        }
    }

    fn ask(&mut self, ask: SandboxAsk) -> Result<Option<CommandSandbox>, Unanswered> {
        self.asked += 1;
        let id = format!("{}-sandbox-{}", self.prefix, self.asked);
        let limit = match ask {
            SandboxAsk::Place => PLACE_LIMIT,
            SandboxAsk::Settled | SandboxAsk::SetUp => SETUP_LIMIT,
        };
        let deadline = Deadline {
            clock: self.clock.as_ref(),
            limit,
        };
        let events = &self.events;
        self.prompts
            .sandbox(&self.run_id, &id, &self.cancel, deadline, || {
                events.emit(EventBody::Sandbox {
                    id: id.clone(),
                    ask,
                });
            })
    }
}

impl CommandPlaces for WindowPlaces {
    fn place(&mut self) -> Result<Option<CommandSandbox>, Unanswered> {
        self.ask(SandboxAsk::Place)
    }

    // The loop reads the place again afterwards, so an unanswered wait needs nothing more here.
    fn settled(&mut self) {
        let _ = self.ask(SandboxAsk::Settled);
    }

    fn set_up(&mut self) {
        let _ = self.ask(SandboxAsk::SetUp);
    }
}

impl TurnHost for AppTurnHost {
    fn text(&self, key: &str) -> String {
        self.text.text(key)
    }

    fn can_ask(&self) -> bool {
        !self.unattended
    }

    fn request_approval(&mut self, request: &ApprovalRequest) -> Option<ApprovalAnswer> {
        let events = &self.events;
        self.prompts
            .approval(&self.events.run_id, &request.id, &self.cancel, || {
                events.emit(EventBody::approval(request))
            })
    }

    fn on_grant(&mut self, grant: &Grant) {
        self.events.emit(EventBody::grant(grant));
    }

    fn get_plan(&mut self) -> Option<Vec<PlanItem>> {
        self.steering
            .as_ref()
            .and_then(|steering| (steering.plan)())
            .or_else(|| self.plan.clone())
    }

    fn on_plan(&mut self, items: &[PlanItem]) {
        self.plan = Some(items.to_vec());
        self.events.emit(EventBody::Plan {
            items: items.to_vec(),
        });
    }

    fn take_steering(&mut self) -> Vec<String> {
        self.steering
            .as_ref()
            .map_or_else(Vec::new, |steering| (steering.notes)())
    }

    fn permission_mode(&mut self) -> Option<PermissionMode> {
        self.steering
            .as_ref()
            .and_then(|steering| (steering.mode)())
    }

    fn check_budget(&mut self, model: &str) -> Option<String> {
        self.spend.as_ref()?.check(model, &[])
    }

    fn pass_budget(&mut self, model: &str, spent: &[GenerationMetrics]) -> Option<String> {
        self.spend.as_ref()?.pass(model, spent)
    }

    fn command_places(&mut self) -> Option<&mut dyn CommandPlaces> {
        Some(&mut self.places)
    }

    fn run_tool_hook(
        &mut self,
        event: HookEvent,
        tool: &str,
        input: &Value,
        response: Option<&str>,
    ) -> HookDecision {
        match &mut self.hooks {
            Some(hooks) => hooks.run(event, Some(tool), Some(input), response, None),
            None => HookDecision::Continue { context: None },
        }
    }

    fn take_task_inbox(&mut self) -> Vec<TaskInboxItem> {
        let Some(inbox) = &mut self.inbox else {
            return Vec::new();
        };
        inbox()
            .into_iter()
            .filter_map(|item| {
                serde_json::from_value(item)
                    .inspect_err(|error| tracing::warn!(target: "agent", %error, "an ended task could not be read"))
                    .ok()
            })
            .collect()
    }

    fn run_lifecycle_hook(&mut self, event: HookEvent, stop_hook_active: bool) -> HookDecision {
        match &mut self.hooks {
            Some(hooks) => hooks.run(event, None, None, None, Some(stop_hook_active)),
            None => HookDecision::Continue { context: None },
        }
    }
}

/// The skills a slash command may load, from `tools::skill_source`: the app's library, the user's in the data folder
/// and the project's in `.draggy/skills`, with the switches the user set.
pub struct AppSkillReader(pub FsSkillSource);

impl SkillReader for AppSkillReader {
    fn read(&mut self, workspace_id: &str, id: &str) -> Option<LoadedSkill> {
        match self.0.lookup(workspace_id, id, None) {
            SkillLookup::Found { skill, .. } => Some(skill),
            SkillLookup::Missing { .. } => None,
        }
    }
}

/// `draggyRef` of `app/src/ai/providers.ts`: the message id and a SHA-256 of its role, text and attachments.
pub struct AppMessageRefs;

impl MessageRefs for AppMessageRefs {
    fn reference(&mut self, message: &Message) -> DraggyRef {
        let attachments: Vec<[&str; 3]> = message
            .attachments
            .iter()
            .flatten()
            .map(|file| {
                [
                    file.name.as_str(),
                    file.kind.as_str(),
                    file.content.as_str(),
                ]
            })
            .collect();
        let hashed = serde_json::json!([message.role, message.content, attachments]).to_string();
        let digest = Sha256::digest(hashed.as_bytes());
        DraggyRef {
            id: message.id.clone(),
            hash: digest.iter().map(|byte| format!("{byte:02x}")).collect(),
        }
    }
}

/// Milliseconds since the run started, and the computer's own clock, read afresh as the window reads `Date.now()`.
pub struct AppClock(pub Instant);

impl Clock for AppClock {
    fn now_ms(&self) -> f64 {
        self.0.elapsed().as_secs_f64() * 1000.0
    }

    fn wall_ms(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs_f64()
            * 1000.0
    }
}

/// Step ids unique across runs: the run's id and a count.
pub struct AppIdSource {
    pub prefix: String,
    pub next: u64,
}

impl IdSource for AppIdSource {
    fn next_id(&mut self) -> String {
        self.next += 1;
        format!("{}-{}", self.prefix, self.next)
    }
}

#[cfg(test)]
mod tests {
    use draggy_agent::task_manager::Attachment;

    use super::super::events::{AgentEvent, KeptEvents};
    use super::*;

    /// Each read is an hour after the last, so every wait ends at once.
    struct Hours(std::cell::Cell<f64>);

    impl Clock for Hours {
        fn now_ms(&self) -> f64 {
            self.0.set(self.0.get() + 3_600_000.0);
            self.0.get()
        }

        fn wall_ms(&self) -> f64 {
            self.0.get()
        }
    }

    /// The window counts a running step's seconds and a retry's wait from its own `Date.now()`, which reads the
    /// computer's clock each time; so does the turn, while its durations stay on the steady clock.
    #[test]
    fn the_turn_reads_the_computer_s_clock_as_the_window_does() {
        let epoch = || {
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .expect("after 1970")
                .as_secs_f64()
                * 1000.0
        };
        let clock = AppClock(Instant::now());
        let before = epoch();
        let wall = clock.wall_ms();
        assert!(before <= wall && wall <= epoch(), "{wall}");
        let steady = clock.now_ms();
        assert!((0.0..1_000.0).contains(&steady), "{steady}");
        assert!(steady <= clock.now_ms());
    }

    #[test]
    fn a_child_asks_where_commands_run_under_ids_its_parent_never_uses() {
        let sink = Arc::new(KeptEvents::default());
        let run = RunContext {
            run_id: "run-1".to_owned(),
            chat_id: "chat-1".to_owned(),
            cancel: CancelSignal::new(),
            prompts: Arc::default(),
            events: EventEmitter {
                run_id: "run-1".to_owned(),
                chat_id: "chat-1".to_owned(),
                sink: Arc::clone(&sink) as Arc<dyn super::super::events::EventSink>,
            },
            windows: Arc::default(),
            browser_used: Arc::default(),
        };
        let places = |prefix: &str| {
            let mut places = WindowPlaces::new(&run, prefix, run.cancel.clone());
            places.clock = Box::new(Hours(std::cell::Cell::new(0.0)));
            places
        };
        let (mut parent, mut child) = (places("run-1"), places("run-1-sub-s3"));
        assert_eq!(parent.place(), Err(Unanswered));
        assert_eq!(child.place(), Err(Unanswered));
        let ids: Vec<String> = sink
            .taken()
            .into_iter()
            .map(|event: AgentEvent| match event.body {
                EventBody::Sandbox { id, .. } => id,
                _ => String::new(),
            })
            .collect();
        assert_eq!(ids, ["run-1-sandbox-1", "run-1-sub-s3-sandbox-1"]);
    }

    #[test]
    fn a_reference_hashes_as_the_renderer_does() {
        let message = Message {
            id: "m1".to_owned(),
            role: "user".to_owned(),
            content: "Héllo \"world\"\n\t\u{1} \u{2028} 😀".to_owned(),
            attachments: Some(vec![Attachment {
                name: "a.txt".to_owned(),
                kind: "text/plain".to_owned(),
                content: "x\\y".to_owned(),
            }]),
            ..Message::default()
        };
        // Both hashes are what `draggyRef` gives in Node for the same messages.
        assert_eq!(
            AppMessageRefs.reference(&message),
            DraggyRef {
                id: "m1".to_owned(),
                hash: "8a046d7cbfbc6594a8ca93a9011dd220a71b6d8d6fff60694a5526ab3b406c22".to_owned(),
            }
        );
        let bare = Message {
            role: "assistant".to_owned(),
            ..Message::default()
        };
        assert_eq!(
            AppMessageRefs.reference(&bare).hash,
            "1c2bb577d6043a4a1ed32eb6113c7f0f05fea3fff21d8a964b43d331eef59e3a"
        );
    }

    #[test]
    fn words_fall_back_to_english() {
        let text = AppText(Arc::new(HashMap::from([(
            "readSite".to_owned(),
            "Lu".to_owned(),
        )])));
        assert_eq!(text.text("readSite"), "Lu");
        assert_eq!(text.text("readingSite"), "Reading");
    }
}
