//! Handlers for the library channels: a folder index in library.db, searched by keyword and vector and fused by rank.

mod chunk;
pub(super) mod scan;
mod stack;
mod store;

use std::collections::{HashMap, HashSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use draggy_diagnostics::Diagnostics;
use draggy_engine::binary_manager::find_llama_binary;
use draggy_knowledge::VectorStore;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use super::storage::{blocking, js_string};
use super::{IpcError, Registry, emit};
use crate::AppState;
use crate::engines::embed_server;
use crate::engines::{Engines, host_platform};
use chunk::{CANDIDATE_DEPTH, Chunk, fuse, normalise, rank_chunks};
use scan::{FileInfo, Walked};
pub(super) use store::DEFAULT_EMBED_MODEL;
use store::{DEFAULT_WORKSPACE, FileRow, Hit, MAX_INDEXED_CHUNKS, Store};

const EMBED_BATCH: usize = 16;
const NOT_AVAILABLE: &str = "embedding model not available";
const FOLDER_GONE: &str = "That folder no longer exists.";
const FOLDER_NOT_READ: &str = "That folder can't be read, or its drive isn't connected. What was already indexed from it is kept.";

pub type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Turns passages into vectors. The engine-backed one starts the embedding server on first use.
pub trait Embedder: Send + Sync {
    fn available<'a>(&'a self, model: &'a str) -> Pending<'a, bool>;
    fn embed<'a>(
        &'a self,
        model: &'a str,
        inputs: Vec<String>,
    ) -> Pending<'a, Result<Vec<Vec<f32>>, String>>;
    /// The words the model expects before a question and before a passage.
    fn prefixes(&self) -> (&'static str, &'static str) {
        ("", "")
    }
}

/// Vectors from the embedding server in the engines, started on first use.
struct EngineEmbedder {
    engines: Arc<Engines>,
    diag: Arc<Diagnostics>,
}

impl EngineEmbedder {
    fn new(app: &AppHandle) -> Self {
        let state = app.state::<AppState>();
        Self {
            engines: Arc::clone(&state.engines),
            diag: Arc::clone(&state.diag),
        }
    }
}

/// The library's embedding model for `code_search`, which ranks its candidates by meaning when the model is on this
/// computer and lexically when it is not. The first text is the question.
struct CodeEmbedder {
    inner: EngineEmbedder,
    runtime: tokio::runtime::Handle,
}

impl draggy_repomap::Embedder for CodeEmbedder {
    fn embed(&self, texts: &[String]) -> Option<Vec<Vec<f32>>> {
        let work = async {
            let model = embed_server::best_present(&self.inner.engines.models_dir())
                .unwrap_or(DEFAULT_EMBED_MODEL);
            if !self.inner.available(model).await {
                return None;
            }
            let (question, passage) = embed_server::prefixes(model);
            let texts: Vec<String> = texts
                .iter()
                .enumerate()
                .map(|(at, text)| format!("{}{text}", if at == 0 { question } else { passage }))
                .collect();
            let mut vectors = Vec::with_capacity(texts.len());
            for batch in texts.chunks(EMBED_BATCH) {
                vectors.extend(self.inner.embed(model, batch.to_vec()).await.ok()?);
            }
            Some(vectors)
        };
        if tokio::runtime::Handle::try_current().is_ok() {
            tokio::task::block_in_place(|| self.runtime.block_on(work))
        } else {
            self.runtime.block_on(work)
        }
    }
}

pub(crate) fn code_embedder(
    app: &AppHandle,
    runtime: tokio::runtime::Handle,
) -> Arc<dyn draggy_repomap::Embedder> {
    Arc::new(CodeEmbedder {
        inner: EngineEmbedder::new(app),
        runtime,
    })
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);
static INDEXING: AtomicBool = AtomicBool::new(false);

impl Embedder for EngineEmbedder {
    fn available<'a>(&'a self, model: &'a str) -> Pending<'a, bool> {
        Box::pin(async move {
            find_llama_binary(&host_platform(), &self.engines.user_data).is_some()
                && embed_server::model_present(&self.engines.models_dir(), model)
        })
    }

    fn embed<'a>(
        &'a self,
        model: &'a str,
        inputs: Vec<String>,
    ) -> Pending<'a, Result<Vec<Vec<f32>>, String>> {
        Box::pin(async move {
            let binary = find_llama_binary(&host_platform(), &self.engines.user_data);
            let cores = self.engines.topology().await;
            let setup = crate::engines::EngineSetup::new(&self.engines).await;
            let result = self
                .engines
                .embed
                .embed(
                    binary,
                    &self.engines.models_dir(),
                    cores,
                    model,
                    &inputs,
                    &setup,
                )
                .await;
            match result {
                Ok(vectors) => Ok(vectors.iter().map(|v| normalise(v)).collect()),
                Err(error) => {
                    self.diag.warn(
                        "library",
                        "embedding failed",
                        Some(json!({ "reason": error })),
                    );
                    Err(error)
                }
            }
        })
    }
}

/// The text a passage is embedded as: its heading above its body, after the words the model expects first.
fn embed_input(chunk: &Chunk, prefix: &str) -> String {
    if chunk.heading.is_empty() {
        format!("{prefix}{}", chunk.text)
    } else {
        format!("{prefix}{}\n\n{}", chunk.heading, chunk.text)
    }
}

/// The passages' embed inputs, in order, grouped into batches of `EMBED_BATCH`.
fn embed_batches(passages: &[Chunk], prefix: &str) -> Vec<Vec<String>> {
    passages
        .chunks(EMBED_BATCH)
        .map(|batch| {
            batch
                .iter()
                .map(|chunk| embed_input(chunk, prefix))
                .collect()
        })
        .collect()
}

pub fn register_all(registry: &mut Registry) {
    register!(registry, "library:list" => list);
    register!(registry, "library:stats" => stats);
    register!(registry, "library:pick-folder" => pick_folder);
    register!(registry, "library:index" => index);
    register!(registry, "library:remove" => remove);
    register!(registry, "library:clear" => clear);
    register!(registry, "library:search" => search);
    stack::register_all(registry);
}

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

fn failure(error: impl std::fmt::Display) -> Value {
    json!({ "success": false, "error": error.to_string() })
}

pub(super) fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().storage.data_dir().to_path_buf()
}

/// Runs store work off the UI thread, with the database opened on first use.
pub(super) async fn db<T, F>(dir: &Path, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(&mut Store) -> rusqlite::Result<T> + Send + 'static,
{
    let dir = dir.to_path_buf();
    match blocking(move || {
        let mut guard = STORE.lock().unwrap_or_else(PoisonError::into_inner);
        if guard.is_none() {
            *guard = Some(Store::open(&dir.join("library.db")).map_err(text)?);
        }
        match guard.as_mut() {
            Some(store) => work(store).map_err(text),
            None => Err("library is closed".to_owned()),
        }
    })
    .await
    {
        Ok(result) => result,
        Err(error) => Err(text(error)),
    }
}

/// Holds the single index run; released when the run ends, however it ends.
struct RunClaim;

impl RunClaim {
    fn take() -> Option<Self> {
        INDEXING
            .compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire)
            .ok()
            .map(|_| Self)
    }
}

impl Drop for RunClaim {
    fn drop(&mut self) {
        INDEXING.store(false, Ordering::Release);
    }
}

/// An argument as text, empty when the window left it out: over IPC a missing one arrives as null.
fn given(value: Option<&Value>) -> String {
    value
        .filter(|value| !value.is_null())
        .map(|value| js_string(Some(value)))
        .unwrap_or_default()
}

async fn list(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = given(args.first());
    let dir = data_dir(&app);
    let result = db(&dir, move |s| {
        let scope = (!workspace.is_empty()).then_some(workspace);
        s.list_sources(scope.as_deref())
    })
    .await;
    Ok(match result {
        Ok(sources) => json!({ "success": true, "sources": sources }),
        Err(error) => failure(error),
    })
}

async fn stats(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let dir = data_dir(&app);
    Ok(match db(&dir, |s| s.stats(MAX_INDEXED_CHUNKS)).await {
        Ok(stats) => json!({ "success": true, "stats": stats }),
        Err(error) => failure(error),
    })
}

async fn pick_folder(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let dialog_app = app.clone();
    let picked = blocking(move || {
        dialog_app
            .dialog()
            .file()
            .set_title("Choose a folder to index")
            .blocking_pick_folder()
    })
    .await?;
    Ok(match picked.and_then(|folder| folder.into_path().ok()) {
        Some(path) => json!({ "success": true, "path": path.to_string_lossy().into_owned() }),
        None => json!({ "success": false, "cancelled": true }),
    })
}

async fn index(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let source = js_string(args.first());
    let model = given(args.get(1));
    let model = if model.is_empty() {
        DEFAULT_EMBED_MODEL.to_owned()
    } else {
        model
    };
    let workspace = given(args.get(2));
    let workspace = if workspace.is_empty() {
        DEFAULT_WORKSPACE.to_owned()
    } else {
        workspace
    };

    let Some(_claim) = RunClaim::take() else {
        return Ok(json!({ "success": false, "error": "An index run is already in progress." }));
    };
    let dir = data_dir(&app);
    let stack = match stack::load(&app, &dir, model.clone()).await {
        Ok(stack) => stack,
        Err(error) => return Ok(failure(error)),
    };
    if !stack.available(&model).await {
        return Ok(json!({ "success": false, "error": NOT_AVAILABLE }));
    }

    if let Err(error) = keep_model(&dir, &model, false).await {
        return Ok(failure(error));
    }
    if let Some(store) = &stack.external
        && let Err(error) = make_room(&dir, store, &stack.key()).await
    {
        return Ok(failure(error));
    }
    let root = std::path::absolute(&source).unwrap_or_else(|_| PathBuf::from(&source));
    let outcome = match index_new(&app, &dir, &stack, root, workspace).await {
        Ok(value) => value,
        Err(error) => return Ok(failure(error)),
    };
    if outcome["success"] == json!(true)
        && let Err(error) = keep_model(&dir, &model, true).await
    {
        return Ok(failure(error));
    }
    // Folders another model indexed would drop out of the search by meaning, so they follow this one.
    let key = stack.key();
    if outcome["success"] == json!(true)
        && db(&dir, move |s| s.has_other_model(&key)).await == Ok(true)
    {
        let again = stack::rebuild(&app, &dir, &stack, false).await;
        let reason = again.map_or_else(Value::from, |last| last["error"].clone());
        if !reason.is_null() {
            app.state::<AppState>().diag.warn(
                "library",
                "a folder was not indexed again",
                Some(json!({ "reason": reason })),
            );
        }
    }
    Ok(outcome)
}

/// Names the model that searches embed with. A run that did not work leaves the one that indexed the rest.
async fn keep_model(dir: &Path, model: &str, worked: bool) -> Result<(), String> {
    let model = model.to_owned();
    db(dir, move |s| {
        if worked || s.meta("embed_model")?.is_none() {
            s.set_meta("embed_model", &model)?;
        }
        Ok(())
    })
    .await
}

/// An external collection takes vectors of one size, so it starts over before a new model's first file goes in.
async fn make_room(dir: &Path, store: &VectorStore, key: &str) -> Result<(), String> {
    let model = key.to_owned();
    if db(dir, move |s| s.first_of_model(&model)).await? {
        store.reset().await?;
    }
    Ok(())
}

enum Failure {
    Embed(String),
    Other,
}

async fn is_there(folder: &Path) -> Result<bool, String> {
    let folder = folder.to_path_buf();
    blocking(move || folder.exists()).await.map_err(text)
}

/// Adds the folder to the workspace when it is not there yet, and indexes it.
async fn index_new(
    app: &AppHandle,
    dir: &Path,
    stack: &stack::Stack,
    root: PathBuf,
    workspace: String,
) -> Result<Value, String> {
    if !is_there(&root).await? {
        return Ok(json!({ "success": false, "error": FOLDER_GONE }));
    }
    let key = root.to_string_lossy().into_owned();
    let source_id = db(dir, move |s| s.ensure_source(&key, &workspace)).await?;
    index_folder(app, dir, stack, root, source_id).await
}

/// Walks a source's folder and indexes what changed. Stops early only when embedding keeps failing.
async fn index_folder(
    app: &AppHandle,
    dir: &Path,
    stack: &stack::Stack,
    root: PathBuf,
    source_id: i64,
) -> Result<Value, String> {
    let model = stack.key();
    if !is_there(&root).await? {
        return Ok(json!({ "success": false, "error": FOLDER_GONE }));
    }
    let walk_root = root.clone();
    let walked = blocking(move || scan::walk(&walk_root))
        .await
        .map_err(text)?;
    if !forget_gone_files(dir, stack.external.as_ref(), source_id, &root, &walked).await? {
        return Ok(json!({ "success": false, "error": FOLDER_NOT_READ }));
    }
    let files = walked.files;
    let total = files.len();
    let outcome = index_files(
        dir,
        stack,
        stack.external.as_ref(),
        source_id,
        &files,
        &model,
        MAX_INDEXED_CHUNKS,
        |position, path| emit_progress(app, "indexing", position, total, path),
    )
    .await?;
    if outcome["success"] != json!(true) {
        return Ok(outcome);
    }
    emit_progress(app, "done", total, total, &root);
    app.state::<AppState>()
        .diag
        .info("library", "index run finished", Some(outcome.clone()));
    Ok(outcome)
}

/// Drops the rows of files that are gone from disk. False, and nothing dropped, when the folder can't be read or is
/// as empty as the place of a drive that is not connected.
async fn forget_gone_files(
    dir: &Path,
    external: Option<&VectorStore>,
    source_id: i64,
    root: &Path,
    walked: &Walked,
) -> Result<bool, String> {
    let existing = db(dir, move |s| s.existing_files(source_id)).await?;
    if walked.unread.iter().any(|unread| unread == root) || (walked.bare && !existing.is_empty()) {
        return Ok(false);
    }
    // Compared as the text the rows hold, which a name that is not UTF-8 does not survive unchanged.
    let stored = |path: &Path| PathBuf::from(path.to_string_lossy().into_owned());
    let on_disk: HashSet<PathBuf> = walked.files.iter().map(|file| stored(&file.path)).collect();
    let unread: Vec<PathBuf> = walked.unread.iter().map(|path| stored(path)).collect();
    for (path, row) in &existing {
        let path = Path::new(path);
        if on_disk.contains(path) || unread.iter().any(|unread| path.starts_with(unread)) {
            continue;
        }
        let id = row.id;
        if let Some(store) = external {
            store.delete_file(id).await?;
        }
        db(dir, move |s| s.drop_file(id)).await?;
    }
    Ok(true)
}

/// Indexes a source's files: unchanged ones keep their rows, and once the library holds `ceiling` passages no new
/// ones are embedded. Stops early when embedding keeps failing, or when the source was removed meanwhile.
#[allow(clippy::too_many_arguments)]
async fn index_files<E: Embedder>(
    dir: &Path,
    embedder: &E,
    external: Option<&VectorStore>,
    source_id: i64,
    files: &[FileInfo],
    model: &str,
    ceiling: i64,
    progress: impl Fn(usize, &Path),
) -> Result<Value, String> {
    let mut existing: HashMap<String, FileRow> =
        db(dir, move |s| s.existing_files(source_id)).await?;

    let (mut indexed, mut skipped, mut failed, mut chunks) = (0_u64, 0_u64, 0_u64, 0_i64);
    let mut full = false;
    for (position, file) in files.iter().enumerate() {
        progress(position + 1, &file.path);
        let previous = existing.remove(&*file.path.to_string_lossy());
        // A file's own rows are replaced, so they do not count against the ceiling it is checked against.
        let own = previous.as_ref().map_or(0, |row| row.chunks);
        if !unchanged(previous.as_ref(), file, model) {
            let (kept, stored) = db(dir, move |s| {
                Ok((s.has_source(source_id)?, s.total_chunks()?))
            })
            .await?;
            if !kept {
                break;
            }
            if stored - own >= ceiling {
                full = true;
                continue;
            }
        }
        match index_file(dir, embedder, external, source_id, file, model, previous).await {
            Ok((true, count)) => {
                skipped += 1;
                chunks += count;
            }
            Ok((false, count)) => {
                indexed += 1;
                chunks += count;
            }
            Err(Failure::Embed(message)) => {
                failed += 1;
                if failed > 3 {
                    return Ok(json!({
                        "success": false,
                        "error": format!("Embedding stopped: {message}"),
                        "indexed": indexed, "skipped": skipped, "failed": failed,
                    }));
                }
            }
            Err(Failure::Other) => failed += 1,
        }
    }

    Ok(json!({
        "success": true, "indexed": indexed, "skipped": skipped, "failed": failed,
        "chunks": chunks, "files": files.len(), "ceiling": full,
    }))
}

/// True when the stored rows still match the file on disk and the model that would embed it now.
fn unchanged(previous: Option<&FileRow>, file: &FileInfo, model: &str) -> bool {
    previous.is_some_and(|row| {
        row.mtime == file.mtime
            && row.size == file.size as i64
            && row.model.as_deref() == Some(model)
    })
}

fn emit_progress(app: &AppHandle, phase: &str, current: usize, total: usize, file: &Path) {
    let name = if phase == "done" {
        String::new()
    } else {
        file.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    emit(
        app,
        "library-progress",
        json!({ "phase": phase, "current": current, "total": total, "file": name }),
    );
}

/// Returns (skipped, chunk count). An unchanged file keeps its rows.
async fn index_file<E: Embedder>(
    dir: &Path,
    embedder: &E,
    external: Option<&VectorStore>,
    source_id: i64,
    file: &FileInfo,
    model: &str,
    previous: Option<FileRow>,
) -> Result<(bool, i64), Failure> {
    if let Some(row) = previous
        .as_ref()
        .filter(|row| unchanged(Some(*row), file, model))
    {
        return Ok((true, row.chunks));
    }

    let path = file.path.clone();
    let body = match blocking(move || scan::read_text(&path)).await {
        Ok(Ok(body)) => body,
        _ => return Err(Failure::Other),
    };
    let passages: Vec<Chunk> = blocking(move || chunk::chunk_text(&body))
        .await
        .map_err(|_| Failure::Other)?;

    let old_id = previous.as_ref().map(|row| row.id);
    if passages.is_empty() {
        if let Some(id) = old_id {
            if let Some(store) = external {
                store.delete_file(id).await.map_err(Failure::Embed)?;
            }
            db(dir, move |s| s.drop_file(id))
                .await
                .map_err(|_| Failure::Other)?;
        }
        return Ok((false, 0));
    }

    let mut vectors: Vec<Vec<f32>> = Vec::with_capacity(passages.len());
    for inputs in embed_batches(&passages, embedder.prefixes().1) {
        let embedded = embedder
            .embed(model, inputs)
            .await
            .map_err(Failure::Embed)?;
        vectors.extend(embedded);
    }

    let count = passages.len() as i64;
    let path_text = file.path.to_string_lossy().into_owned();
    let (mtime, size) = (file.mtime, file.size as i64);
    let model = model.to_owned();
    let pushed = external.map(|_| vectors.clone());
    let written = db(dir, move |s| {
        // Deleted while it was read: its text must not come back.
        if !Path::new(&path_text).exists() {
            return Ok(None);
        }
        let rows = s.write_file(
            source_id, &path_text, mtime, size, &passages, &vectors, &model, old_id,
        )?;
        Ok(Some(rows))
    })
    .await
    .map_err(|_| Failure::Other)?;
    let Some((file_id, ids)) = written else {
        return Err(Failure::Other);
    };
    if let (Some(store), Some(vectors)) = (external, pushed)
        && let Err(error) =
            stack::push_file(store, old_id, file_id, source_id, &ids, &vectors).await
    {
        let _ = db(dir, move |s| s.forget_model(file_id)).await;
        return Err(Failure::Embed(error));
    }
    Ok((false, count))
}

enum Prepared {
    Empty,
    UnknownSource(Vec<Value>),
    Ready { model: String, allowed: Vec<i64> },
}

pub(crate) async fn search(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let query = given(args.first()).trim().to_owned();
    let limit = args.get(1).and_then(Value::as_f64).unwrap_or(0.0) as i64;
    let model_arg = given(args.get(2));
    let options = args.get(3);
    let source = options
        .and_then(|o| o.get("source"))
        .map(|v| given(Some(v)))
        .filter(|s| !s.is_empty());
    let workspace = options
        .and_then(|o| o.get("workspaceId"))
        .map(|v| given(Some(v)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| DEFAULT_WORKSPACE.to_owned());
    if query.is_empty() {
        return Ok(json!({ "success": true, "results": [] }));
    }

    let dir = data_dir(&app);
    let scope = workspace.clone();
    let prepared = db(&dir, move |s| {
        if s.total_chunks()? == 0 {
            return Ok(Prepared::Empty);
        }
        let mut allowed = s.scope_ids(&scope)?;
        if let Some(name) = source.as_deref() {
            match s.resolve_source(name, &allowed)? {
                Some(id) => allowed = vec![id],
                None => return Ok(Prepared::UnknownSource(s.list_sources(Some(&scope))?)),
            }
        }
        let model = if model_arg.is_empty() {
            s.meta("embed_model")?
                .unwrap_or_else(|| DEFAULT_EMBED_MODEL.to_owned())
        } else {
            model_arg
        };
        Ok(Prepared::Ready { model, allowed })
    })
    .await;

    let (model, allowed) = match prepared {
        Ok(Prepared::Empty) => return Ok(json!({ "success": true, "results": [], "empty": true })),
        Ok(Prepared::UnknownSource(rows)) => {
            let paths: Vec<Value> = rows.iter().map(|row| row["path"].clone()).collect();
            return Ok(
                json!({ "success": true, "results": [], "unknownSource": true, "sources": paths }),
            );
        }
        Ok(Prepared::Ready { model, allowed }) => (model, allowed),
        Err(error) => return Ok(json!({ "success": false, "error": error, "results": [] })),
    };

    let stack = match stack::load(&app, &dir, model).await {
        Ok(stack) => stack,
        Err(error) => return Ok(json!({ "success": false, "error": error, "results": [] })),
    };
    let key = stack.key();
    let vector = match stack
        .embed(&key, vec![format!("{}{query}", stack.prefixes().0)])
        .await
    {
        Ok(mut vectors) => vectors.pop().unwrap_or_default(),
        Err(error) => return Ok(json!({ "success": false, "error": error, "results": [] })),
    };
    // An external store ranks the vectors; the library still hydrates the passages and fuses keyword hits.
    let external_hits = match &stack.external {
        Some(store) => match store.search(&vector, CANDIDATE_DEPTH, &allowed).await {
            Ok(hits) => Some(
                hits.into_iter()
                    .map(|(id, score)| (id, f64::from(score)))
                    .collect::<Vec<_>>(),
            ),
            Err(error) => return Ok(json!({ "success": false, "error": error, "results": [] })),
        },
        None => None,
    };

    let scaled = if limit == 0 { 6 } else { limit.clamp(1, 20) };
    let wanted = usize::try_from(scaled).unwrap_or(6);
    let hits = db(&dir, move |s| {
        let vector_hits = match external_hits {
            Some(hits) => hits,
            None => rank_chunks(&vector, s.matrix(&key)?, CANDIDATE_DEPTH, &allowed),
        };
        let keyword = s.keyword_candidates(&query, &allowed, CANDIDATE_DEPTH);
        let fused = fuse(&vector_hits, &keyword, wanted * 3);
        let hits = s.hydrate(&fused)?;
        Ok(shown(hits, &allowed, wanted))
    })
    .await;
    Ok(match hits {
        Ok(mut hits) => {
            stack::add_lines(&mut hits).await;
            let results: Vec<Value> = hits.iter().map(Hit::to_json).collect();
            json!({ "success": true, "results": results })
        }
        Err(error) => json!({ "success": false, "error": error, "results": [] }),
    })
}

/// The hits to show. A file in two folders of one project, one inside the other, is shown once.
fn shown(hits: Vec<Hit>, allowed: &[i64], wanted: usize) -> Vec<Hit> {
    let mut seen = HashSet::new();
    hits.into_iter()
        .filter(|hit| allowed.contains(&hit.source_id))
        .filter(|hit| seen.insert((hit.path.clone(), hit.text.clone())))
        .take(wanted)
        .collect()
}

async fn remove(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = args
        .first()
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
    let Some(id) = id else {
        return Ok(json!({ "success": true }));
    };
    Ok(match remove_source(&app, &data_dir(&app), id).await {
        Ok(()) => json!({ "success": true }),
        Err(error) => failure(error),
    })
}

/// Removes a folder's passages here and in the external vector store.
async fn remove_source(app: &AppHandle, dir: &Path, id: i64) -> Result<(), String> {
    if let Ok(stack) = stack::load(app, dir, String::new()).await
        && let Some(store) = &stack.external
    {
        let files = db(dir, move |s| s.existing_files(id))
            .await
            .unwrap_or_default();
        for row in files.values() {
            if let Err(error) = store.delete_file(row.id).await {
                app.state::<AppState>().diag.warn(
                    "library",
                    "vector store kept a removed folder",
                    Some(json!({ "reason": error })),
                );
                break;
            }
        }
    }
    db(dir, move |s| s.remove_source(id)).await
}

/// Removes the folders of a project that was just deleted, which no project can list or search any more.
/// False when some of them stay.
pub(super) async fn drop_project(app: &AppHandle, project: String) -> bool {
    let dir = data_dir(app);
    !dir.join("library.db").exists()
        || drop_sources(app, &dir, move |s| s.sources_of_project(&project)).await
}

/// Removes at a start what deleted projects left over, unless the chat database may have lost projects to damage.
pub(super) async fn drop_left_over(app: &AppHandle) {
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return;
    };
    let dir = data_dir(app);
    if !dir.join("library.db").exists() {
        return;
    }
    let beside = dir.clone();
    let listed = blocking(move || {
        if was_damaged(&beside) {
            return Ok(Vec::new());
        }
        storage.list_workspaces()
    })
    .await;
    let projects = match listed.map_err(text).and_then(|listed| listed.map_err(text)) {
        Ok(projects) => projects,
        Err(error) => return warn_of_left_over(app, &error),
    };
    let kept: Vec<String> = projects.into_iter().map(|project| project.id).collect();
    drop_sources(app, &dir, move |s| s.sources_without_project(&kept)).await;
}

/// Whether a damaged chat database was ever set aside in this folder. The app keeps those files.
fn was_damaged(folder: &Path) -> bool {
    std::fs::read_dir(folder).map_or(true, |entries| {
        entries.flatten().any(|entry| {
            let name = entry.file_name();
            name.to_string_lossy().starts_with("draggy.db.corrupt-")
        })
    })
}

async fn drop_sources(
    app: &AppHandle,
    dir: &Path,
    find: impl FnOnce(&mut Store) -> rusqlite::Result<Vec<i64>> + Send + 'static,
) -> bool {
    let dropped: Result<(), String> = async {
        for id in db(dir, find).await? {
            remove_source(app, dir, id).await?;
        }
        Ok(())
    }
    .await;
    if let Err(error) = &dropped {
        warn_of_left_over(app, error);
    }
    dropped.is_ok()
}

fn warn_of_left_over(app: &AppHandle, reason: &str) {
    app.state::<AppState>().diag.warn(
        "library",
        "folders of a deleted project stay until the next start",
        Some(json!({ "reason": reason })),
    );
}

/// The names of a workspace's files the search can look through.
pub(super) async fn indexed_names(app: &AppHandle, workspace: &str) -> HashSet<String> {
    let workspace = workspace.to_owned();
    db(&data_dir(app), move |s| s.indexed_names(&workspace))
        .await
        .unwrap_or_default()
}

/// Forgets one file of a workspace, so no search finds what is no longer kept.
pub(super) async fn forget(app: &AppHandle, workspace: &str, name: &str) -> Result<(), String> {
    let dir = data_dir(app);
    let (workspace, name) = (workspace.to_owned(), name.to_owned());
    let forgotten = db(&dir, move |s| s.forget(&workspace, &name)).await?;
    // Passages are read from the local index, so nothing finds what an external store out of reach still holds.
    if let Ok(stack) = stack::load(app, &dir, String::new()).await
        && let Some(store) = &stack.external
    {
        for file in forgotten {
            if let Err(error) = store.delete_file(file).await {
                app.state::<AppState>().diag.warn(
                    "library",
                    "vector store kept a project's file",
                    Some(json!({ "reason": error })),
                );
                break;
            }
        }
    }
    Ok(())
}

async fn clear(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let dir = data_dir(&app);
    if let Ok(stack) = stack::load(&app, &dir, String::new()).await
        && let Some(store) = &stack.external
        && let Err(error) = store.reset().await
    {
        app.state::<AppState>().diag.warn(
            "library",
            "vector store not cleared",
            Some(json!({ "reason": error })),
        );
    }
    Ok(match db(&dir, |s| s.clear()).await {
        Ok(()) => json!({ "success": true }),
        Err(error) => failure(error),
    })
}

#[cfg(test)]
mod tests;
