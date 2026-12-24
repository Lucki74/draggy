//! Handlers for the library channels: a folder index in library.db, searched by keyword and vector and fused by rank.

mod chunk;
mod scan;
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
use scan::FileInfo;
pub(super) use store::DEFAULT_EMBED_MODEL;
use store::{DEFAULT_WORKSPACE, FileRow, Hit, MAX_INDEXED_CHUNKS, Store};

const EMBED_BATCH: usize = 16;
const NOT_AVAILABLE: &str = "embedding model not available";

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
            let model = embed_server::best_present(&self.inner.engines.models_dir)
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
                && embed_server::model_present(&self.engines.models_dir, model)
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
                    &self.engines.models_dir,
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

async fn list(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = js_string(args.first());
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
    let model = js_string(args.get(1));
    let model = if model.is_empty() {
        DEFAULT_EMBED_MODEL.to_owned()
    } else {
        model
    };
    let workspace = js_string(args.get(2));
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

    let meta_model = model.clone();
    if let Err(error) = db(&dir, move |s| s.set_meta("embed_model", &meta_model)).await {
        return Ok(failure(error));
    }
    if let Some(store) = &stack.external
        && let Err(error) = make_room(&dir, store, &stack.key()).await
    {
        return Ok(failure(error));
    }
    let outcome = match index_folder(&app, &dir, &stack, &source, &workspace).await {
        Ok(value) => value,
        Err(error) => return Ok(failure(error)),
    };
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

/// Walks the folder and indexes what changed. Stops early only when embedding keeps failing.
async fn index_folder(
    app: &AppHandle,
    dir: &Path,
    stack: &stack::Stack,
    source: &str,
    workspace: &str,
) -> Result<Value, String> {
    let model = stack.key();
    let root = std::path::absolute(source).unwrap_or_else(|_| PathBuf::from(source));
    let folder = root.clone();
    if !blocking(move || folder.exists()).await.map_err(text)? {
        return Ok(json!({ "success": false, "error": "That folder no longer exists." }));
    }

    let key = root.to_string_lossy().into_owned();
    let workspace_owned = workspace.to_owned();
    let source_id = db(dir, move |s| s.ensure_source(&key, &workspace_owned)).await?;
    let walk_root = root.clone();
    let files: Vec<FileInfo> = blocking(move || scan::walk(&walk_root))
        .await
        .map_err(text)?;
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

/// Indexes a source's files: unchanged ones keep their rows, and once the library holds `ceiling` passages no new
/// ones are embedded. Only files gone from disk lose their rows. Stops early only when embedding keeps failing.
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
    let on_disk: HashSet<String> = files
        .iter()
        .map(|file| file.path.to_string_lossy().into_owned())
        .collect();
    let gone: Vec<i64> = existing
        .iter()
        .filter(|(path, _)| !on_disk.contains(*path))
        .map(|(_, row)| row.id)
        .collect();
    for id in gone {
        if let Some(store) = external {
            store.delete_file(id).await?;
        }
        db(dir, move |s| s.drop_file(id)).await?;
    }

    let (mut indexed, mut skipped, mut failed, mut chunks) = (0_u64, 0_u64, 0_u64, 0_i64);
    let mut full = false;
    for (position, file) in files.iter().enumerate() {
        progress(position + 1, &file.path);
        let previous = existing.remove(&*file.path.to_string_lossy());
        // A file's own rows are replaced, so they do not count against the ceiling it is checked against.
        let own = previous.as_ref().map_or(0, |row| row.chunks);
        if !unchanged(previous.as_ref(), file, model)
            && db(dir, |s| s.total_chunks()).await? - own >= ceiling
        {
            full = true;
            continue;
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
    let (file_id, ids) = db(dir, move |s| {
        s.write_file(
            source_id, &path_text, mtime, size, &passages, &vectors, &model, old_id,
        )
    })
    .await
    .map_err(|_| Failure::Other)?;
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
    Ready {
        source_id: Option<i64>,
        model: String,
        allowed: Vec<i64>,
    },
}

pub(crate) async fn search(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let query = js_string(args.first()).trim().to_owned();
    let limit = args.get(1).and_then(Value::as_f64).unwrap_or(0.0) as i64;
    let model_arg = js_string(args.get(2));
    let options = args.get(3);
    let source = options
        .and_then(|o| o.get("source"))
        .map(|v| js_string(Some(v)))
        .filter(|s| !s.is_empty());
    let workspace = options
        .and_then(|o| o.get("workspaceId"))
        .map(|v| js_string(Some(v)))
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
        let source_id = match source.as_deref() {
            Some(name) => match s.resolve_source(name)? {
                Some(id) => Some(id),
                None => return Ok(Prepared::UnknownSource(s.list_sources(None)?)),
            },
            None => None,
        };
        let model = if model_arg.is_empty() {
            s.meta("embed_model")?
                .unwrap_or_else(|| DEFAULT_EMBED_MODEL.to_owned())
        } else {
            model_arg
        };
        let mut allowed = s.scope_ids(&scope)?;
        if let Some(id) = source_id {
            allowed.retain(|allowed| *allowed == id);
        }
        Ok(Prepared::Ready {
            source_id,
            model,
            allowed,
        })
    })
    .await;

    let (source_id, model, allowed) = match prepared {
        Ok(Prepared::Empty) => return Ok(json!({ "success": true, "results": [], "empty": true })),
        Ok(Prepared::UnknownSource(rows)) => {
            let paths: Vec<Value> = rows.iter().map(|row| row["path"].clone()).collect();
            return Ok(
                json!({ "success": true, "results": [], "unknownSource": true, "sources": paths }),
            );
        }
        Ok(Prepared::Ready {
            source_id,
            model,
            allowed,
        }) => (source_id, model, allowed),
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
            None => rank_chunks(&vector, s.matrix(&key)?, CANDIDATE_DEPTH, source_id),
        };
        let keyword = s.keyword_candidates(&query, source_id, CANDIDATE_DEPTH);
        let fused = fuse(&vector_hits, &keyword, wanted * 3);
        let hits = s.hydrate(&fused)?;
        Ok(hits
            .into_iter()
            .filter(|hit| allowed.contains(&hit.source_id))
            .take(wanted)
            .collect::<Vec<Hit>>())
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

async fn remove(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = args
        .first()
        .and_then(|v| v.as_i64().or_else(|| v.as_str()?.parse().ok()));
    let Some(id) = id else {
        return Ok(json!({ "success": true }));
    };
    let dir = data_dir(&app);
    if let Ok(stack) = stack::load(&app, &dir, String::new()).await
        && let Some(store) = &stack.external
    {
        let files = db(&dir, move |s| s.existing_files(id))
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
    Ok(match db(&dir, move |s| s.remove_source(id)).await {
        Ok(()) => json!({ "success": true }),
        Err(error) => failure(error),
    })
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
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// The tests share one store, so a test that writes passages holds this while another counts them.
    static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

    /// Returns a vector per input without touching a server; counts the calls.
    struct Fake {
        calls: AtomicUsize,
        fail: bool,
    }

    impl Embedder for Fake {
        fn available<'a>(&'a self, _model: &'a str) -> Pending<'a, bool> {
            Box::pin(async { true })
        }

        fn embed<'a>(
            &'a self,
            _model: &'a str,
            inputs: Vec<String>,
        ) -> Pending<'a, Result<Vec<Vec<f32>>, String>> {
            Box::pin(async move {
                self.calls.fetch_add(1, Ordering::SeqCst);
                if self.fail {
                    return Err("Embedding failed (500): boom".to_owned());
                }
                Ok(inputs
                    .iter()
                    .map(|text| vec![text.len() as f32, 1.0])
                    .collect())
            })
        }
    }

    fn passage(heading: &str, text: &str) -> Chunk {
        Chunk {
            heading: heading.to_owned(),
            text: text.to_owned(),
        }
    }

    #[test]
    fn heading_is_embedded_above_body() {
        assert_eq!(
            embed_input(&passage("Terms", "Net 30"), "text: "),
            "text: Terms\n\nNet 30"
        );
        assert_eq!(embed_input(&passage("", "Net 30"), ""), "Net 30");
    }

    #[test]
    fn passages_batch_in_order_by_sixteen() {
        let passages: Vec<Chunk> = (0..35).map(|i| passage("", &i.to_string())).collect();
        let batches = embed_batches(&passages, "");
        let sizes: Vec<usize> = batches.iter().map(Vec::len).collect();
        assert_eq!(sizes, vec![16, 16, 3]);
        let flat: Vec<String> = batches.into_iter().flatten().collect();
        let expected: Vec<String> = (0..35).map(|i| i.to_string()).collect();
        assert_eq!(flat, expected);
    }

    #[tokio::test]
    async fn index_file_stores_one_vector_per_passage() {
        let _writes = WRITES.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let file_path = dir.path().join("notes.md");
        let body = "Payment is due within thirty days of the invoice date. ".repeat(40);
        std::fs::write(&file_path, format!("# Terms\n\n{body}")).expect("write note");
        let size = std::fs::metadata(&file_path).expect("stat").len();
        let info = FileInfo {
            path: file_path,
            mtime: 1,
            size,
        };
        let source_id = db(dir.path(), |s| s.ensure_source("/notes", "default"))
            .await
            .expect("source");
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: false,
        };

        let outcome = index_file(dir.path(), &fake, None, source_id, &info, "nomic", None).await;
        assert!(matches!(outcome, Ok((false, count)) if count > 0));
        assert!(fake.calls.load(Ordering::SeqCst) >= 1);
    }

    /// Writes `names` as notes in `dir` and returns them as the walk would.
    fn notes(dir: &Path, names: &[&str]) -> Vec<FileInfo> {
        let body = "Payment is due within thirty days of the invoice date. ".repeat(4);
        names
            .iter()
            .map(|name| {
                let path = dir.join(name);
                std::fs::write(&path, &body).expect("write note");
                FileInfo {
                    path,
                    mtime: 1,
                    size: body.len() as u64,
                }
            })
            .collect()
    }

    #[tokio::test]
    async fn a_full_library_keeps_the_rows_of_unchanged_files() {
        let _writes = WRITES.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let key = dir.path().to_string_lossy().into_owned();
        let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
            .await
            .expect("source");
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        let mut files = notes(dir.path(), &["a.md", "b.md", "c.md"]);
        let stored = || db(dir.path(), move |s| s.existing_files(source_id));
        index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            "nomic",
            i64::MAX,
            |_, _| {},
        )
        .await
        .expect("first run");
        assert_eq!(stored().await.expect("rows").len(), 3);

        // A ceiling of nothing: the library is full before the run starts.
        files.extend(notes(dir.path(), &["d.md"]));
        let outcome = index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            "nomic",
            0,
            |_, _| {},
        )
        .await
        .expect("full run");
        assert_eq!(outcome["skipped"], json!(3));
        assert_eq!(outcome["indexed"], json!(0));
        assert_eq!(outcome["ceiling"], json!(true));
        assert_eq!(stored().await.expect("rows").len(), 3);

        files.remove(0);
        index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            "nomic",
            0,
            |_, _| {},
        )
        .await
        .expect("run after a delete");
        assert_eq!(stored().await.expect("rows").len(), 2);
    }

    #[tokio::test]
    async fn a_new_embedding_model_embeds_unchanged_files_again() {
        let _writes = WRITES.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let key = dir.path().to_string_lossy().into_owned();
        let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
            .await
            .expect("source");
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        let files = notes(dir.path(), &["a.md"]);
        let run = |model: &'static str| {
            index_files(
                dir.path(),
                &fake,
                None,
                source_id,
                &files,
                model,
                i64::MAX,
                |_, _| {},
            )
        };
        run("nomic").await.expect("first model");
        assert_eq!(run("nomic").await.expect("same model")["skipped"], json!(1));
        let outcome = run("mxbai").await.expect("new model");
        assert_eq!(outcome["indexed"], json!(1));
        let rows = db(dir.path(), move |s| s.existing_files(source_id))
            .await
            .expect("rows");
        assert_eq!(
            rows.values().next().and_then(|row| row.model.as_deref()),
            Some("mxbai")
        );
    }

    /// The vector size a store was made with, and how many points went in.
    type Kept = Arc<Mutex<(Option<usize>, usize)>>;

    /// A Qdrant that takes only vectors of the size it was made with.
    fn one_size_qdrant() -> (VectorStore, Kept) {
        use std::io::{BufRead, BufReader, Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        let url = format!("http://{}", listener.local_addr().expect("address"));
        let kept = Arc::new(Mutex::new((None, 0)));
        let shared = Arc::clone(&kept);
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut reader = BufReader::new(stream.try_clone().expect("clone"));
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    reader.read_line(&mut line).expect("line");
                    if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                        length = size.trim().parse().expect("length");
                    }
                    if line.trim().is_empty() {
                        break;
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).expect("body");
                let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
                let mut kept = shared.lock().expect("kept");
                let ok = if head.starts_with("DELETE") {
                    *kept = (None, 0);
                    true
                } else if head.starts_with("GET") {
                    kept.0.is_some()
                } else if let Some(points) = body["points"].as_array() {
                    let fits = |point: &Value| point["vector"].as_array().map(Vec::len) == kept.0;
                    let fit = points.iter().all(fits);
                    kept.1 += if fit { points.len() } else { 0 };
                    fit
                } else {
                    if let Some(size) = body["vectors"]["size"].as_u64() {
                        kept.0 = Some(size as usize);
                    }
                    true
                };
                let status = if ok { "200 OK" } else { "400 Bad Request" };
                let reply = format!(
                    "HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}"
                );
                stream.write_all(reply.as_bytes()).expect("reply");
            }
        });
        let choice = draggy_knowledge::StoreChoice::Qdrant {
            url,
            collection: "draggy".into(),
        };
        let store = VectorStore::from_choice(&choice, None).expect("store");
        (store.expect("external"), kept)
    }

    #[tokio::test]
    async fn an_external_store_starts_over_for_a_model_with_longer_vectors() {
        let _writes = WRITES.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let key = dir.path().to_string_lossy().into_owned();
        let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
            .await
            .expect("source");
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        let files = notes(dir.path(), &["a.md", "b.md"]);
        let (store, kept) = one_size_qdrant();
        let run = |model: &'static str| {
            let (dir, fake, store, files) = (dir.path(), &fake, &store, &files);
            async move {
                index_files(
                    dir,
                    fake,
                    Some(store),
                    source_id,
                    files,
                    model,
                    i64::MAX,
                    |_, _| {},
                )
                .await
                .expect("runs")
            }
        };
        run("short").await;
        // Two numbers a vector is what the fake makes, so the old collection is told it holds three.
        kept.lock().expect("kept").0 = Some(3);
        assert_eq!(run("long").await["failed"], json!(2), "without room");
        assert_eq!(run("long").await["skipped"], json!(0), "and tried again");
        make_room(dir.path(), &store, "long").await.expect("resets");
        assert_eq!(run("long").await["indexed"], json!(2));
        let points = kept.lock().expect("kept").1;
        assert!(points >= 2);
        make_room(dir.path(), &store, "long").await.expect("keeps");
        assert_eq!(kept.lock().expect("kept").1, points, "only once");
    }

    #[tokio::test]
    async fn a_new_embedding_model_embeds_files_again_in_a_full_library() {
        let _writes = WRITES.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let key = dir.path().to_string_lossy().into_owned();
        let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
            .await
            .expect("source");
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        let files = notes(dir.path(), &["a.md", "b.md"]);
        index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            "nomic",
            i64::MAX,
            |_, _| {},
        )
        .await
        .expect("first model");
        // The library is exactly full with the first model's passages.
        let ceiling = db(dir.path(), |s| s.total_chunks()).await.expect("total");
        let outcome = index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            "mxbai",
            ceiling,
            |_, _| {},
        )
        .await
        .expect("new model");
        assert_eq!(outcome["indexed"], json!(2));
        assert_eq!(outcome["ceiling"], json!(false));
    }

    #[tokio::test]
    async fn a_fixture_folder_is_ingested_and_a_passage_found_at_its_line() {
        let _writes = WRITES.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let key = dir.path().to_string_lossy().into_owned();
        let source_id = db(dir.path(), move |s| s.ensure_source(&key, "project-a"))
            .await
            .expect("source");
        let write = |name: &str, body: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, body).expect("write");
            FileInfo {
                path,
                mtime: 1,
                size: body.len() as u64,
            }
        };
        let files = vec![
            write(
                "terms.md",
                "# Terms\n\nPayment is due within thirty days of the invoice date and late fees apply.\n",
            ),
            write(
                "shipping.md",
                "# Shipping\n\nIntro.\n\nParcels leave by courier every weekday morning from the north depot.\n",
            ),
        ];
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        let outcome = index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            "nomic",
            i64::MAX,
            |_, _| {},
        )
        .await
        .expect("index");
        assert_eq!(outcome["indexed"], json!(2));
        let mut hits = db(dir.path(), move |s| {
            let keyword = s.keyword_candidates("courier depot", None, CANDIDATE_DEPTH);
            let allowed = s.scope_ids("project-a")?;
            let hits = s.hydrate(&fuse(&[], &keyword, 5))?;
            Ok(hits
                .into_iter()
                .filter(|hit| allowed.contains(&hit.source_id))
                .collect::<Vec<_>>())
        })
        .await
        .expect("search");
        assert_eq!(hits.len(), 1);
        assert!(hits[0].path.ends_with("shipping.md"));
        stack::add_lines(&mut hits).await;
        assert_eq!(
            hits[0].line, 3,
            "the passage starts at the paragraph under its heading"
        );
        assert_eq!(hits[0].to_json()["line"], json!(3));
        let other = db(dir.path(), |s| s.scope_ids("project-b"))
            .await
            .expect("scope");
        assert!(
            !other.contains(&source_id),
            "another project does not see these documents"
        );
    }

    #[tokio::test]
    async fn switching_the_embedder_rebuilds_the_index() {
        let _writes = WRITES.lock().await;
        let dir = tempfile::tempdir().expect("temp dir");
        let key = dir.path().to_string_lossy().into_owned();
        let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
            .await
            .expect("source");
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: false,
        };
        let files = notes(dir.path(), &["a.md", "b.md"]);
        let local = draggy_knowledge::Settings::default();
        let cloud = draggy_knowledge::Settings {
            embedder: draggy_knowledge::EmbedderChoice::Cloud {
                url: "https://api.example.com/v1".into(),
                model: "embed-3".into(),
            },
            ..Default::default()
        };
        let run = |key: String| {
            let (fake, files, root) = (&fake, &files, dir.path());
            async move {
                index_files(
                    root,
                    fake,
                    None,
                    source_id,
                    files,
                    &key,
                    i64::MAX,
                    |_, _| {},
                )
                .await
                .expect("run")
            }
        };
        assert_eq!(run(local.index_key("nomic")).await["indexed"], json!(2));
        assert_eq!(run(local.index_key("nomic")).await["skipped"], json!(2));
        assert_eq!(run(cloud.index_key("nomic")).await["indexed"], json!(2));
        assert_eq!(run(cloud.index_key("nomic")).await["skipped"], json!(2));
    }

    #[tokio::test]
    async fn index_file_reports_embedding_failure() {
        let dir = tempfile::tempdir().expect("temp dir");
        let file_path = dir.path().join("broken.txt");
        let body = "Payment is due within thirty days of the invoice date. ".repeat(4);
        std::fs::write(&file_path, &body).expect("write");
        let info = FileInfo {
            path: file_path,
            mtime: 1,
            size: body.len() as u64,
        };
        let source_id = db(dir.path(), |s| s.ensure_source("/broken", "default"))
            .await
            .expect("source");
        let fake = Fake {
            calls: AtomicUsize::new(0),
            fail: true,
        };

        let outcome = index_file(dir.path(), &fake, None, source_id, &info, "nomic", None).await;
        assert!(matches!(outcome, Err(Failure::Embed(ref m)) if m.contains("500")));
    }
}
