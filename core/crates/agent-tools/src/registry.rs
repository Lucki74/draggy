//! The registry the agent loop runs tools through, a port of `runTool` in `app/src/tools/registry.ts`.
//! Each group owns its specs and handlers; the registry checks names, filters and required arguments first.

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::atomic::{AtomicUsize, Ordering};

use draggy_agent::agent_loop::{
    CancelToken, Destination, IdSource, ToolContext, ToolRuntime, WireMessage,
};
use draggy_agent::permissions::ToolAnnotations;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_inbox::english_ended;
use draggy_agent::tool_args::sent_args;
use draggy_agent::tool_channel::ToolDefinition;
use serde_json::{Value, json};

use crate::spec::ToolSpec;

/// The text for a translation key, in the user's language. Shared by calls that run at once.
pub trait TextLookup: Send + Sync {
    fn text(&self, key: &str) -> String;
}

/// The English strings of `app/src/translations.ts` for the keys these tools use. Any other key reads as itself.
#[derive(Debug, Clone, Copy, Default)]
pub struct EnglishText;

impl TextLookup for EnglishText {
    fn text(&self, key: &str) -> String {
        match key {
            "planned" => "Planned",
            "usingSkill" => "Using",
            "usedSkill" => "Used",
            "searchingFor" => "Searching for",
            "searchedFor" => "Searched for",
            "searchResultsFor" => "Search results for",
            "readingSite" => "Reading",
            "readSite" => "Read",
            "pageNeedsVerification" => "This page needs you to pass a verification check:",
            "readingFile" => "Reading",
            "readFile" => "Read",
            "savingFile" => "Writing",
            "wroteFile" => "Wrote",
            "creatingFile" => "Creating",
            "createdFile" => "Created",
            "createFileFailed" => "Could not create",
            "videoStepInfo" => "Reading the timeline of {name}",
            "videoStepView" => "Watching {name}, {range}",
            "videoStepFrame" => "Looking at {name} at {time}",
            "waitingForTask" => "Waiting for task",
            "stoppedTask" => "Stopped task",
            "sentToTask" => "Sent input to task",
            "researchRunTitle" => "Research",
            "savingMemory" => "Saving memory",
            other => english_ended(other).unwrap_or(other),
        }
        .to_owned()
    }
}

/// What a call returns: the text the model reads, and whether the call failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolOutcome {
    pub text: String,
    pub failed: bool,
}

impl ToolOutcome {
    pub fn ok(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            failed: false,
        }
    }

    pub fn failed(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            failed: true,
        }
    }

    /// A result whose words say whether it failed, as the app reads a plain tool result.
    pub fn read(text: String) -> Self {
        Self {
            failed: reads_as_failure(&text),
            text,
        }
    }
}

impl From<Result<String, String>> for ToolOutcome {
    fn from(result: Result<String, String>) -> Self {
        match result {
            Ok(text) => Self::ok(text),
            Err(text) => Self::failed(text),
        }
    }
}

/// A call that ran beside others, with the steps and pictures it made, which the turn takes in call order.
#[derive(Debug, Clone, PartialEq)]
pub struct ConcurrentOutcome {
    pub outcome: ToolOutcome,
    pub steps: Vec<SearchStep>,
    pub images: Vec<String>,
}

/// The tools of a group that may run on another thread beside other calls of the same reply.
pub trait ConcurrentGroup: Send + Sync {
    /// Whether `name` may run beside other calls.
    fn is_concurrent(&self, name: &str) -> bool;
    /// Runs `name`. Required arguments are already checked; `ctx` is the call's own, with no step of the turn in it.
    fn run_concurrent(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome;
}

/// A set of tools that share state and a TypeScript `ToolGroup` name, such as `web` or `files`.
pub trait ToolGroup {
    /// The group name the app's `allowedGroups` filter uses.
    fn group(&self) -> &'static str;
    fn specs(&self) -> &[ToolSpec];
    /// Tools this group runs although the model is not offered them, such as a call the loop made in the model's
    /// stead.
    fn hidden(&self) -> &[ToolSpec] {
        &[]
    }
    /// What a call of one of this group's tools would write to a file, for the card that asks about it.
    fn file_change(&self, _name: &str, _args: &Value) -> Option<Value> {
        None
    }
    /// Runs one of this group's tools. Required arguments are already checked.
    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String;
    /// Runs one of this group's tools and says whether it failed. By default the result's words say so.
    fn run_outcome(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        ToolOutcome::read(self.run(name, args, ctx, text))
    }
    /// The place outside this computer a call of this group posts to, as [`ToolRuntime::destination`] gives it.
    fn destination(&mut self, _name: &str, _args: &Value) -> Result<Option<Destination>, String> {
        Ok(None)
    }
    /// Where this group's last command on this computer ended, when it runs commands.
    fn command_folder(&self) -> Option<PathBuf> {
        None
    }
    /// The tools of this group that may run beside other calls, when there are any.
    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        None
    }
    fn prepare_wire(&mut self, _wire: &mut [WireMessage]) {}
    fn loop_limit(&self, base: usize) -> usize {
        base
    }
    /// What to tell a model that answered without a tool call, when this group wants it to keep working.
    fn gather_nudge(&mut self) -> Option<String> {
        None
    }
    /// Checks the marks the model wrote after statements, when this group read the pages they name.
    fn check_marks(
        &mut self,
        _text: &str,
        _streaming: bool,
        _steps: &mut Vec<SearchStep>,
    ) -> Option<String> {
        None
    }
    /// The turn ended with a reply, or was stopped. A group may update the steps it pushed.
    fn finish_turn(&mut self, _report: &str, _aborted: bool, _steps: &mut Vec<SearchStep>) {}
    /// The turn failed or ran out of passes or budget; work it leaves open is let go as it stands.
    fn detach_turn(&mut self, _steps: &mut Vec<SearchStep>) {}
    /// Called after every call, whichever group ran it, and after `finish_turn` and `detach_turn`: a group mirrors
    /// state that changed, its own or another group's calls', onto the steps it shows.
    fn sync_steps(&mut self, _steps: &mut Vec<SearchStep>, _text: &dyn TextLookup) {}
}

/// Every group a turn may use, with the filters the turn was given.
pub struct ToolRegistry {
    groups: Vec<Box<dyn ToolGroup>>,
    text: Box<dyn TextLookup>,
    allowed_groups: Option<Vec<String>>,
    allowed_tools: Option<Vec<String>>,
    /// Only tools that change nothing run, as a subagent without `allow_edits` is given.
    read_only: bool,
    last_failed: bool,
    /// Whether each call that ran failed, in call order, for a host that reads results later.
    outcomes: Option<Rc<RefCell<VecDeque<bool>>>>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            groups: Vec::new(),
            text: Box::new(EnglishText),
            allowed_groups: None,
            allowed_tools: None,
            read_only: false,
            last_failed: false,
            outcomes: None,
        }
    }

    pub fn with_group(mut self, group: impl ToolGroup + 'static) -> Self {
        self.groups.push(Box::new(group));
        self
    }

    pub fn with_text(mut self, text: impl TextLookup + 'static) -> Self {
        self.text = Box::new(text);
        self
    }

    /// Only these groups run, as `allowedGroups` limits a turn from the local API.
    pub fn with_allowed_groups<S: Into<String>>(
        mut self,
        groups: impl IntoIterator<Item = S>,
    ) -> Self {
        self.allowed_groups = Some(groups.into_iter().map(Into::into).collect());
        self
    }

    /// Only these tools run, as a CLI `--tools` list asks.
    pub fn with_allowed_tools<S: Into<String>>(
        mut self,
        tools: impl IntoIterator<Item = S>,
    ) -> Self {
        self.allowed_tools = Some(tools.into_iter().map(Into::into).collect());
        self
    }

    /// Only read-only tools are offered or run; a write tool a model names anyway is not there.
    pub fn with_read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    /// Pushes whether each call failed onto `queue`, in call order. A call a stop held back pushes nothing.
    pub fn with_outcome_queue(mut self, queue: Rc<RefCell<VecDeque<bool>>>) -> Self {
        self.outcomes = Some(queue);
        self
    }

    /// Whether the last call failed: a `TOOL ERROR`, or a result that names a failed run.
    pub fn last_failed(&self) -> bool {
        self.last_failed
    }

    /// The specs the filters let through, in group order.
    pub fn specs(&self) -> Vec<&ToolSpec> {
        self.groups
            .iter()
            .filter(|group| self.group_allowed(group.group()))
            .flat_map(|group| group.specs())
            .filter(|spec| self.spec_allowed(spec))
            .collect()
    }

    /// What the model is sent.
    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.specs()
            .into_iter()
            .map(|spec| spec.definition.clone())
            .collect()
    }

    fn group_allowed(&self, group: &str) -> bool {
        self.allowed_groups
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|name| name == group))
    }

    fn tool_allowed(&self, tool: &str) -> bool {
        self.allowed_tools
            .as_ref()
            .is_none_or(|allowed| allowed.iter().any(|name| name == tool))
    }

    /// Whether the turn's tool and read-only filters let `spec` through; the group filter is checked apart.
    fn spec_allowed(&self, spec: &ToolSpec) -> bool {
        self.tool_allowed(spec.name()) && (!self.read_only || spec.annotations.read_only)
    }

    /// The group that holds `name` and its spec, filtered or not.
    fn find(&self, name: &str) -> Option<(usize, &ToolSpec)> {
        self.groups.iter().enumerate().find_map(|(at, group)| {
            let spec = group
                .specs()
                .iter()
                .chain(group.hidden())
                .find(|spec| spec.name() == name)?;
            Some((at, spec))
        })
    }

    /// The group that runs `name`, or the outcome of a call that cannot run: unknown, filtered out or short of
    /// required arguments.
    fn prepare(&self, name: &str, args: &Value) -> Result<usize, ToolOutcome> {
        let Some((at, spec)) = self.find(name) else {
            let names: Vec<&str> = self.specs().into_iter().map(ToolSpec::name).collect();
            return Err(ToolOutcome::failed(format!(
                "TOOL ERROR: There is no tool called \"{name}\". Available tools: {}.",
                names.join(", ")
            )));
        };
        // A tool outside what this turn was given is not there, however the model came to know its name.
        if !self.group_allowed(self.groups[at].group()) || !self.spec_allowed(spec) {
            return Err(ToolOutcome::ok(format!(
                "TOOL RESULT ({name}): This tool is not available here."
            )));
        }
        let missing = spec.missing_args(args);
        if !missing.is_empty() {
            return Err(ToolOutcome::failed(format!(
                "TOOL ERROR ({name}): missing required argument(s): {}.",
                missing.join(", ")
            )));
        }
        Ok(at)
    }

    fn dispatch(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> ToolOutcome {
        match self.prepare(name, args) {
            Ok(at) => self.groups[at].run_outcome(name, args, ctx, self.text.as_ref()),
            Err(outcome) => outcome,
        }
    }

    /// How a call runs in a parallel batch: settled already, on a group's thread-safe side, or not beside others.
    fn job(&self, name: &str, args: &Value) -> Option<Job<'_>> {
        match self.prepare(name, args) {
            Err(outcome) => Some(Job::Settled(outcome)),
            Ok(at) => self.groups[at]
                .concurrent()
                .filter(|group| group.is_concurrent(name))
                .map(Job::Run),
        }
    }

    fn sync_steps(&mut self, steps: &mut Vec<SearchStep>) {
        for group in &mut self.groups {
            group.sync_steps(steps, self.text.as_ref());
        }
    }

    /// Notes how a call ended and hands back its text.
    fn settle(&mut self, name: &str, outcome: ToolOutcome) -> String {
        self.last_failed = outcome.failed;
        if let Some(queue) = &self.outcomes {
            queue.borrow_mut().push_back(outcome.failed);
        }
        if outcome.failed {
            tracing::warn!(target: "agent-tools", tool = %name, chars = outcome.text.len(), "tool failed");
        }
        outcome.text
    }

    /// Runs calls that may overlap on up to `limit` threads. Threads take the next call in order until none is left or
    /// the turn is stopped, so the calls that started are always the first ones.
    fn run_together(
        &self,
        calls: &[(&str, &Value)],
        jobs: &[Job<'_>],
        limit: usize,
        cancel: &CancelToken,
    ) -> Vec<Option<ConcurrentOutcome>> {
        let text = self.text.as_ref();
        let next = AtomicUsize::new(0);
        let mut slots: Vec<Option<ConcurrentOutcome>> = vec![None; calls.len()];
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..limit.max(1).min(calls.len()))
                .map(|_| {
                    scope.spawn(|| {
                        let mut done = Vec::new();
                        while !cancel.is_aborted() {
                            let index = next.fetch_add(1, Ordering::SeqCst);
                            let (Some((name, args)), Some(job)) =
                                (calls.get(index), jobs.get(index))
                            else {
                                break;
                            };
                            done.push((index, job.run(name, args, cancel, text)));
                        }
                        done
                    })
                })
                .collect();
            for worker in workers {
                let done = worker
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic));
                for (index, outcome) in done {
                    slots[index] = Some(outcome);
                }
            }
        });
        slots
    }
}

/// One call of a parallel batch.
enum Job<'a> {
    Settled(ToolOutcome),
    Run(&'a dyn ConcurrentGroup),
}

impl Job<'_> {
    fn run(
        &self,
        name: &str,
        args: &Value,
        cancel: &CancelToken,
        text: &dyn TextLookup,
    ) -> ConcurrentOutcome {
        let group = match self {
            Self::Settled(outcome) => {
                return ConcurrentOutcome {
                    outcome: outcome.clone(),
                    steps: Vec::new(),
                    images: Vec::new(),
                };
            }
            Self::Run(group) => *group,
        };
        let mut steps = Vec::new();
        let mut ids = LocalIds(0);
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel,
            plan: None,
            images: Vec::new(),
            show: None,
        };
        let outcome = group.run_concurrent(name, args, &mut ctx, text);
        let images = ctx.images;
        ConcurrentOutcome {
            outcome,
            steps,
            images,
        }
    }
}

/// Step ids for a call on its own thread. The turn gives each step a real id when it takes the call's steps.
struct LocalIds(usize);

impl IdSource for LocalIds {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("local-{}", self.0)
    }
}

/// Names the tool behind the steps a call pushed, so `skill_draft::tool_sequence` can list the turn's work. A step
/// that already names one, such as a search, keeps it.
fn stamp(steps: &mut [SearchStep], name: &str) {
    for step in steps {
        step.extra.entry("tool").or_insert_with(|| json!(name));
    }
}

/// `startsWith("TOOL ERROR")` or `^TOOL RESULT \([^)]+\): (Exit code -?[1-9]|Could not run|Failed)`.
fn reads_as_failure(result: &str) -> bool {
    if result.starts_with("TOOL ERROR") {
        return true;
    }
    let Some(rest) = result.strip_prefix("TOOL RESULT (") else {
        return false;
    };
    let Some(close) = rest.find(')').filter(|close| *close > 0) else {
        return false;
    };
    let Some(said) = rest[close..].strip_prefix("): ") else {
        return false;
    };
    if said.starts_with("Could not run") || said.starts_with("Failed") {
        return true;
    }
    said.strip_prefix("Exit code ").is_some_and(|code| {
        let code = code.strip_prefix('-').unwrap_or(code);
        code.starts_with(|digit: char| ('1'..='9').contains(&digit))
    })
}

impl ToolRuntime for ToolRegistry {
    fn annotations(&self, name: &str) -> ToolAnnotations {
        match self.find(name) {
            Some((at, spec))
                if self.group_allowed(self.groups[at].group()) && self.spec_allowed(spec) =>
            {
                spec.annotations
            }
            _ => ToolAnnotations::default(),
        }
    }

    fn file_change(&self, name: &str, args: &Value) -> Option<Value> {
        let (at, _) = self.find(name)?;
        self.groups[at].file_change(name, args)
    }

    fn run(&mut self, name: &str, args: &Value, ctx: &mut ToolContext<'_>) -> String {
        // By id: a row the tool shows mid-call takes the place of a live row above it, so positions move.
        let before: HashSet<String> = ctx
            .steps
            .iter()
            .filter_map(|step| step.id.clone())
            .collect();
        let outcome = self.dispatch(name, args, ctx);
        for step in ctx.steps.iter_mut() {
            if step.id.as_ref().is_some_and(|id| !before.contains(id)) {
                stamp(std::slice::from_mut(step), name);
            }
        }
        self.sync_steps(ctx.steps);
        self.settle(name, outcome)
    }

    fn sent_args(&self, name: &str, args: &Value) -> Value {
        match self.find(name) {
            Some((_, spec)) if spec.annotations.server_hints => {
                sent_args(args, &spec.definition.function.parameters)
            }
            _ => args.clone(),
        }
    }

    /// A call that cannot run names no place; running it says why.
    fn destination(&mut self, name: &str, args: &Value) -> Result<Option<Destination>, String> {
        match self.prepare(name, args) {
            Ok(at) => self.groups[at].destination(name, args),
            Err(_) => Ok(None),
        }
    }

    fn command_folder(&self) -> Option<PathBuf> {
        self.groups.iter().find_map(|group| group.command_folder())
    }

    fn group(&self, name: &str) -> Option<&str> {
        let (at, spec) = self.find(name)?;
        let group = self.groups[at].group();
        (self.group_allowed(group) && self.spec_allowed(spec)).then_some(group)
    }

    /// Stretches of calls a group can run on its own threads go out together; any other call runs alone, in order.
    /// Steps and pictures land in call order, whichever call finished first.
    fn run_parallel(
        &mut self,
        calls: &[(&str, &Value)],
        limit: usize,
        ctx: &mut ToolContext<'_>,
    ) -> Vec<Option<String>> {
        let mut results = Vec::with_capacity(calls.len());
        let mut start = 0;
        while start < calls.len() {
            let jobs: Vec<Job<'_>> = calls[start..]
                .iter()
                .map_while(|(name, args)| self.job(name, args))
                .collect();
            if jobs.is_empty() {
                let (name, args) = calls[start];
                let started = !ctx.cancel.is_aborted();
                results.push(started.then(|| self.run(name, args, ctx)));
                start += 1;
                continue;
            }
            let end = start + jobs.len();
            let done = self.run_together(&calls[start..end], &jobs, limit, ctx.cancel);
            drop(jobs);
            for ((name, _), slot) in calls[start..end].iter().zip(done) {
                results.push(slot.map(|mut done| {
                    stamp(&mut done.steps, name);
                    for mut step in done.steps {
                        if step.id.is_some() {
                            step.id = Some(ctx.new_id());
                        }
                        ctx.steps.push(step);
                    }
                    for image in done.images {
                        ctx.attach_image(image);
                    }
                    self.settle(name, done.outcome)
                }));
            }
            self.sync_steps(ctx.steps);
            start = end;
        }
        results
    }

    fn prepare_wire(&mut self, wire: &mut [WireMessage]) {
        for group in &mut self.groups {
            group.prepare_wire(wire);
        }
    }

    fn loop_limit(&self, base: usize) -> usize {
        self.groups
            .iter()
            .filter(|group| self.group_allowed(group.group()))
            .map(|group| group.loop_limit(base))
            .max()
            .unwrap_or(base)
    }

    fn gather_nudge(&mut self) -> Option<String> {
        let allowed: Vec<bool> = self
            .groups
            .iter()
            .map(|group| self.group_allowed(group.group()))
            .collect();
        self.groups
            .iter_mut()
            .zip(allowed)
            .filter(|(_, allowed)| *allowed)
            .find_map(|(group, _)| group.gather_nudge())
    }

    fn check_marks(
        &mut self,
        text: &str,
        streaming: bool,
        steps: &mut Vec<SearchStep>,
    ) -> Option<String> {
        self.groups
            .iter_mut()
            .find_map(|group| group.check_marks(text, streaming, steps))
    }

    fn start_turn(&mut self, steps: &mut Vec<SearchStep>) {
        self.sync_steps(steps);
    }

    fn finish_turn(&mut self, report: &str, aborted: bool, steps: &mut Vec<SearchStep>) {
        for group in &mut self.groups {
            group.finish_turn(report, aborted, steps);
        }
        self.sync_steps(steps);
    }

    fn detach_turn(&mut self, steps: &mut Vec<SearchStep>) {
        for group in &mut self.groups {
            group.detach_turn(steps);
        }
        self.sync_steps(steps);
    }
}

#[cfg(test)]
mod tests {
    use draggy_agent::skill_draft::tool_sequence;
    use draggy_agent::task_manager::CancelSignal;
    use draggy_agent::tool_channel::FunctionDefinition;

    use super::*;

    fn spec(name: &str, read_only: bool) -> ToolSpec {
        ToolSpec {
            definition: ToolDefinition {
                kind: "function".to_string(),
                function: FunctionDefinition {
                    name: name.to_string(),
                    description: String::new(),
                    parameters: json!({"type": "object", "properties": {}, "required": []}),
                },
            },
            annotations: ToolAnnotations {
                read_only,
                ..ToolAnnotations::default()
            },
            may_be_empty: Vec::new(),
        }
    }

    #[test]
    fn a_connected_call_is_checked_as_it_is_sent() {
        let mut connected = spec("docs__send", false);
        connected.annotations.server_hints = true;
        connected.definition.function.parameters =
            json!({"type": "object", "properties": {"options": {"type": "object"}}});
        let mut own = connected.clone();
        own.definition.function.name = "own".to_string();
        own.annotations.server_hints = false;
        let registry = ToolRegistry::new().with_group(Pair(vec![connected, own]));

        let written = json!({"options": "{\"path\":\"a.txt\"}"});
        assert_eq!(
            registry.sent_args("docs__send", &written),
            json!({"options": {"path": "a.txt"}})
        );
        assert_eq!(registry.sent_args("own", &written), written);
    }

    /// One tool that reads and one that writes; running either says which ran.
    struct Pair(Vec<ToolSpec>);

    impl Pair {
        fn new() -> Self {
            Self(vec![spec("read_it", true), spec("write_it", false)])
        }
    }

    /// Each call shows one step, as a file tool does; `search_it` names its tool itself, as `search_web` does.
    struct Shows(Vec<ToolSpec>);

    fn shown(name: &str, ctx: &mut ToolContext<'_>) -> String {
        let mut step = SearchStep {
            id: Some(ctx.new_id()),
            kind: "reading".to_string(),
            content: Some(format!("Did {name}")),
            ..SearchStep::default()
        };
        if name == "search_it" {
            step.extra.insert("tool".into(), json!("search_web"));
        }
        ctx.steps.push(step);
        ctx.show_steps();
        format!("ran {name}")
    }

    impl ToolGroup for Shows {
        fn group(&self) -> &'static str {
            "files"
        }

        fn specs(&self) -> &[ToolSpec] {
            &self.0
        }

        fn run(
            &mut self,
            name: &str,
            _: &Value,
            ctx: &mut ToolContext<'_>,
            _: &dyn TextLookup,
        ) -> String {
            shown(name, ctx)
        }

        fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
            Some(self)
        }
    }

    impl ConcurrentGroup for Shows {
        fn is_concurrent(&self, _: &str) -> bool {
            true
        }

        fn run_concurrent(
            &self,
            name: &str,
            _: &Value,
            ctx: &mut ToolContext<'_>,
            _: &dyn TextLookup,
        ) -> ToolOutcome {
            ToolOutcome::ok(shown(name, ctx))
        }
    }

    #[test]
    fn steps_a_call_pushes_name_its_tool_for_the_skill_draft() {
        let mut registry = ToolRegistry::new()
            .with_group(Shows(vec![spec("read_it", true), spec("search_it", true)]));
        let mut steps = vec![SearchStep {
            kind: "text".to_string(),
            content: Some("Looking.".to_string()),
            ..SearchStep::default()
        }];
        let mut ids = LocalIds(0);
        let cancel = CancelSignal::new();
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: None,
        };
        let args = json!({});
        registry.run("read_it", &args, &mut ctx);
        registry.run_parallel(&[("search_it", &args), ("read_it", &args)], 2, &mut ctx);
        assert_eq!(
            tool_sequence(Some(&steps)),
            [
                "read_it: Did read_it",
                "search_web: Did search_it",
                "read_it: Did read_it"
            ]
        );
        assert_eq!(
            steps[0].extra.get("tool"),
            None,
            "an earlier step is not the call's"
        );
    }

    /// Showing a row puts it in place of the live row above it, as the loop does, so the call's rows move up a place.
    #[test]
    fn a_row_shown_in_place_of_a_live_row_still_names_its_tool() {
        let mut registry = ToolRegistry::new().with_group(Shows(vec![spec("read_it", true)]));
        let mut steps = vec![SearchStep {
            id: Some("live".to_string()),
            kind: "tool_call".to_string(),
            ..SearchStep::default()
        }];
        let mut ids = LocalIds(0);
        let cancel = CancelSignal::new();
        let mut show =
            |steps: &mut Vec<SearchStep>| steps.retain(|step| step.id.as_deref() != Some("live"));
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: Some(&mut show),
        };
        registry.run("read_it", &json!({}), &mut ctx);
        assert_eq!(steps.len(), 1, "{steps:?}");
        assert_eq!(steps[0].extra.get("tool"), Some(&json!("read_it")));
        assert_eq!(
            tool_sequence(Some(&steps)),
            ["read_it: Did read_it"],
            "the skill draft reads the tool from the row"
        );
    }

    impl ToolGroup for Pair {
        fn group(&self) -> &'static str {
            "files"
        }

        fn specs(&self) -> &[ToolSpec] {
            &self.0
        }

        fn run(
            &mut self,
            name: &str,
            _: &Value,
            _: &mut ToolContext<'_>,
            _: &dyn TextLookup,
        ) -> String {
            format!("ran {name}")
        }
    }

    fn call(registry: &mut ToolRegistry, name: &str) -> String {
        let mut steps = Vec::new();
        let mut ids = LocalIds(0);
        let cancel = CancelSignal::new();
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: None,
        };
        registry.run(name, &json!({}), &mut ctx)
    }

    #[test]
    fn a_read_only_registry_offers_and_runs_read_only_tools_only() {
        let mut open = ToolRegistry::new().with_group(Pair::new());
        let names: Vec<&str> = open.specs().into_iter().map(ToolSpec::name).collect();
        assert_eq!(names, ["read_it", "write_it"]);
        assert_eq!(call(&mut open, "write_it"), "ran write_it");

        let mut held = ToolRegistry::new()
            .with_group(Pair::new())
            .with_read_only(true);
        let names: Vec<&str> = held.specs().into_iter().map(ToolSpec::name).collect();
        assert_eq!(names, ["read_it"]);
        assert_eq!(call(&mut held, "read_it"), "ran read_it");
        // A write tool a model names anyway never runs.
        assert_eq!(
            call(&mut held, "write_it"),
            "TOOL RESULT (write_it): This tool is not available here."
        );
        assert_eq!(held.group("write_it"), None);
        assert!(!held.annotations("write_it").read_only && held.annotations("read_it").read_only);
    }

    #[test]
    fn failures_read_like_the_reference_pattern() {
        for failed in [
            "TOOL ERROR: no",
            "TOOL RESULT (run_command): Exit code 2",
            "TOOL RESULT (run_command): Exit code -1",
            "TOOL RESULT (run_command): Could not run it",
            "TOOL RESULT (read_url): Failed to read URL.",
        ] {
            assert!(reads_as_failure(failed), "{failed}");
        }
        for fine in [
            "TOOL RESULT (run_command): Exit code 0",
            "TOOL RESULT (): Failed",
            "TOOL RESULT (x) : Failed",
            "TOOL RESULT (read_url): Title: Failed",
            "Failed",
        ] {
            assert!(!reads_as_failure(fine), "{fine}");
        }
    }
}
