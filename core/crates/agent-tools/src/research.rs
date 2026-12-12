//! The research tools of `app/src/tools/research.ts` over a `draggy_research` session. `search_web` and `read_url`
//! feed the run through [`ResearchWebHook`], which [`ResearchGroup::web_hook`] hands to the web group.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::{ToolContext, WireMessage};
use draggy_agent::resume::SearchStep;
use draggy_research::ResearchError;
use draggy_research::machine::NoteInput;
use draggy_research::normalize::read_plan;
use draggy_research::ports::{Clock, ResearchStore, ResearchWeb, WebHit, WebPage};
use draggy_research::receipts::WireMessageRef;
use draggy_research::session::{FinishOutcome, PageRead, ResearchSession};
use draggy_research::types::{Depth, ResearchPlan, ResearchRunView, SourceKind};
use draggy_storage::Storage;
use draggy_web::oa_rescue::read_page_with_rescue;
use draggy_web::page::{BlockKind, PageCache, PageSource, ReadOutcome};
use draggy_web::search::Status;
use draggy_web::sources::SourceKeys;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::js;
use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};
use crate::web::{SearchBackend, block_on};

const TARGET: &str = "agent-tools.research";

/// What `search_web` and `read_url` tell the run they serve. Each call locks the run only for its own bookkeeping,
/// never across a search or a page read, so web calls that run at once do not wait on each other.
pub trait ResearchWebHook: Send + Sync {
    /// Counts a gathering call. True when the run says stop, which the tool reports instead of working.
    fn spend_call(&self) -> bool;
    /// The URLs an earlier search of this run with the same words found.
    fn repeated_search(&self, query: &str, kind: SourceKind) -> Option<Vec<String>>;
    fn record_search(&self, query: &str, kind: SourceKind, urls: Vec<String>);
    /// A host the run reached outside a page read, such as the open-access copy of a paper.
    fn record_contact(&self, url: &str);
    /// A page about to be fetched.
    fn record_reading(&self, url: &str);
    /// A page that was opened or failed. Returns the source id to cite while the run gathers.
    fn record_read(&self, page: PageRead) -> Option<String>;
    /// The run state as a tool-result footer, or nothing outside a run.
    fn run_footer(&self) -> String;
}

/// Asks the user to approve a drafted plan. `None` means they cancelled; a plan may come back edited.
pub trait ResearchApprover: Send + Sync {
    fn approve(&self, plan: &ResearchPlan) -> Option<ResearchPlan>;

    /// Like [`approve`](Self::approve), with access to the turn's timeline and strings so a host can show a plan card.
    fn approve_in(
        &self,
        plan: &ResearchPlan,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> Option<ResearchPlan> {
        self.approve(plan)
    }
}

/// Approves every plan as drafted, for a host with nobody to ask.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoApprove;

impl ResearchApprover for AutoApprove {
    fn approve(&self, plan: &ResearchPlan) -> Option<ResearchPlan> {
        Some(plan.clone())
    }
}

type Shared<S, C> = Arc<Mutex<Option<ResearchSession<S, C>>>>;

fn lock<S: ResearchStore, C: Clock>(
    shared: &Shared<S, C>,
) -> MutexGuard<'_, Option<ResearchSession<S, C>>> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A ledger write that failed is logged, not shown: the tool's own result still reaches the model.
fn logged<T>(what: &str, result: Result<T, ResearchError>) -> Option<T> {
    result
        .map_err(|error| tracing::warn!(target: TARGET, %error, "{what} failed"))
        .ok()
}

/// The tools of one research run, at most one per turn, and the hook the web group feeds it through.
pub struct ResearchGroup<S: ResearchStore, C: Clock> {
    specs: Vec<ToolSpec>,
    session: Shared<S, C>,
    /// The store and clock a run started in this turn takes. Gone once a run started.
    pending: Option<(S, C)>,
    approver: Arc<dyn ResearchApprover>,
    workspace_id: Option<String>,
    chat_id: Option<String>,
    max_depth: Option<Depth>,
    /// The library a follow-up searches when this turn has no run of its own.
    prior: Option<Arc<Storage>>,
}

fn research_specs(model_start: bool) -> Vec<ToolSpec> {
    parse_specs(include_str!("../../../../shared/tools/research.json"))
        .into_iter()
        .filter(|spec| model_start || spec.name() != "start_research")
        .collect()
}

impl<S, C> ResearchGroup<S, C>
where
    S: ResearchStore + Send + 'static,
    C: Clock + Send + 'static,
{
    /// A run started in this turn writes its ledger to `store` and reads time from `clock`.
    pub fn new(store: S, clock: C) -> Self {
        Self {
            specs: research_specs(true),
            session: Arc::new(Mutex::new(None)),
            pending: Some((store, clock)),
            approver: Arc::new(AutoApprove),
            workspace_id: None,
            chat_id: None,
            max_depth: None,
            prior: None,
        }
    }

    pub fn with_workspace(mut self, workspace_id: impl Into<String>) -> Self {
        self.workspace_id = Some(workspace_id.into());
        self
    }

    pub fn with_chat(mut self, chat_id: impl Into<String>) -> Self {
        self.chat_id = Some(chat_id.into());
        self
    }

    /// The deepest research the model may plan.
    pub fn with_max_depth(mut self, depth: Depth) -> Self {
        self.max_depth = Some(depth);
        self
    }

    /// Whether the model may call `start_research` itself. Off hides the tool; a resumed run still works.
    pub fn with_model_start(mut self, allowed: bool) -> Self {
        self.specs = research_specs(allowed);
        self
    }

    pub fn with_approver(mut self, approver: Arc<dyn ResearchApprover>) -> Self {
        self.approver = approver;
        self
    }

    /// Lets `search_notes` look through the latest finished run of this chat when the turn has none.
    pub fn with_prior_search(mut self, storage: Arc<Storage>) -> Self {
        self.prior = Some(storage);
        self
    }

    /// Carries on a run rebuilt from its ledger, as after a crash or a restart.
    pub fn with_resumed(self, session: ResearchSession<S, C>) -> Self {
        *lock(&self.session) = Some(session);
        Self {
            pending: None,
            ..self
        }
    }

    /// The seam `WebGroup::with_research` takes.
    pub fn web_hook(&self) -> Arc<dyn ResearchWebHook> {
        Arc::new(ResearchHook {
            session: self.session.clone(),
        })
    }

    /// What the run block shows, while there is a run.
    pub fn run_view(&self) -> Option<ResearchRunView> {
        lock(&self.session).as_ref().map(ResearchSession::run_view)
    }

    fn footer(session: &ResearchSession<S, C>) -> String {
        session.run_footer()
    }

    fn start(&mut self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        if let Some(session) = lock(&self.session).as_ref() {
            return format!(
                "TOOL RESULT (start_research): A research run is already going in this reply. Carry on with it.{}",
                Self::footer(session)
            );
        }
        let Some(mut drafted) = read_plan(&json!({
            "question": args.get("question"),
            "subQuestions": args.get("sub_questions"),
            "depth": args.get("depth"),
            "sources": args.get("sources"),
        })) else {
            return "TOOL RESULT (start_research): There was no question. Send the question to research.".to_owned();
        };
        let cap = self.max_depth.map(Depth::as_str);
        drafted.depth = drafted.depth.clamp(cap);
        let Some(mut approved) = self.approver.approve_in(&drafted, ctx, text) else {
            return "TOOL RESULT (start_research): The user cancelled the research. Do not search; ask what they want instead.".to_owned();
        };
        approved.depth = approved.depth.clamp(cap);
        let Some((store, clock)) = self.pending.take() else {
            return "TOOL RESULT (start_research): A research run already ran in this reply. Write from its notes.".to_owned();
        };
        let id = format!("research-{}-{}", clock.now_ms(), ctx.new_id());
        let started = ResearchSession::start(
            store,
            clock,
            &id,
            drafted,
            self.workspace_id.clone(),
            self.chat_id.clone(),
        )
        .and_then(|mut session| session.approve_plan(Some(approved)).map(|()| session));
        match started {
            Ok(session) => {
                let footer = Self::footer(&session);
                *lock(&self.session) = Some(session);
                format!(
                    "TOOL RESULT (start_research): The plan is approved. Search for each sub-question, read the best pages with read_url, and after each useful page call add_note with the exact sentence it says.{footer}"
                )
            }
            Err(error) => {
                tracing::warn!(target: TARGET, %error, "run start failed");
                format!("TOOL ERROR (start_research): The research run could not be saved: {error}")
            }
        }
    }

    fn add_note(&mut self, args: &Value) -> String {
        let mut guard = lock(&self.session);
        let Some(session) = guard.as_mut() else {
            return "TOOL RESULT (add_note): There is no research run. Call start_research first."
                .to_owned();
        };
        match session.add_note(&NoteInput::from_args(args)) {
            Ok(Ok(note)) => {
                // Spend after keeping the note so hitting the source cap or wall budget on the final page never drops its note.
                logged("spend", session.spend_call());
                format!(
                    "TOOL RESULT (add_note): Saved as {}.{}",
                    note.id,
                    Self::footer(session)
                )
            }
            Ok(Err(rejection)) => format!("TOOL RESULT (add_note): {}", rejection.message()),
            Err(error) => format!("TOOL ERROR (add_note): The note could not be saved: {error}"),
        }
    }

    fn record_contradiction(&mut self, args: &Value) -> String {
        let mut guard = lock(&self.session);
        let Some(session) = guard.as_mut() else {
            return "TOOL RESULT (record_contradiction): There is no research run.".to_owned();
        };
        let first = js::string(args.get("first_note"));
        let second = js::string(args.get("second_note"));
        let summary = js::string(args.get("summary"));
        match session.record_contradiction(&first, &second, &summary) {
            Ok(Ok(contradiction)) => format!(
                "TOOL RESULT (record_contradiction): Recorded {} between {} and {}. When a page settles which is right, add a note with supersedes set to the note it replaces.{}",
                contradiction.id,
                contradiction.note_ids[0],
                contradiction.note_ids[1],
                Self::footer(session)
            ),
            Ok(Err(reason)) => format!("TOOL RESULT (record_contradiction): {reason}"),
            Err(error) => format!(
                "TOOL ERROR (record_contradiction): The contradiction could not be saved: {error}"
            ),
        }
    }

    fn search_notes(&self, args: &Value) -> String {
        let query = js::string(args.get("query"));
        if let Some(session) = lock(&self.session).as_ref() {
            let lines: Vec<String> = session
                .search_notes(&query)
                .iter()
                .map(|note| {
                    format!(
                        "{} ({}): {}\n  \"{}\"",
                        note.id, note.source_id, note.claim, note.quote
                    )
                })
                .collect();
            return if lines.is_empty() {
                "TOOL RESULT (search_notes): No notes match.".to_owned()
            } else {
                format!("TOOL RESULT (search_notes):\n{}", lines.join("\n"))
            };
        }
        let Some(lines) = self.prior_notes(&query) else {
            return "TOOL RESULT (search_notes): There is no research run.".to_owned();
        };
        if lines.is_empty() {
            "TOOL RESULT (search_notes): Nothing in the earlier research matches. Search the web for this.".to_owned()
        } else {
            format!("TOOL RESULT (search_notes):\n{}", lines.join("\n"))
        }
    }

    /// Matching notes and pages of the latest finished run of this chat, or `None` when there is no such run.
    fn prior_notes(&self, query: &str) -> Option<Vec<String>> {
        let storage = self.prior.as_ref()?;
        let chat_id = self.chat_id.as_deref()?;
        let runs = logged(
            "prior run list",
            storage
                .list_research_runs(self.workspace_id.as_deref(), 100)
                .map_err(ResearchError::from),
        )?;
        let latest = runs
            .into_iter()
            .filter(|run| run.chat_id.as_deref() == Some(chat_id) && run.status == "done")
            .max_by_key(|run| run.ended_at.unwrap_or(0))?;
        let saved = logged(
            "prior run read",
            storage
                .get_research_run(&latest.id)
                .map_err(ResearchError::from),
        )??;
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut lines: Vec<String> = saved
            .notes
            .iter()
            .filter(|note| {
                let text = format!("{} {}", note.claim, note.quote).to_lowercase();
                words.is_empty() || words.iter().any(|word| text.contains(word.as_str()))
            })
            .take(20)
            .map(|note| {
                format!(
                    "{} ({}): {}\n  \"{}\"",
                    note.id, note.source_id, note.claim, note.quote
                )
            })
            .collect();
        let pages = logged(
            "prior page search",
            storage
                .search_research(query, Some(&latest.id), 5)
                .map_err(ResearchError::from),
        )
        .unwrap_or_default();
        lines.extend(
            pages
                .into_iter()
                .filter(|hit| hit.kind == "source")
                .take(3)
                .map(|hit| format!("page {}: {}", hit.reference, hit.snippet)),
        );
        Some(lines)
    }

    fn finish(&mut self) -> String {
        let mut guard = lock(&self.session);
        let Some(session) = guard.as_mut() else {
            return "TOOL RESULT (finish_research): There is no research run.".to_owned();
        };
        match session.request_finish() {
            Ok(FinishOutcome::Refused(text) | FinishOutcome::Held(text)) => {
                format!("TOOL RESULT (finish_research): {text}")
            }
            Ok(FinishOutcome::Ready { brief, .. }) => {
                format!("TOOL RESULT (finish_research): {brief}")
            }
            Err(ResearchError::InvalidTransition { .. }) => {
                "TOOL RESULT (finish_research): The research is already over. Write the report from your notes.".to_owned()
            }
            Err(error) => format!("TOOL ERROR (finish_research): {error}"),
        }
    }
}

impl<S, C> ToolGroup for ResearchGroup<S, C>
where
    S: ResearchStore + Send + 'static,
    C: Clock + Send + 'static,
{
    fn group(&self) -> &'static str {
        "web"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        match name {
            "start_research" => self.start(args, ctx, text),
            "add_note" => self.add_note(args),
            "record_contradiction" => self.record_contradiction(args),
            "search_notes" => self.search_notes(args),
            _ => self.finish(),
        }
    }

    fn prepare_wire(&mut self, wire: &mut [WireMessage]) {
        let guard = lock(&self.session);
        let Some(session) = guard.as_ref() else {
            return;
        };
        let mut entries: Vec<WireMessageRef<'_>> = wire
            .iter_mut()
            .map(|message| {
                let WireMessage { role, content, .. } = message;
                WireMessageRef { role, content }
            })
            .collect();
        session.prepare_wire(&mut entries);
    }

    fn loop_limit(&self, base: usize) -> usize {
        lock(&self.session)
            .as_ref()
            .map_or(base, |session| session.loop_limit(base))
    }

    fn gather_nudge(&mut self) -> Option<String> {
        let mut guard = lock(&self.session);
        logged("gather nudge", guard.as_mut()?.gather_nudge()).flatten()
    }

    /// Settles a run the turn leaves open: a stopped turn cancels it, any other is written up as its report.
    fn finish_turn(&mut self, report: &str, aborted: bool, _steps: &mut Vec<SearchStep>) {
        let mut guard = lock(&self.session);
        let Some(session) = guard.as_mut() else {
            return;
        };
        if session.run().status.is_settled() {
            return;
        }
        if aborted {
            logged("cancel", session.cancel());
            return;
        }
        logged("stop", session.stop_gathering());
        logged("complete", session.complete_with_report(report, None));
    }
}

struct ResearchHook<S: ResearchStore, C: Clock> {
    session: Shared<S, C>,
}

impl<S, C> ResearchWebHook for ResearchHook<S, C>
where
    S: ResearchStore + Send + 'static,
    C: Clock + Send + 'static,
{
    fn spend_call(&self) -> bool {
        lock(&self.session)
            .as_mut()
            .and_then(|session| logged("spend", session.spend_call()))
            .unwrap_or(false)
    }

    fn repeated_search(&self, query: &str, kind: SourceKind) -> Option<Vec<String>> {
        lock(&self.session).as_ref()?.repeated_search(query, kind)
    }

    fn record_search(&self, query: &str, kind: SourceKind, urls: Vec<String>) {
        if let Some(session) = lock(&self.session).as_mut() {
            logged("search record", session.record_search(query, kind, urls));
        }
    }

    fn record_contact(&self, url: &str) {
        if let Some(session) = lock(&self.session).as_mut() {
            logged("contact record", session.record_contact(url));
        }
    }

    fn record_reading(&self, url: &str) {
        if let Some(session) = lock(&self.session).as_mut() {
            logged("reading record", session.record_reading(url));
        }
    }

    fn record_read(&self, page: PageRead) -> Option<String> {
        let mut guard = lock(&self.session);
        let source = logged("read record", guard.as_mut()?.record_read(page))??;
        Some(source.id)
    }

    fn run_footer(&self) -> String {
        lock(&self.session)
            .as_ref()
            .map(ResearchSession::run_footer)
            .unwrap_or_default()
    }
}

/// [`ResearchWeb`] for `drive_run` over the app's keyless search and page reads, papers rescued from paywalls.
pub struct DraggyResearchWeb<P> {
    search: Arc<dyn SearchBackend>,
    source: P,
    keys: SourceKeys,
    cache: PageCache,
    runtime: Handle,
}

impl<P: PageSource> DraggyResearchWeb<P> {
    pub fn new(search: Arc<dyn SearchBackend>, source: P, runtime: Handle) -> Self {
        Self {
            search,
            source,
            keys: SourceKeys::default(),
            cache: PageCache::new(),
            runtime,
        }
    }

    /// The OpenAlex key the paper rescue sends when the user set one.
    pub fn with_keys(mut self, keys: SourceKeys) -> Self {
        self.keys = keys;
        self
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

impl<P: PageSource> ResearchWeb for DraggyResearchWeb<P> {
    fn search(&mut self, query: &str, kind: SourceKind) -> Result<Vec<WebHit>, String> {
        let found = block_on(&self.runtime, self.search.search(query, kind.as_str()));
        if found.results.is_empty() && matches!(found.status, Status::Blocked | Status::Unavailable)
        {
            return Err(format!(
                "no search engine would answer (tried {})",
                found.tried.join(", ")
            ));
        }
        Ok(found
            .results
            .into_iter()
            .map(|result| WebHit {
                url: result.url,
                title: result.title,
                snippet: result.snippet,
            })
            .collect())
    }

    fn read(&mut self, url: &str) -> Result<WebPage, String> {
        let pdf = |bytes: &[u8]| {
            draggy_documents::office_pdf::read_pdf(bytes).map_err(|error| error.to_string())
        };
        let outcome = block_on(
            &self.runtime,
            read_page_with_rescue(
                &mut self.cache,
                &self.source,
                &self.keys,
                url,
                Some(1),
                now_ms(),
                &pdf,
            ),
        );
        match outcome {
            ReadOutcome::Page(page) => Ok(WebPage {
                url: page.url,
                title: Some(page.title).filter(|title| !title.is_empty()),
                text: page.text,
                site: page.meta.site,
                published: page.meta.published,
                author: page.meta.author,
            }),
            ReadOutcome::Blocked(blocked) if blocked.kind == BlockKind::HumanVerification => {
                Err("the page is behind a human-verification check".to_owned())
            }
            ReadOutcome::Blocked(blocked) => Err(blocked.reason),
        }
    }
}
