//! Handlers for the research channels, on draggy.db through `draggy_research`. Runs saved by older builds in
//! library.db are copied over once, read-only; library.db itself is never written.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent_tools::research::{ResearchGroup, SharedSession};
use draggy_research::ResearchError;
use draggy_research::machine::NoteInput;
use draggy_research::normalize::read_plan;
use draggy_research::ports::SystemClock;
use draggy_research::receipts::WireMessageRef;
use draggy_research::session::{FinishOutcome, PageRead, ResearchSession};
use draggy_research::store::{OwnedSqliteResearchStore, SqliteResearchStore};
use draggy_research::types::SourceKind;
use draggy_storage::{NoteSave, RunHit, RunSave, RunSummary, SavedRun, SourceSave, Storage};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::storage::{blocking, js_string};
use super::{IpcError, Registry};
use crate::AppState;

const LIST_LIMIT: usize = 100;
const SEARCH_LIMIT: usize = 20;
/// Tracing target for the research library. Logs carry counts and outcomes, never run text or queries.
const SCOPE: &str = "research.library";
/// Set in draggy.db's kv once the runs of library.db were copied, so the copy runs once.
const MIGRATED_KEY: &str = "research_library_migrated_v1";
/// Pushed to the window after every change to a live run.
const RUN_UPDATED: &str = "research:run-updated";

pub(crate) type LiveSession = ResearchSession<OwnedSqliteResearchStore, SystemClock>;
/// One live run, held by these channels and by the turn whose research group works on it. Empty once the run was
/// let go; empty or settled counts as not live.
pub(crate) type LiveSlot = SharedSession<OwnedSqliteResearchStore, SystemClock>;

fn holds_run(slot: &LiveSlot) -> bool {
    slot.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .is_some_and(|session| !session.run().status.is_settled())
}

/// The runs in progress, by id. Quitting drops the handles but settles nothing, so a run stays resumable.
#[derive(Default)]
pub(crate) struct Sessions {
    live: Mutex<HashMap<String, LiveSlot>>,
}

impl Sessions {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<String, LiveSlot>> {
        self.live.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn insert(&self, session: LiveSession) -> LiveSlot {
        let id = session.run().id.clone();
        let shared = Arc::new(Mutex::new(Some(session)));
        self.map().insert(id, Arc::clone(&shared));
        shared
    }

    /// Lists a turn's run under its id, so these channels work on the turn's own session.
    pub(crate) fn adopt(&self, run_id: &str, slot: &LiveSlot) {
        let mut map = self.map();
        if !map.get(run_id).is_some_and(holds_run) {
            map.insert(run_id.to_owned(), Arc::clone(slot));
        }
    }

    /// The live run, rebuilt from its ledger under one map lock so two callers never split one run.
    pub(crate) fn get_or_resume(
        &self,
        storage: &Arc<Storage>,
        run_id: &str,
    ) -> Result<LiveSlot, ResearchError> {
        let mut map = self.map();
        if let Some(found) = map.get(run_id).filter(|slot| holds_run(slot)) {
            return Ok(Arc::clone(found));
        }
        let session = ResearchSession::resume(
            SqliteResearchStore::new(Arc::clone(storage)),
            SystemClock,
            run_id,
        )?;
        let shared = Arc::new(Mutex::new(Some(session)));
        map.insert(run_id.to_owned(), Arc::clone(&shared));
        Ok(shared)
    }

    fn contains(&self, run_id: &str) -> bool {
        self.map().get(run_id).is_some_and(holds_run)
    }

    fn live_ids(&self) -> HashSet<String> {
        self.map()
            .iter()
            .filter(|(_, slot)| holds_run(slot))
            .map(|(id, _)| id.clone())
            .collect()
    }

    pub(crate) fn remove(&self, run_id: &str) {
        self.map().remove(run_id);
    }

    /// Lets every live run go as it stands. Their turns find no run to settle as they stop, so a quit cancels none.
    pub(crate) fn detach_all(&self) {
        for (_, slot) in self.map().drain() {
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }
}

/// A resumed run waiting for its turn to start. A turn that never starts lets it go, so it is offered again.
pub struct ResumedRun(Option<LiveSlot>);

impl ResumedRun {
    pub(crate) fn new(slot: LiveSlot) -> Self {
        Self(Some(slot))
    }

    /// The run, for the turn that starts with it.
    pub(crate) fn claim(mut self) -> LiveSlot {
        self.0.take().unwrap_or_default()
    }
}

impl Drop for ResumedRun {
    fn drop(&mut self) {
        if let Some(slot) = self.0.take() {
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
        }
    }
}

/// The run a turn carries on after a restart, with what its model is told to do next. None when the run cannot
/// carry on, such as a settled one or one still planning: it is let go, as the window's resume does.
pub(crate) fn resumed(
    sessions: &Sessions,
    storage: &Arc<Storage>,
    run_id: &str,
) -> Option<(LiveSlot, String)> {
    let slot = sessions
        .get_or_resume(storage, run_id)
        .inspect_err(|error| tracing::warn!(target: SCOPE, %error, "research run not resumed"))
        .ok()?;
    let group = ResearchGroup::new(SqliteResearchStore::new(Arc::clone(storage)), SystemClock)
        .with_session(Arc::clone(&slot));
    match group.resume_prompt() {
        Some(prompt) => Some((slot, prompt)),
        None => {
            sessions.remove(run_id);
            None
        }
    }
}

/// Tells the windows how a live run stands, as every change these channels make does.
pub(crate) fn push_run(app: &AppHandle, slot: &LiveSlot) {
    let state = slot
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|session| json!({ "runId": session.run().id, "status": session.run().status, "run": session.run_view() }));
    if let Some(state) = state {
        super::emit(app, RUN_UPDATED, state);
    }
}

pub(crate) static SESSIONS: LazyLock<Sessions> = LazyLock::new(Sessions::default);
static NEXT_RUN_SEQ: AtomicU64 = AtomicU64::new(1);

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_millis()),
    )
    .unwrap_or(0)
}

/// Copies library.db's runs, sources, snapshots and notes into draggy.db once, returning how many. A run already
/// there is left alone, so a copy stopped halfway finishes on the next launch.
pub(crate) fn ensure_migrated(storage: &Storage, data_dir: &Path) -> Result<usize, String> {
    let text = |error: rusqlite::Error| error.to_string();
    if storage
        .get_value(MIGRATED_KEY)
        .map_err(|error| error.to_string())?
        .is_some()
    {
        return Ok(0);
    }
    let library = data_dir.join("library.db");
    let mut copied = 0;
    if library.exists() {
        let conn = Connection::open_with_flags(
            &library,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(text)?;
        for run in legacy_runs(&conn).map_err(text)? {
            let known = storage
                .get_research_run(&run.id)
                .map_err(|error| error.to_string())?;
            if known.is_none() {
                storage
                    .save_research_run(&run)
                    .map_err(|error| error.to_string())?;
                copied += 1;
            }
        }
    }
    storage
        .set_value(MIGRATED_KEY, &now_ms().to_string())
        .map_err(|error| error.to_string())?;
    tracing::info!(target: SCOPE, copied, "library.db research copied");
    Ok(copied)
}

/// Every run of an Electron-era library.db, with page text in place of snapshot hashes so draggy.db indexes it.
fn legacy_runs(conn: &Connection) -> rusqlite::Result<Vec<RunSave>> {
    let has_runs: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'research_runs')",
        [],
        |row| row.get(0),
    )?;
    if !has_runs {
        return Ok(Vec::new());
    }
    let mut runs = conn
        .prepare(
            "SELECT id, workspace_id, chat_id, question, depth, status, plan_json, started_at, ended_at, budget_used,
                    hosts_json, report_ref
             FROM research_runs ORDER BY started_at",
        )?
        .query_map([], |row| {
            let plan_json: String = row.get(6)?;
            Ok(RunSave {
                id: row.get(0)?,
                workspace_id: row.get(1)?,
                chat_id: row.get(2)?,
                question: row.get(3)?,
                depth: row.get(4)?,
                status: row.get(5)?,
                sub_questions: sub_questions(&plan_json),
                plan_json,
                started_at: row.get(7)?,
                ended_at: row.get(8)?,
                budget_used: row.get(9)?,
                hosts_json: row.get(10)?,
                report_ref: row.get(11)?,
                ..RunSave::default()
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut sources = conn.prepare(
        "SELECT s.id, s.url, s.canonical_url, s.title, s.site, s.author, s.published, s.fetched_at, s.status,
                s.snapshot_hash, p.markdown, p.metadata_json
         FROM research_sources s LEFT JOIN research_snapshots p ON p.hash = s.snapshot_hash
         WHERE s.run_id = ?1 ORDER BY s.rowid",
    )?;
    let mut notes = conn.prepare(
        "SELECT id, sub_question, claim, quote, source_id, confidence, verified
         FROM research_notes WHERE run_id = ?1 ORDER BY rowid",
    )?;
    for run in &mut runs {
        run.sources = sources
            .query_map([&run.id], |row| {
                Ok(SourceSave {
                    id: row.get(0)?,
                    url: row.get(1)?,
                    canonical_url: row.get(2)?,
                    title: row.get(3)?,
                    site: row.get(4)?,
                    author: row.get(5)?,
                    published: row.get(6)?,
                    fetched_at: row.get(7)?,
                    status: row.get(8)?,
                    snapshot_hash: row.get(9)?,
                    text: row.get(10)?,
                    metadata_json: row.get(11)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        run.notes = notes
            .query_map([&run.id], |row| {
                Ok(NoteSave {
                    id: row.get(0)?,
                    sub_question: row.get(1)?,
                    claim: row.get(2)?,
                    quote: row.get(3)?,
                    source_id: row.get(4)?,
                    confidence: row.get(5)?,
                    verified: row.get::<_, i64>(6)? == 1,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
    }
    Ok(runs)
}

fn sub_questions(plan_json: &str) -> Vec<String> {
    serde_json::from_str::<Value>(plan_json)
        .ok()
        .and_then(|plan| plan.get("subQuestions").cloned())
        .map(|list| {
            items(Some(&list))
                .into_iter()
                .map(|item| plain(Some(item)).unwrap_or_default())
                .collect()
        })
        .unwrap_or_default()
}

/// Copies the old library once, then drops runs past the research keep setting. Failures are logged and the app
/// goes on; a copy that failed is tried again at the next launch.
pub(crate) fn prune_at_start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let Some(storage) = state.storage.handle() else {
            return;
        };
        let dir = state.storage.data_dir().to_path_buf();
        let outcome = blocking(move || {
            let copied = ensure_migrated(&storage, &dir);
            let days = draggy_storage::retention_days(&research_keep(&dir));
            let pruned = storage
                .apply_research_retention(days, now_ms())
                .map_err(|error| error.to_string());
            (copied, pruned)
        })
        .await;
        let (copied, pruned) = match outcome {
            Ok(done) => done,
            Err(error) => (Err(error.to_string()), Ok(0)),
        };
        match copied {
            Ok(0) => {}
            Ok(count) => state.diag.info(
                "research",
                "runs copied from library.db",
                Some(json!({ "count": count })),
            ),
            Err(error) => state.diag.warn(
                "research",
                &format!("could not copy runs from library.db: {error}"),
                None,
            ),
        }
        match pruned {
            Ok(0) => {}
            Ok(count) => state.diag.info(
                "research",
                "old runs removed",
                Some(json!({ "count": count })),
            ),
            Err(error) => state.diag.warn(
                "research",
                &format!("could not prune old runs: {error}"),
                None,
            ),
        }
    });
}

/// The `researchKeep` setting, or "forever" when the settings are missing or unreadable.
fn research_keep(dir: &Path) -> String {
    let settings = crate::theme::saved_settings(&dir.join("draggy.db"))
        .and_then(|text| serde_json::from_str::<Value>(&text).ok());
    match settings
        .as_ref()
        .and_then(|value| value.get("researchKeep"))
    {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => "forever".to_owned(),
    }
}

/// The calls a live run answers, each on its own channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Start,
    Approve,
    Resume,
    Spend,
    RepeatSearch,
    RecordSearch,
    RecordReading,
    RecordRead,
    AddNote,
    Contradiction,
    SearchNotes,
    Nudge,
    Finish,
    Complete,
    Stop,
    Cancel,
    Detach,
    PrepareWire,
}

const SESSION_CHANNELS: [(&str, Op); 18] = [
    ("research:session:start", Op::Start),
    ("research:session:approve", Op::Approve),
    ("research:session:resume", Op::Resume),
    ("research:session:spend", Op::Spend),
    ("research:session:repeat-search", Op::RepeatSearch),
    ("research:session:record-search", Op::RecordSearch),
    ("research:session:record-reading", Op::RecordReading),
    ("research:session:record-read", Op::RecordRead),
    ("research:session:add-note", Op::AddNote),
    ("research:session:contradiction", Op::Contradiction),
    ("research:session:search-notes", Op::SearchNotes),
    ("research:session:nudge", Op::Nudge),
    ("research:session:finish", Op::Finish),
    ("research:session:complete", Op::Complete),
    ("research:session:stop", Op::Stop),
    ("research:session:cancel", Op::Cancel),
    ("research:session:detach", Op::Detach),
    ("research:session:prepare-wire", Op::PrepareWire),
];

pub fn register_all(registry: &mut Registry) {
    register!(registry, "research:list" => list);
    register!(registry, "research:get" => get);
    register!(registry, "research:save" => save);
    register!(registry, "research:remove" => remove);
    register!(registry, "research:search" => search_runs);
    register!(registry, "research:resumable" => resumable);
    register!(registry, "research:session:ready" => ready);
    for (channel, op) in SESSION_CHANNELS {
        registry.insert(
            channel,
            Box::new(move |app, args| Box::pin(session_channel(app, args, op))),
        );
    }
}

fn failure(error: impl std::fmt::Display) -> Value {
    json!({ "success": false, "error": error.to_string() })
}

/// Runs library work off the UI thread. A closed database answers as a failure.
async fn with_library<F>(app: &AppHandle, work: F) -> Result<Value, IpcError>
where
    F: FnOnce(&Arc<Storage>) -> Result<Value, String> + Send + 'static,
{
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return Ok(failure("The research library is not open."));
    };
    Ok(match blocking(move || work(&storage)).await? {
        Ok(value) => value,
        Err(error) => {
            tracing::warn!(target: SCOPE, "research call failed");
            failure(error)
        }
    })
}

fn summary_json(run: &RunSummary) -> Value {
    json!({
        "id": run.id,
        "workspaceId": run.workspace_id,
        "chatId": run.chat_id,
        "question": run.question,
        "depth": run.depth,
        "status": run.status,
        "startedAt": run.started_at,
        "endedAt": run.ended_at,
        "sourceCount": run.source_count,
        "noteCount": run.note_count,
    })
}

/// The `getRun` shape: the summary plus the parsed plan, the sources and notes without page text.
fn saved_json(run: &SavedRun) -> Value {
    let mut out = summary_json(&run.summary);
    out["plan"] = serde_json::from_str(&run.plan_json).unwrap_or(Value::Null);
    out["budgetUsed"] = json!(run.budget_used);
    out["contactedHosts"] = serde_json::from_str(&run.hosts_json).unwrap_or_else(|_| json!([]));
    out["reportRef"] = json!(run.report_ref);
    out["sources"] = run
        .sources
        .iter()
        .map(|source| {
            json!({
                "id": source.id,
                "url": source.url,
                "canonicalUrl": source.canonical_url,
                "title": source.title,
                "site": source.site,
                "author": source.author,
                "published": source.published,
                "fetchedAt": source.fetched_at,
                "status": source.status,
                "snapshotHash": source.snapshot_hash,
            })
        })
        .collect();
    out["notes"] = run
        .notes
        .iter()
        .map(|note| {
            json!({
                "id": note.id,
                "subQuestion": note.sub_question,
                "claim": note.claim,
                "quote": note.quote,
                "sourceId": note.source_id,
                "confidence": note.confidence,
                "verified": note.verified,
            })
        })
        .collect();
    out
}

fn hit_json(hit: &RunHit) -> Value {
    json!({ "runId": hit.run_id, "kind": hit.kind, "ref": hit.reference, "snippet": hit.snippet })
}

fn items(value: Option<&Value>) -> Vec<&Value> {
    value
        .and_then(Value::as_array)
        .map(|list| list.iter().collect())
        .unwrap_or_default()
}

fn plain(value: Option<&Value>) -> Option<String> {
    match value {
        None | Some(Value::Null) => None,
        Some(Value::String(text)) => Some(text.clone()),
        Some(other) => Some(other.to_string()),
    }
}

fn opt_text(value: Option<&Value>) -> Option<String> {
    plain(value).filter(|text| !text.is_empty())
}

fn text(value: &Value, key: &str) -> String {
    plain(value.get(key)).unwrap_or_default()
}

fn int(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(|number| {
        number
            .as_i64()
            .or_else(|| number.as_f64().map(|float| float as i64))
    })
}

/// A run as the renderer's `toRecord` sends it, in the shape the library stores.
fn record_from_json(run: &Value) -> RunSave {
    let plan = run.get("plan").cloned().unwrap_or(Value::Null);
    RunSave {
        id: text(run, "id"),
        workspace_id: opt_text(run.get("workspaceId")),
        chat_id: opt_text(run.get("chatId")),
        question: text(&plan, "question"),
        depth: text(&plan, "depth"),
        status: text(run, "status"),
        plan_json: plan.to_string(),
        sub_questions: items(plan.get("subQuestions"))
            .into_iter()
            .map(|item| plain(Some(item)).unwrap_or_default())
            .collect(),
        started_at: int(run, "startedAt").unwrap_or(0),
        ended_at: int(run, "endedAt"),
        budget_used: run.get("budgetUsed").and_then(Value::as_f64).unwrap_or(0.0),
        hosts_json: run
            .get("contactedHosts")
            .cloned()
            .unwrap_or_else(|| json!([]))
            .to_string(),
        report_ref: opt_text(run.get("reportRef")),
        sources: items(run.get("sources"))
            .into_iter()
            .map(|source| SourceSave {
                id: text(source, "id"),
                url: text(source, "url"),
                canonical_url: [
                    text(source, "canonicalUrl"),
                    text(source, "key"),
                    text(source, "url"),
                ]
                .into_iter()
                .find(|candidate| !candidate.is_empty())
                .unwrap_or_default(),
                title: text(source, "title"),
                site: opt_text(source.get("site")),
                author: opt_text(source.get("author")),
                published: opt_text(source.get("published")),
                fetched_at: int(source, "fetchedAt"),
                status: text(source, "status"),
                text: opt_text(source.get("text")),
                metadata_json: match source.get("metadata") {
                    None | Some(Value::Null) => None,
                    Some(other) => Some(other.to_string()),
                },
                snapshot_hash: opt_text(source.get("snapshotHash")),
            })
            .collect(),
        notes: items(run.get("notes"))
            .into_iter()
            .map(|note| NoteSave {
                id: text(note, "id"),
                sub_question: int(note, "subQuestion").unwrap_or(0),
                claim: text(note, "claim"),
                quote: text(note, "quote"),
                source_id: text(note, "sourceId"),
                confidence: text(note, "confidence"),
                verified: note
                    .get("verified")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            })
            .collect(),
    }
}

/// The project a list is limited to. A window that names none sends null, which limits nothing.
fn workspace_arg(args: &[Value]) -> Option<String> {
    args.first()
        .and_then(Value::as_str)
        .filter(|workspace| !workspace.is_empty())
        .map(str::to_owned)
}

async fn list(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = workspace_arg(&args);
    with_library(&app, move |storage| {
        let runs = storage
            .list_research_runs(workspace.as_deref(), LIST_LIMIT)
            .map_err(|error| error.to_string())?;
        Ok(json!({ "success": true, "runs": runs.iter().map(summary_json).collect::<Vec<_>>() }))
    })
    .await
}

/// Runs a restart can carry on: unsettled, with a ledger to rebuild them from, and not already live in memory.
fn resumable_runs(
    sessions: &Sessions,
    storage: &Storage,
    workspace: Option<&str>,
) -> Result<Vec<Value>, String> {
    let live = sessions.live_ids();
    let runs = storage
        .list_resumable_research_runs(workspace, LIST_LIMIT)
        .map_err(|error| error.to_string())?;
    let mut kept = Vec::new();
    for run in &runs {
        if live.contains(&run.id) {
            continue;
        }
        let events = storage
            .load_research_events(&run.id, None)
            .map_err(|error| error.to_string())?;
        if !events.is_empty() {
            kept.push(summary_json(run));
        }
    }
    Ok(kept)
}

/// Whether a run could start now: the store read `Op::Start` makes first, writing nothing.
fn store_ready(storage: &Storage) -> Result<Value, String> {
    storage
        .load_research_events("", None)
        .map_err(|error| error.to_string())?;
    Ok(json!({ "success": true }))
}

/// Asked before the plan card shows, so a store that cannot take a run never asks for approval.
async fn ready(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    with_library(&app, |storage| store_ready(storage)).await
}

async fn resumable(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = workspace_arg(&args);
    with_library(&app, move |storage| {
        let kept = resumable_runs(&SESSIONS, storage, workspace.as_deref())?;
        Ok(json!({ "success": true, "runs": kept }))
    })
    .await
}

async fn get(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = js_string(args.first());
    with_library(&app, move |storage| {
        let run = storage
            .get_research_run(&id)
            .map_err(|error| error.to_string())?;
        Ok(json!({ "success": true, "run": run.as_ref().map(saved_json) }))
    })
    .await
}

async fn save(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let run = record_from_json(args.first().unwrap_or(&Value::Null));
    with_library(&app, move |storage| {
        storage
            .save_research_run(&run)
            .map_err(|error| error.to_string())?;
        tracing::info!(target: SCOPE, sources = run.sources.len(), notes = run.notes.len(), "run saved");
        Ok(json!({ "success": true }))
    })
    .await
}

async fn remove(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = js_string(args.first());
    SESSIONS.remove(&id);
    with_library(&app, move |storage| {
        storage
            .remove_research_run(&id)
            .map_err(|error| error.to_string())?;
        Ok(json!({ "success": true }))
    })
    .await
}

async fn search_runs(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let query = js_string(args.first());
    let options = args.get(1).cloned().unwrap_or(Value::Null);
    let run_id = opt_text(options.get("runId"));
    let limit = options
        .get("limit")
        .and_then(Value::as_f64)
        .map_or(SEARCH_LIMIT, |limit| limit.max(0.0) as usize);
    with_library(&app, move |storage| {
        let hits = storage
            .search_research(&query, run_id.as_deref(), limit)
            .map_err(|error| error.to_string())?;
        Ok(json!({ "success": true, "hits": hits.iter().map(hit_json).collect::<Vec<_>>() }))
    })
    .await
}

/// What every session answer carries: the run's id, status, view and model footer.
fn run_state(session: &LiveSession) -> Value {
    json!({
        "runId": session.run().id,
        "status": session.run().status,
        "run": session.run_view(),
        "footer": session.run_footer(),
    })
}

fn kind_arg(value: Option<&Value>) -> SourceKind {
    let wanted = value.and_then(Value::as_str).unwrap_or("web");
    SourceKind::ALL
        .into_iter()
        .find(|kind| kind.as_str() == wanted)
        .unwrap_or_default()
}

fn page_arg(value: &Value) -> PageRead {
    PageRead {
        url: text(value, "url"),
        title: opt_text(value.get("title")),
        text: opt_text(value.get("text")),
        site: opt_text(value.get("site")),
        published: opt_text(value.get("published")),
        author: opt_text(value.get("author")),
        kind: kind_arg(value.get("kind")),
        ok: value.get("ok").and_then(Value::as_bool).unwrap_or(false),
        oa_provider: opt_text(value.get("oaProvider")),
        rescued_url: opt_text(value.get("rescuedUrl")),
    }
}

fn merged(state: Value, extra: Value) -> Value {
    let mut out = json!({ "success": true });
    for part in [state, extra] {
        if let (Value::Object(target), Value::Object(source)) = (&mut out, part) {
            target.extend(source);
        }
    }
    out
}

/// One call on a live run. Returns the answer and whether the run changed, so the window is told.
fn session_call(
    sessions: &Sessions,
    storage: &Arc<Storage>,
    op: Op,
    args: &[Value],
) -> Result<(Value, bool), ResearchError> {
    let arg = |at: usize| args.get(at).cloned().unwrap_or(Value::Null);
    let arg_text = |at: usize| plain(args.get(at)).unwrap_or_default();
    if op == Op::Start {
        let options = arg(0);
        let plan = read_plan(&options["plan"])
            .ok_or_else(|| ResearchError::Model("the research plan has no question".to_owned()))?;
        let id = opt_text(options.get("id")).unwrap_or_else(|| {
            let seq = NEXT_RUN_SEQ.fetch_add(1, Ordering::Relaxed);
            format!("research-{}-{seq}", now_ms())
        });
        if sessions.contains(&id) {
            return Err(ResearchError::Model(format!(
                "research run '{id}' is already active"
            )));
        }
        let existing = storage.load_research_events(&id, None)?;
        if !existing.is_empty() {
            return Err(ResearchError::Model(format!(
                "research run '{id}' already exists"
            )));
        }
        let session = ResearchSession::start(
            SqliteResearchStore::new(Arc::clone(storage)),
            SystemClock,
            &id,
            plan,
            opt_text(options.get("workspaceId")),
            opt_text(options.get("chatId")),
        )?;
        let state = run_state(&session);
        sessions.insert(session);
        return Ok((merged(state, Value::Null), true));
    }
    let run_id = arg_text(0);
    if op == Op::Detach {
        sessions.remove(&run_id);
        return Ok((json!({ "success": true }), false));
    }
    let shared = sessions.get_or_resume(storage, &run_id)?;
    let mut guard = shared.lock().unwrap_or_else(PoisonError::into_inner);
    // The turn that held it let it go between the lookup and here.
    let Some(session) = guard.as_mut() else {
        return Err(ResearchError::Model(format!(
            "research run '{run_id}' is not live"
        )));
    };
    let (extra, changed) = match op {
        Op::Start | Op::Detach => (Value::Null, false),
        Op::Resume => (Value::Null, false),
        Op::Approve => {
            let edited = args.get(1).and_then(read_plan);
            session.approve_plan(edited)?;
            (Value::Null, true)
        }
        Op::Spend => (json!({ "stop": session.spend_call()? }), true),
        Op::RepeatSearch => (
            json!({ "urls": session.repeated_search(&arg_text(1), kind_arg(args.get(2))) }),
            false,
        ),
        Op::RecordSearch => {
            let urls = items(args.get(3))
                .into_iter()
                .filter_map(|url| url.as_str().map(str::to_owned))
                .collect();
            session.record_search(&arg_text(1), kind_arg(args.get(2)), urls)?;
            (Value::Null, true)
        }
        Op::RecordReading => {
            session.record_reading(&arg_text(1))?;
            (Value::Null, true)
        }
        Op::RecordRead => {
            let source = session.record_read(page_arg(&arg(1)))?;
            if let Some(rescued) = source
                .as_ref()
                .and_then(|source| source.rescued_url.clone())
            {
                session.record_contact(&rescued)?;
            }
            (json!({ "source": source }), true)
        }
        Op::AddNote => match session.add_note(&NoteInput::from_args(&arg(1)))? {
            Ok(note) => (json!({ "note": note }), true),
            Err(rejection) => (json!({ "rejected": rejection.message() }), false),
        },
        Op::Contradiction => {
            match session.record_contradiction(&arg_text(1), &arg_text(2), &arg_text(3))? {
                Ok(contradiction) => (json!({ "contradiction": contradiction }), true),
                Err(reason) => (json!({ "rejected": reason }), false),
            }
        }
        Op::SearchNotes => (
            json!({ "notes": session.search_notes(&arg_text(1)) }),
            false,
        ),
        Op::Nudge => {
            let nudge = session.gather_nudge()?;
            let changed = nudge.is_some();
            (json!({ "nudge": nudge }), changed)
        }
        Op::Finish => {
            let answer = match session.request_finish()? {
                FinishOutcome::Refused(text) => json!({ "outcome": "refused", "text": text }),
                FinishOutcome::Held(text) => json!({ "outcome": "held", "text": text }),
                FinishOutcome::Ready { brief, dropped } => {
                    json!({ "outcome": "ready", "text": brief, "dropped": dropped })
                }
            };
            (answer, true)
        }
        Op::Complete => {
            let check = session.complete_with_report(&arg_text(1), opt_text(args.get(2)))?;
            (json!({ "check": check }), true)
        }
        Op::Stop => (json!({ "stopped": session.stop_gathering()? }), true),
        Op::Cancel => (json!({ "cancelled": session.cancel()? }), true),
        Op::PrepareWire => {
            let mut wire: Vec<Value> = items(args.get(1)).into_iter().cloned().collect();
            let roles: Vec<String> = wire.iter().map(|entry| text(entry, "role")).collect();
            let mut contents: Vec<String> =
                wire.iter().map(|entry| text(entry, "content")).collect();
            let mut entries: Vec<WireMessageRef<'_>> = roles
                .iter()
                .zip(contents.iter_mut())
                .map(|(role, content)| WireMessageRef { role, content })
                .collect();
            let (receipts, dropped) = session.prepare_wire(&mut entries);
            drop(entries);
            for (entry, content) in wire.iter_mut().zip(contents) {
                entry["content"] = json!(content);
            }
            (
                json!({ "wire": wire, "receipts": receipts, "dropped": dropped }),
                false,
            )
        }
    };
    let state = run_state(session);
    if session.run().status.is_settled() {
        drop(guard);
        sessions.remove(&run_id);
    }
    Ok((merged(state, extra), changed))
}

async fn session_channel(app: AppHandle, args: Vec<Value>, op: Op) -> Result<Value, IpcError> {
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return Ok(failure("The research library is not open."));
    };
    let answer = blocking(move || session_call(&SESSIONS, &storage, op, &args)).await?;
    Ok(match answer {
        Ok((value, changed)) => {
            if changed {
                super::emit(
                    &app,
                    RUN_UPDATED,
                    json!({ "runId": value["runId"], "status": value["status"], "run": value["run"] }),
                );
            }
            value
        }
        Err(error) => {
            tracing::warn!(target: SCOPE, ?op, "research session call failed");
            failure(error)
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The research DDL Electron-era builds wrote into library.db.
    const LEGACY_SCHEMA: &str = "
      CREATE TABLE research_runs (id TEXT PRIMARY KEY, workspace_id TEXT, chat_id TEXT, question TEXT NOT NULL,
        depth TEXT NOT NULL, status TEXT NOT NULL, plan_json TEXT NOT NULL, started_at INTEGER NOT NULL,
        ended_at INTEGER, budget_used REAL NOT NULL DEFAULT 0, hosts_json TEXT NOT NULL DEFAULT '[]', report_ref TEXT);
      CREATE TABLE research_snapshots (hash TEXT PRIMARY KEY, markdown TEXT NOT NULL,
        metadata_json TEXT NOT NULL DEFAULT '{}');
      CREATE TABLE research_sources (id TEXT NOT NULL, run_id TEXT NOT NULL, url TEXT NOT NULL,
        canonical_url TEXT NOT NULL, title TEXT NOT NULL DEFAULT '', site TEXT, author TEXT, published TEXT,
        fetched_at INTEGER, status TEXT NOT NULL, snapshot_hash TEXT, PRIMARY KEY (run_id, id));
      CREATE TABLE research_notes (id TEXT NOT NULL, run_id TEXT NOT NULL, sub_question INTEGER NOT NULL,
        claim TEXT NOT NULL, quote TEXT NOT NULL, source_id TEXT NOT NULL, confidence TEXT NOT NULL,
        verified INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (run_id, id));
    ";

    fn legacy_library(dir: &Path) -> Vec<u8> {
        let path = dir.join("library.db");
        let conn = Connection::open(&path).expect("open library");
        conn.execute_batch(LEGACY_SCHEMA).expect("schema");
        conn.execute_batch(
            "INSERT INTO research_runs VALUES ('e1', 'default', 'chat-9', 'Why is the sky blue', 'deep', 'done',
               '{\"question\":\"Why is the sky blue\",\"subQuestions\":[\"Rayleigh scattering\"],\"depth\":\"deep\"}',
               5, 9, 0.25, '[\"example.org\"]', NULL);
             INSERT INTO research_snapshots VALUES ('h1', 'Rayleigh scattering makes the sky blue.', '{}');
             INSERT INTO research_sources VALUES ('s1', 'e1', 'https://example.org/sky', 'https://example.org/sky',
               'Sky', NULL, NULL, NULL, 7, 'read', 'h1');
             INSERT INTO research_notes VALUES ('n1', 'e1', 1, 'Scattering', 'Rayleigh scattering makes the sky blue.',
               's1', 'confirmed', 1);",
        )
        .expect("rows");
        drop(conn);
        std::fs::read(path).expect("bytes")
    }

    #[test]
    fn library_runs_are_copied_once_and_library_db_is_left_untouched() {
        let dir = tempfile::tempdir().expect("temp dir");
        let before = legacy_library(dir.path());
        let storage = Storage::open(dir.path()).expect("open");

        assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
        let run = storage
            .get_research_run("e1")
            .expect("get")
            .expect("copied");
        assert_eq!(run.summary.chat_id.as_deref(), Some("chat-9"));
        assert_eq!(run.summary.source_count, 1);
        assert_eq!(run.notes.len(), 1);
        assert!(run.notes[0].verified);
        let hash = run.sources[0].snapshot_hash.clone().expect("snapshot");
        assert_eq!(
            storage
                .research_snapshot(&hash)
                .expect("snapshot")
                .map(|(text, _)| text),
            Some("Rayleigh scattering makes the sky blue.".to_owned())
        );
        let hits = storage
            .search_research("rayleigh", None, 5)
            .expect("search");
        assert!(hits.iter().any(|hit| hit.kind == "source"), "{hits:?}");
        assert_eq!(
            saved_json(&run)["plan"]["subQuestions"][0],
            "Rayleigh scattering"
        );

        storage.remove_research_run("e1").expect("remove");
        assert_eq!(
            ensure_migrated(&storage, dir.path()),
            Ok(0),
            "the copy runs once"
        );
        assert!(storage.get_research_run("e1").expect("get").is_none());
        assert_eq!(
            std::fs::read(dir.path().join("library.db")).expect("bytes"),
            before
        );
    }

    #[test]
    fn a_copy_stopped_halfway_finishes_without_overwriting_newer_runs() {
        let dir = tempfile::tempdir().expect("temp dir");
        legacy_library(dir.path());
        let storage = Storage::open(dir.path()).expect("open");
        let newer = RunSave {
            id: "e1".into(),
            question: "Newer".into(),
            depth: "quick".into(),
            status: "done".into(),
            plan_json: "{}".into(),
            hosts_json: "[]".into(),
            ..RunSave::default()
        };
        storage.save_research_run(&newer).expect("save");
        assert_eq!(ensure_migrated(&storage, dir.path()), Ok(0));
        let kept = storage.get_research_run("e1").expect("get").expect("run");
        assert_eq!(kept.summary.question, "Newer");
    }

    #[test]
    fn no_library_db_only_marks_the_copy_done() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open(dir.path()).expect("open");
        assert_eq!(ensure_migrated(&storage, dir.path()), Ok(0));
        assert!(storage.get_value(MIGRATED_KEY).expect("kv").is_some());
        assert!(!dir.path().join("library.db").exists());
    }

    #[test]
    fn a_rebuild_that_keeps_the_runs_does_not_bring_back_a_deleted_one() {
        let dir = tempfile::tempdir().expect("temp dir");
        legacy_library(dir.path());
        let storage = Storage::open(dir.path()).expect("open");
        assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
        storage.remove_research_run("e1").expect("remove");
        drop(storage);

        let storage = crate::storage::rebuilt(dir.path(), None);
        assert_eq!(ensure_migrated(&storage, dir.path()), Ok(0));
        assert!(storage.get_research_run("e1").expect("get").is_none());
    }

    #[test]
    fn a_rebuild_that_loses_the_runs_copies_them_from_library_db_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        legacy_library(dir.path());
        let storage = Storage::open(dir.path()).expect("open");
        assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
        drop(storage);

        let storage = crate::storage::rebuilt(dir.path(), Some("research_runs"));
        assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
        assert!(storage.get_research_run("e1").expect("get").is_some());
    }

    #[test]
    fn a_renderer_record_round_trips_through_the_library() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open(dir.path()).expect("open");
        let record = json!({
            "id": "r1", "workspaceId": "default", "status": "done",
            "startedAt": 1000, "budgetUsed": 0.5, "contactedHosts": ["example.org"],
            "plan": { "question": "why is the sky blue", "depth": "quick", "subQuestions": ["rayleigh"] },
            "sources": [{
                "id": "s1", "url": "https://example.org/sky", "key": "https://example.org/sky",
                "title": "Sky", "status": "read", "text": "Rayleigh scattering explains it.",
                "metadata": { "lang": "en" }
            }],
            "notes": [{ "id": "n1", "subQuestion": 1, "claim": "scatter", "quote": "Rayleigh",
                "sourceId": "s1", "confidence": "confirmed", "verified": true }]
        });
        storage
            .save_research_run(&record_from_json(&record))
            .expect("save");
        let got = saved_json(&storage.get_research_run("r1").expect("get").expect("run"));
        assert_eq!(got["sourceCount"], 1);
        assert_eq!(got["plan"]["depth"], "quick");
        assert_eq!(got["contactedHosts"], json!(["example.org"]));
        assert_eq!(got["sources"][0]["canonicalUrl"], "https://example.org/sky");
        assert!(got["sources"][0].get("text").is_none());
        assert_eq!(got["notes"][0]["verified"], true);
        let hits = storage
            .search_research("rayleigh", None, 5)
            .expect("search");
        assert_eq!(hit_json(&hits[0])["runId"], "r1");
    }

    fn call(sessions: &Sessions, storage: &Arc<Storage>, op: Op, args: Value) -> Value {
        let args = args.as_array().cloned().unwrap_or_default();
        session_call(sessions, storage, op, &args)
            .unwrap_or_else(|error| panic!("{op:?}: {error}"))
            .0
    }

    const PAGE: &str = "The harbour bridge opened in 1932 after eight years of work. It carries eight lanes of traffic.";

    #[test]
    fn a_session_lives_through_its_channels_and_resumes_after_the_app_quits() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let sessions = Sessions::default();
        let plan = json!({ "question": "When did the harbour bridge open?",
            "subQuestions": "Opening | When did it open?\nLanes | How many lanes?", "depth": "standard" });
        let started = call(
            &sessions,
            &storage,
            Op::Start,
            json!([{ "id": "run-1", "plan": plan, "chatId": "c1" }]),
        );
        assert_eq!(started["status"], "planning");
        let approved = call(&sessions, &storage, Op::Approve, json!(["run-1"]));
        assert_eq!(approved["status"], "gathering");
        assert_eq!(
            call(&sessions, &storage, Op::Spend, json!(["run-1"]))["stop"],
            false
        );
        call(
            &sessions,
            &storage,
            Op::RecordSearch,
            json!([
                "run-1",
                "harbour bridge",
                "web",
                ["https://example.org/bridge"]
            ]),
        );
        let repeat = call(
            &sessions,
            &storage,
            Op::RepeatSearch,
            json!(["run-1", "Harbour Bridge!", "web"]),
        );
        assert_eq!(repeat["urls"], json!(["https://example.org/bridge"]));
        call(
            &sessions,
            &storage,
            Op::RecordReading,
            json!(["run-1", "https://example.org/bridge"]),
        );
        let read = call(
            &sessions,
            &storage,
            Op::RecordRead,
            json!(["run-1", {
                "url": "https://example.org/bridge", "title": "Bridge", "text": PAGE, "ok": true,
                "oaProvider": "europepmc", "rescuedUrl": "https://europepmc.org/article/PMC/PMC1"
            }]),
        );
        assert_eq!(read["source"]["id"], "s1");
        assert_eq!(read["source"]["oaProvider"], "europepmc");
        assert!(
            read["run"]["hosts"]
                .as_array()
                .expect("hosts")
                .contains(&json!("europepmc.org"))
        );
        let note = call(
            &sessions,
            &storage,
            Op::AddNote,
            json!(["run-1", {
            "sub_question": 1, "claim": "It opened in 1932.",
            "quote": "The harbour bridge opened in 1932 after eight years of work.", "source_id": "s1" }]),
        );
        assert_eq!(note["note"]["id"], "n1");
        let rejected = call(
            &sessions,
            &storage,
            Op::AddNote,
            json!(["run-1", {
            "claim": "x", "quote": "Not on the page at all.", "source_id": "s1" }]),
        );
        assert!(
            rejected["rejected"]
                .as_str()
                .expect("why")
                .contains("not found")
        );

        // The app quits: the handles go, nothing is settled, and the run is offered for resuming.
        sessions.detach_all();
        let resumable = storage
            .list_resumable_research_runs(None, 10)
            .expect("list");
        assert_eq!(resumable[0].id, "run-1");
        let resumed = call(&sessions, &storage, Op::Resume, json!(["run-1"]));
        assert_eq!(resumed["status"], "gathering");
        assert_eq!(
            resumed["run"]["sources"][0]["rescuedUrl"],
            "https://europepmc.org/article/PMC/PMC1"
        );
        let second = call(
            &sessions,
            &storage,
            Op::AddNote,
            json!(["run-1", {
            "sub_question": 2, "claim": "Eight lanes.", "quote": "It carries eight lanes of traffic.", "source_id": "s1" }]),
        );
        assert_eq!(
            second["note"]["id"], "n2",
            "the page came back with the resume"
        );
        let contradiction = call(
            &sessions,
            &storage,
            Op::Contradiction,
            json!(["run-1", "n1", "n2", "Dates"]),
        );
        assert_eq!(contradiction["contradiction"]["id"], "c1");
        assert_eq!(contradiction["run"]["contradictions"][0]["id"], "c1");
        let found = call(
            &sessions,
            &storage,
            Op::SearchNotes,
            json!(["run-1", "lanes"]),
        );
        assert_eq!(found["notes"][0]["id"], "n2");
        let wire = call(
            &sessions,
            &storage,
            Op::PrepareWire,
            json!(["run-1", [
            { "role": "tool", "content": "TOOL RESULT (read_url):\nSource id: s1. Title: Bridge\n\nlong page text" }]]),
        );
        assert!(
            wire["wire"][0]["content"]
                .as_str()
                .expect("content")
                .contains("n1")
        );
        assert_eq!(
            call(&sessions, &storage, Op::Stop, json!(["run-1"]))["stopped"],
            true
        );
        let finished = call(&sessions, &storage, Op::Finish, json!(["run-1"]));
        assert_eq!(finished["outcome"], "ready");
        let done = call(
            &sessions,
            &storage,
            Op::Complete,
            json!(["run-1", "Opened in 1932 [n1], eight lanes [n2]."]),
        );
        assert_eq!(done["status"], "done");
        assert!(
            sessions.map().is_empty(),
            "a settled run lets go of its handle"
        );
        let saved = storage
            .get_research_run("run-1")
            .expect("get")
            .expect("run");
        assert_eq!(saved.summary.status, "done");
        assert!(
            storage
                .list_resumable_research_runs(None, 10)
                .expect("list")
                .is_empty()
        );
    }

    #[test]
    fn cancelling_settles_the_run_and_an_unknown_run_is_an_error() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let sessions = Sessions::default();
        let plan = json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" });
        call(
            &sessions,
            &storage,
            Op::Start,
            json!([{ "id": "run-2", "plan": plan }]),
        );
        call(&sessions, &storage, Op::Approve, json!(["run-2"]));
        assert_eq!(
            call(&sessions, &storage, Op::Cancel, json!(["run-2"]))["cancelled"],
            true
        );
        let runs = storage.list_research_runs(None, 10).expect("list");
        assert_eq!(runs[0].status, "cancelled");
        assert!(session_call(&sessions, &storage, Op::Spend, &[json!("nope")]).is_err());
        assert!(
            session_call(&sessions, &storage, Op::Start, &[json!({ "plan": {} })]).is_err(),
            "a plan without a question starts nothing"
        );
    }

    #[test]
    fn every_session_channel_is_registered() {
        let channels = Registry::build().channels();
        for (channel, _) in SESSION_CHANNELS {
            assert!(channels.contains(&channel), "{channel}");
        }
        assert!(channels.contains(&"research:resumable"));
        assert!(channels.contains(&"research:session:ready"));
    }

    #[test]
    fn ready_answers_for_the_store_a_run_would_use_and_writes_no_run() {
        let ready = |db: &crate::storage::Db| {
            db.handle()
                .is_some_and(|storage| store_ready(&storage).is_ok())
        };
        let dir = tempfile::tempdir().expect("temp dir");
        let db = crate::storage::Db::open(dir.path(), &crate::storage::test_diag(dir.path()));
        assert!(ready(&db));
        let storage = db.handle().expect("open");
        assert!(
            storage
                .list_research_runs(None, 10)
                .expect("list")
                .is_empty()
        );
        db.close();
        assert!(!ready(&db), "a closed store takes no run");

        let file = dir.path().join("not-a-folder");
        std::fs::write(&file, b"").expect("file");
        let unopened = crate::storage::Db::open(&file, &crate::storage::test_diag(dir.path()));
        assert!(!ready(&unopened), "a store that never opened takes no run");
    }

    /// A run a turn started and approved, in a slot the turn holds, as the research group keeps it.
    fn turn_run(storage: &Arc<Storage>, id: &str) -> LiveSlot {
        let plan =
            read_plan(&json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" }))
                .expect("plan");
        let mut session = ResearchSession::start(
            SqliteResearchStore::new(Arc::clone(storage)),
            SystemClock,
            id,
            plan,
            None,
            Some("chat-1".to_owned()),
        )
        .expect("started");
        session.approve_plan(None).expect("approved");
        Arc::new(Mutex::new(Some(session)))
    }

    fn status(slot: &LiveSlot) -> Option<draggy_research::types::RunStatus> {
        slot.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|session| session.run().status)
    }

    #[test]
    fn a_window_that_names_no_project_is_offered_every_interrupted_run() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        drop(turn_run(&storage, "run-left"));
        // After a restart nothing is live; the banner and the library call with no project, which arrives as null.
        let sessions = Sessions::default();
        for args in [vec![Value::Null], Vec::new()] {
            let workspace = workspace_arg(&args);
            let offered =
                resumable_runs(&sessions, &storage, workspace.as_deref()).expect("resumable");
            assert_eq!(offered.len(), 1, "{args:?}");
            assert_eq!(offered[0]["id"], "run-left");
            let listed = storage
                .list_research_runs(workspace.as_deref(), LIST_LIMIT)
                .expect("list");
            assert_eq!(listed.len(), 1, "{args:?}");
        }
        assert_eq!(workspace_arg(&[json!("ws-1")]).as_deref(), Some("ws-1"));
    }

    #[test]
    fn the_cards_stop_acts_on_the_run_a_turn_holds() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let sessions = Sessions::default();
        let slot = turn_run(&storage, "run-core");
        sessions.adopt("run-core", &slot);
        assert_eq!(
            call(&sessions, &storage, Op::Stop, json!(["run-core"]))["stopped"],
            json!(true)
        );
        // One session: the turn's own copy changed, and the channels did not rebuild a second from the ledger.
        assert_eq!(
            status(&slot),
            Some(draggy_research::types::RunStatus::Writing)
        );
        let found = sessions.get_or_resume(&storage, "run-core").expect("live");
        assert!(Arc::ptr_eq(&found, &slot));
    }

    #[test]
    fn a_turns_live_run_is_not_offered_for_resuming_until_the_turn_lets_it_go() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let sessions = Sessions::default();
        let slot = turn_run(&storage, "run-core");
        sessions.adopt("run-core", &slot);
        let listed = || {
            resumable_runs(&sessions, &storage, None)
                .expect("resumable")
                .len()
        };
        assert_eq!(listed(), 0);
        *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
        assert_eq!(listed(), 1);
    }

    #[test]
    fn a_resumed_turn_carries_on_only_a_run_that_can_go_on() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let sessions = Sessions::default();
        // The app quit during these runs: only their ledgers are left.
        drop(turn_run(&storage, "run-open"));
        let settled = turn_run(&storage, "run-done");
        settled
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_mut()
            .expect("run")
            .cancel()
            .expect("cancelled");
        drop(settled);
        let plan = json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" });
        call(
            &sessions,
            &storage,
            Op::Start,
            json!([{ "id": "run-planning", "plan": plan }]),
        );
        sessions.detach_all();

        let (slot, prompt) = resumed(&sessions, &storage, "run-open").expect("carried on");
        assert!(prompt.contains("Search and read"), "{prompt}");
        assert!(Arc::ptr_eq(
            &sessions.get_or_resume(&storage, "run-open").expect("live"),
            &slot
        ));
        for run_id in ["run-done", "run-planning", "run-unknown"] {
            assert!(resumed(&sessions, &storage, run_id).is_none(), "{run_id}");
            assert!(!sessions.contains(run_id), "{run_id}");
        }
    }

    #[test]
    fn duplicate_start_is_refused_and_resumable_skips_live_runs() {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let sessions = Sessions::default();
        let plan = json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" });
        call(
            &sessions,
            &storage,
            Op::Start,
            json!([{ "id": "run-dup", "plan": plan }]),
        );
        assert!(
            session_call(
                &sessions,
                &storage,
                Op::Start,
                &[json!({ "id": "run-dup", "plan": plan })]
            )
            .is_err(),
            "a live run id cannot be overwritten"
        );
        assert!(
            resumable_runs(&sessions, &storage, None)
                .expect("resumable")
                .is_empty(),
            "a live run is not offered for resuming"
        );
        sessions.detach_all();
        assert_eq!(
            resumable_runs(&sessions, &storage, None)
                .expect("resumable")
                .len(),
            1,
            "once detached the run is offered for resuming"
        );
        assert!(
            session_call(
                &sessions,
                &storage,
                Op::Start,
                &[json!({ "id": "run-dup", "plan": plan })]
            )
            .is_err(),
            "an existing detached run id cannot be overwritten"
        );
    }

    #[test]
    fn legacy_reads_tolerate_a_library_without_research_tables() {
        let conn = Connection::open_in_memory().expect("open");
        assert!(legacy_runs(&conn).expect("runs").is_empty());
    }
}
