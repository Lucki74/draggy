//! Handlers for the research channels, on draggy.db through `draggy_research`. Runs saved by older builds in
//! library.db are copied over once. After that, only runs deleted here are removed from library.db.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent_tools::research::{ResearchGroup, SharedSession};
use draggy_research::ResearchError;
use draggy_research::machine::NoteInput;
use draggy_research::normalize::read_plan;
use draggy_research::receipts::WireMessageRef;
use draggy_research::session::{FinishOutcome, PageRead, ResearchSession};
use draggy_research::store::{OwnedSqliteResearchStore, SqliteResearchStore};
use draggy_research::types::SourceKind;
use draggy_storage::{
    LIBRARY_COPIED_KEY, NoteSave, RunHit, RunSave, RunSummary, SavedRun, SourceSave, Storage,
};
use rusqlite::{Connection, OpenFlags};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::storage::{blocking, js_string, sweep_research};
use super::{IpcError, Registry};
use crate::AppState;
use crate::run_clock::RunClock;

const LIST_LIMIT: usize = 100;
const SEARCH_LIMIT: usize = 20;
/// Tracing target for the research library. Logs carry counts and outcomes, never run text or queries.
const SCOPE: &str = "research.library";
/// Pushed to the window after every change to a live run.
const RUN_UPDATED: &str = "research:run-updated";

pub(crate) type LiveSession = ResearchSession<OwnedSqliteResearchStore, RunClock>;
/// One live run, held by these channels and by the turn whose research group works on it. Empty once the run was
/// let go; empty or settled counts as not live.
pub(crate) type LiveSlot = SharedSession<OwnedSqliteResearchStore, RunClock>;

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
            RunClock,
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
    let group = ResearchGroup::new(SqliteResearchStore::new(Arc::clone(storage)), RunClock)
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
        .get_value(LIBRARY_COPIED_KEY)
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
        .set_value(LIBRARY_COPIED_KEY, &now_ms().to_string())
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
            // For the runs just pruned, and for a sweep the app was closed in.
            if let Err(error) = storage.drop_deleted_library_research(&dir) {
                tracing::warn!(target: SCOPE, error = %error, "deleted runs stay in library.db until the next sweep");
            }
            (copied, pruned)
        })
        .await;
        super::project_files::drop_left_over(&app).await;
        super::library::drop_left_over(&app).await;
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
    let answer = with_library(&app, move |storage| {
        storage
            .remove_research_run(&id)
            .map_err(|error| error.to_string())?;
        Ok(json!({ "success": true }))
    })
    .await;
    sweep_research(&app);
    answer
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
            RunClock,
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
mod tests;
