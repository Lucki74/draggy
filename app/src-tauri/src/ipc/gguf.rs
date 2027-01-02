//! Handlers for the GGUF engine channels. Port of the `gguf:*` handlers in main.cjs and the glue around them.

use draggy_js::truthy;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, LazyLock};

use draggy_engine::binary_manager::{
    DownloadProgress, ENGINE_LABEL, SetupFailure, SetupOutcome, TarExtractor, Toolkit,
    engine_environment, ensure_engine_ready, has_nvidia_driver, read_engine_meta, server_for_start,
};
use draggy_engine::command::ProcessRunner;
use draggy_engine::engine_updater::{UpdateStatus, check_for_update};
use draggy_engine::llama_process::{StartFailure, StartRequest, Started};
use draggy_engine::load_stage::LoadStages;
use draggy_models::download::{DownloadError, DownloadRequest, Phase, Progress};
use draggy_models::draft_pairing::plan_draft;
use draggy_models::model_storage::{
    ModelEntry, delete_gguf_model, delete_unfinished_model, list_gguf_models,
    list_unfinished_models,
};
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry, emit};
use crate::AppState;
use crate::engines::{Engines, host_platform, locked, now_ms};

pub fn register_all(registry: &mut Registry) {
    register!(registry, "gguf:status" => status);
    register!(registry, "gguf:setup-engine" => setup_engine);
    register!(registry, "gguf:start" => start);
    register!(registry, "gguf:stop" => stop);
    register!(registry, "gguf:models" => models);
    register!(registry, "gguf:unfinished" => unfinished);
    register!(registry, "gguf:remove-unfinished" => remove_unfinished);
    register!(registry, "gguf:delete" => delete);
    register!(registry, "gguf:download" => download);
    register!(registry, "gguf:install" => install);
    register!(registry, "gguf:cancel-download" => cancel_download);
}

const DEFAULT_PORT: u16 = 11435;
/// Counts model starts, so only the newest one reports its phases.
static STARTS: LazyLock<Arc<AtomicU64>> = LazyLock::new(Arc::default);

fn text_arg(args: &[Value], index: usize) -> String {
    args.get(index)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// What `gguf:download` was asked for: the URL, the file name whether it waits for the model's other files, and
/// the screen's correlation id.
#[derive(Debug, PartialEq, Eq)]
struct DownloadArgs {
    url: String,
    filename: String,
    hold: bool,
    cid: Option<String>,
}

/// The renderer sends one `{ url, filename, hold, cid }` object; two plain strings are read as the URL and file name.
fn download_args(args: &[Value]) -> DownloadArgs {
    let Some(options) = args.first().and_then(Value::as_object) else {
        return DownloadArgs {
            url: text_arg(args, 0),
            filename: text_arg(args, 1),
            hold: false,
            cid: None,
        };
    };
    let field = |key: &str| options.get(key).and_then(Value::as_str);
    DownloadArgs {
        url: field("url").unwrap_or_default().to_owned(),
        filename: field("filename").unwrap_or_default().to_owned(),
        hold: options.get("hold").and_then(Value::as_bool) == Some(true),
        cid: field("cid")
            .filter(|cid| !cid.is_empty())
            .map(str::to_owned),
    }
}

fn system_root() -> PathBuf {
    PathBuf::from(std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into()))
}

fn nvidia() -> bool {
    has_nvidia_driver(&host_platform(), &system_root())
}

pub fn failure_value(failure: &StartFailure) -> Value {
    let params: Map<String, Value> = failure
        .params
        .iter()
        .map(|(key, value)| ((*key).to_owned(), json!(value)))
        .collect();
    json!({
        "success": false,
        "error": failure.error,
        "kind": failure.kind.as_str(),
        "params": params,
    })
}

pub fn started_value(started: &Started) -> Value {
    let mut value = json!({ "success": true, "port": started.port });
    if let Some(size) = started.context_size {
        value["contextSize"] = json!(size);
    }
    if started.already_running {
        value["alreadyRunning"] = json!(true);
    }
    if started.projector_refused {
        value["projectorRefused"] = json!(true);
    }
    value
}

pub fn model_value(entry: &ModelEntry) -> Value {
    json!({
        "name": entry.filename,
        "filename": entry.filename,
        "size": entry.size,
        "path": entry.path.to_string_lossy(),
        "architecture": entry.architecture,
        "contextLength": entry.context_length,
        "blockCount": entry.block_count,
        "fileType": entry.file_type,
        "capabilities": entry.capabilities,
        "baseModels": entry.base_models,
    })
}

pub fn progress_value(progress: &Progress, label: &str) -> Value {
    let phase = match progress.phase {
        Phase::Preparing => "preparing",
        Phase::Downloading => "downloading",
        Phase::Done => "done",
    };
    json!({
        "phase": phase,
        "completed": progress.completed,
        "total": progress.total,
        "percent": progress.percent,
        "remainingSeconds": progress.remaining_seconds,
        "label": label,
    })
}

fn setup_progress_value(progress: &DownloadProgress) -> Value {
    json!({
        "percent": progress.percent,
        "completed": progress.completed,
        "total": progress.total,
        "phase": progress.phase.name(),
        "label": progress.label,
    })
}

async fn status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    state.diag.debug("gguf", "gguf:status requested", None);
    let engines = &state.engines;
    let (_, vram) = engines.specs().await;
    let platform = host_platform();
    let env = engine_environment(&platform, &engines.user_data, vram, None, nvidia());
    let server = engines.llama().await.status();
    let has_binary = env.binary_path.is_some();
    let ready = has_binary && (env.runner_type != "cpu" || vram <= 0.0);
    let build = read_engine_meta(&platform.engine_dir(&engines.user_data))
        .get("tag")
        .cloned()
        .filter(|tag| tag.as_str().is_some_and(|s| !s.is_empty()))
        .unwrap_or(Value::Null);
    let offload = server
        .offload
        .map(|o| json!({ "layers": o.layers, "total": o.total }));
    Ok(json!({
        "running": server.running,
        "loading": server.loading,
        "port": server.port,
        "model": server.model.map(|p| p.to_string_lossy().into_owned()),
        "contextSize": server.context_size,
        "offload": offload,
        "speculation": server.speculation.as_str(),
        "baseUrl": server.base_url,
        "hasBinary": has_binary,
        "ready": ready,
        "runnerType": env.runner_type,
        "engineBuild": build,
        "modelsDir": engines.models_dir().to_string_lossy(),
    }))
}

async fn setup_engine(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    state.diag.info("gguf", "gguf:setup-engine requested", None);
    let failure = match install_engine(&app, None).await {
        SetupOutcome::Ready { runner_type, .. } => {
            state.diag.info(
                "gguf",
                &format!("gguf:setup-engine result: ready=true runner={runner_type}"),
                None,
            );
            return Ok(json!({ "success": true, "runnerType": runner_type, "error": null }));
        }
        SetupOutcome::NotReady(failure) => failure,
    };
    state.diag.error(
        "gguf",
        &format!(
            "gguf:setup-engine failed ({}): {}",
            failure.cause, failure.error
        ),
        None,
    );
    Ok(json!({
        "success": false,
        "runnerType": "cpu",
        "error": failure.error,
        "cause": failure.cause,
    }))
}

/// Installs the engine, reporting progress on the channel the setup's download bar reads, and ends with "done" or
/// "failed" so the bar also closes for an install a model start began. `stages` is that start's, whose chat waits too.
async fn install_engine(app: &AppHandle, stages: Option<Arc<LoadStages>>) -> SetupOutcome {
    let state = app.state::<AppState>();
    let engines = &state.engines;
    let Some(net) = engines.net.as_ref() else {
        return SetupOutcome::NotReady(SetupFailure {
            error: "network unavailable".to_owned(),
            cause: "other",
        });
    };
    let (_, vram) = engines.specs().await;
    let platform = host_platform();
    let runner = ProcessRunner;
    let extractor = TarExtractor::for_platform(&runner, &platform);
    let clock = now_ms;
    let kit = Toolkit {
        runner: &runner,
        downloader: net,
        extractor: &extractor,
        policy: &engines.policy,
        clock: &clock,
    };
    let sink = app.clone();
    let report = move |progress: DownloadProgress| {
        if let Some(stages) = &stages {
            stages.installing(&progress);
        }
        let value = setup_progress_value(&progress);
        emit(&sink, "gguf:progress", value.clone());
        emit(&sink, "download-progress", value);
    };
    let outcome =
        ensure_engine_ready(&kit, &platform, &engines.user_data, vram, nvidia(), &report).await;
    let end = if matches!(outcome, SetupOutcome::Ready { .. }) {
        "done"
    } else {
        "failed"
    };
    emit(
        app,
        "gguf:progress",
        json!({ "label": ENGINE_LABEL, "phase": end, "percent": 100 }),
    );
    outcome
}

/// Whether a server runs from the engine folder: the chat server or the embedding server. Windows refuses to move
/// the folder of a running server, so nothing replaces the engine then.
async fn serving(engines: &crate::engines::Engines) -> bool {
    engines.llama().await.status().running || engines.embed.running()
}

/// Runs the engine updater. It installs a newer llama.cpp build only with `auto` on and no server running from the
/// engine folder, asked before the download and again before the swap, and otherwise only reports it. `force` skips the
/// updater's three-day pause. None when it got no answer.
pub(crate) async fn check_engine(app: &AppHandle, force: bool, auto: bool) -> Option<UpdateStatus> {
    let state = app.state::<AppState>();
    let engines = &state.engines;
    let platform = host_platform();
    let net = engines.net.as_ref()?;
    let (_, vram) = engines.specs().await;
    let runner = ProcessRunner;
    let extractor = TarExtractor::for_platform(&runner, &platform);
    let clock = now_ms;
    let kit = Toolkit {
        runner: &runner,
        downloader: net,
        extractor: &extractor,
        policy: &engines.policy,
        clock: &clock,
    };
    let engines: &crate::engines::Engines = engines;
    let may_install = move || async move { auto && !serving(engines).await };
    let user_data = &engines.user_data;
    match check_for_update(
        &kit,
        &platform,
        user_data,
        vram,
        nvidia(),
        force,
        may_install,
        now_ms(),
    )
    .await
    {
        Ok(status) => {
            state
                .diag
                .info("gguf", &format!("engine update check: {status:?}"), None);
            Some(status)
        }
        Err(error) => {
            state.diag.warn(
                "gguf",
                "engine update check failed",
                Some(json!({ "reason": error.to_string() })),
            );
            None
        }
    }
}

pub(crate) async fn start(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    let engines = Arc::clone(&state.engines);
    // The renderer sends one options object { modelPath, contextSize, ... }; the older positional form is kept.
    let (model_arg, options) = match args.first() {
        Some(object @ Value::Object(_)) => (
            object
                .get("modelPath")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            object.clone(),
        ),
        _ => (
            text_arg(&args, 0),
            args.get(1).cloned().unwrap_or(Value::Null),
        ),
    };
    let context = options
        .get("contextSize")
        .and_then(Value::as_f64)
        .filter(|n| *n > 0.0)
        .map(|n| n as u64);
    state.diag.info(
        "gguf",
        &format!(
            "gguf:start model={model_arg} context={}",
            context.map_or_else(|| "undefined".to_owned(), |c| c.to_string())
        ),
        None,
    );
    if engines.sd.yield_to_chat().await {
        state.diag.info(
            "gguf",
            "gguf:start stopped the image engine to give the chat model its memory back",
            None,
        );
    }
    let model_name = Path::new(&model_arg)
        .file_name()
        .map_or_else(|| model_arg.clone(), |name| name.to_string_lossy().into());
    let stages = Arc::new(LoadStages::new(&model_name, Arc::clone(&STARTS), {
        let app = app.clone();
        move |event| {
            emit(&app, "gguf:stage", event);
        }
    }));
    let platform = host_platform();
    let (_, vram) = engines.specs().await;
    let nvidia = nvidia();
    // A missing engine is fetched as on first run: the user started a local model, so this is not an update.
    // The chat and embedding servers both run from the engine folder.
    let serving = serving(&engines).await;
    let installed = server_for_start(
        &ProcessRunner,
        &platform,
        &engines.user_data,
        vram,
        nvidia,
        serving,
        &engines.repair_tried,
        |reason| {
            state
                .diag
                .info("gguf", &format!("gguf:start {reason}"), None);
            install_engine(&app, Some(Arc::clone(&stages)))
        },
    )
    .await;
    let binary = match installed {
        Ok(binary) => binary,
        Err(failure) => {
            stages.end();
            state.diag.error(
                "gguf",
                &format!(
                    "gguf:start failed: engine not installed ({}): {}",
                    failure.cause, failure.error
                ),
                None,
            );
            return Ok(json!({
                "success": false,
                "error": failure.error,
                "kind": "engine-missing",
                "params": { "cause": failure.cause },
            }));
        }
    };
    let model = {
        let given = PathBuf::from(&model_arg);
        if given.is_absolute() {
            given
        } else {
            engines.models_dir().join(given)
        }
    };
    let llama = engines.llama().await;
    let build_request = |binary: PathBuf| {
        let environment =
            engine_environment(&platform, &engines.user_data, vram, Some(&binary), nvidia);
        let mut request = StartRequest::new(binary, model.clone());
        request.load_watch = Some(stages.clone());
        request.context = context;
        request.port = Some(
            options
                .get("port")
                .and_then(Value::as_u64)
                .filter(|p| *p > 0 && *p <= u64::from(u16::MAX))
                .map_or(DEFAULT_PORT, |p| p as u16),
        );
        request.gpu_layers = options.get("gpuLayers").and_then(Value::as_i64);
        request.user_data = Some(engines.user_data.clone());
        request.vram_gb = vram;
        request.engine = Some(environment);
        request.exact_context = options.get("exactContext").is_some_and(truthy);
        request.extra_args = super::api_server::extra_engine_args(&app);
        request
    };
    let result = llama.start(build_request(binary)).await;
    stages.end();
    let value = match &result {
        Ok(started) => started_value(started),
        Err(failure) => failure_value(failure),
    };
    state.diag.info(
        "gguf",
        &format!("gguf:start result: success={}", result.is_ok()),
        None,
    );
    Ok(value)
}

async fn stop(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    state.diag.info("gguf", "gguf:stop requested", None);
    state.engines.llama().await.stop().await;
    Ok(json!({ "success": true }))
}

/// The installed models. A split model with missing parts is an unfinished download instead.
async fn models(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    state
        .diag
        .debug("gguf", "gguf:models listing requested", None);
    let engines = Arc::clone(&state.engines);
    let list = tauri::async_runtime::spawn_blocking(move || {
        let projectors = locked(&engines.projectors);
        let mut cache = locked(&engines.capabilities);
        list_gguf_models(&engines.models_dir(), &projectors, &mut cache)
    })
    .await
    .map_err(|error| IpcError::Failed(error.to_string()))?
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(Value::Array(
        list.iter()
            .filter(|entry| !entry.parts_missing)
            .map(model_value)
            .collect(),
    ))
}

fn is_running(engines: &Engines, file: &Path) -> bool {
    engines
        .models_dl
        .as_ref()
        .is_some_and(|downloader| downloader.is_running(file))
}

/// Downloads that stopped partway, with what they take on the disk. One that is running is not among them.
async fn unfinished(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let engines = Arc::clone(&app.state::<AppState>().engines);
    let list = list_unfinished_models(&engines.models_dir(), |file| is_running(&engines, file))
        .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(list
        .iter()
        .map(|model| json!({ "filename": model.filename, "size": model.size }))
        .collect())
}

async fn remove_unfinished(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let engines = Arc::clone(&app.state::<AppState>().engines);
    let removed = delete_unfinished_model(&engines.models_dir(), &text_arg(&args, 0), |file| {
        is_running(&engines, file)
    })
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(json!({ "success": removed }))
}

async fn delete(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    let filename = text_arg(&args, 0);
    state.diag.info("gguf", "gguf:delete requested", None);
    let dir = state.engines.models_dir().clone();
    let removed =
        delete_gguf_model(&dir, &filename).map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(json!({ "success": removed }))
}

async fn download(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    let DownloadArgs {
        url,
        filename,
        hold,
        cid,
    } = download_args(&args);
    let engines = Arc::clone(&state.engines);
    let Some(downloader) = engines.models_dl.as_ref() else {
        return Err(IpcError::Failed("network unavailable".into()));
    };
    let sink = app.clone();
    let label = filename.clone();
    let user_data = engines.user_data.clone();
    let mut started = false;
    let mut request = DownloadRequest::new(url, engines.models_dir(), &filename);
    request.cid = cid;
    request.hold = hold;
    let result = downloader
        .download(request, move |progress| {
            // The folder locks once bytes arrive, so a refused or failed request leaves it changeable.
            if !started && progress.completed > 0 {
                crate::models::location::mark_downloaded(&user_data);
                started = true;
            }
            let value = progress_value(&progress, &label);
            emit(&sink, "gguf:progress", value.clone());
            emit(&sink, "download-progress", value);
        })
        .await;
    match result {
        Ok(done) => {
            if !hold {
                fetch_family_draft(&app, &done.path).await;
            }
            Ok(json!({
                "success": true,
                "path": done.path.to_string_lossy(),
                "filename": done.filename,
            }))
        }
        Err(DownloadError::Cancelled) => Ok(json!({ "success": false, "cancelled": true })),
        Err(error) => Err(IpcError::Failed(error.to_string())),
    }
}

/// Installs the held files of one model together, once the last of them is down.
async fn install(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let engines = Arc::clone(&app.state::<AppState>().engines);
    let Some(downloader) = engines.models_dl.as_ref() else {
        return Err(IpcError::Failed("network unavailable".into()));
    };
    let filenames: Vec<String> = args
        .first()
        .and_then(Value::as_array)
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .filter_map(|name| name.as_str().map(str::to_owned))
        .collect();
    let installed = downloader
        .install(&engines.models_dir(), &filenames)
        .map_err(|error| IpcError::Failed(error.to_string()))?;
    for path in &installed {
        fetch_family_draft(&app, path).await;
    }
    Ok(json!({ "success": true }))
}

/// Best effort: the family's draft model rides along with the main download, and a failure here never fails it.
async fn fetch_family_draft(app: &AppHandle, model_path: &std::path::Path) {
    let state = app.state::<AppState>();
    let engines = &state.engines;
    let Some(downloader) = engines.models_dl.as_ref() else {
        return;
    };
    let Some(plan) = plan_draft(model_path) else {
        return;
    };
    if engines.models_dir().join(&plan.filename).exists() {
        return;
    }
    let sink = app.clone();
    let label = plan.filename.clone();
    let request = DownloadRequest::new(plan.url, engines.models_dir(), &plan.filename);
    let outcome = downloader
        .download(request, move |progress| {
            let value = progress_value(&progress, &label);
            emit(&sink, "gguf:progress", value.clone());
            emit(&sink, "download-progress", value);
        })
        .await;
    if outcome.is_err() {
        state
            .diag
            .warn("gguf", "family draft download failed", None);
    }
}

async fn cancel_download(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    let filename = text_arg(&args, 0);
    state.diag.info(
        "gguf",
        &format!("gguf:cancel-download requested: {filename}"),
        None,
    );
    if let Some(downloader) = state.engines.models_dl.as_ref() {
        downloader.cancel(&state.engines.models_dir(), &filename, false);
    }
    Ok(json!({ "success": true }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn started_value_lists_only_the_flags_that_are_set() {
        let started = Started {
            port: 11435,
            context_size: None,
            already_running: false,
            projector_refused: false,
        };
        assert_eq!(
            started_value(&started),
            json!({"success": true, "port": 11435})
        );
        let full = Started {
            port: 1,
            context_size: Some(4096),
            already_running: true,
            projector_refused: true,
        };
        assert_eq!(
            started_value(&full),
            json!({"success": true, "port": 1, "contextSize": 4096,
                   "alreadyRunning": true, "projectorRefused": true})
        );
    }

    #[test]
    fn failure_value_carries_kind_and_params() {
        let mut params = BTreeMap::new();
        params.insert("port", "11435".to_owned());
        let failure = StartFailure {
            kind: draggy_engine::llama_process::FailureKind::PortInUse,
            error: "busy".into(),
            params,
        };
        let value = failure_value(&failure);
        assert_eq!(value["success"], json!(false));
        assert_eq!(value["params"]["port"], json!("11435"));
        assert_eq!(value["kind"], json!(failure.kind.as_str()));
    }

    #[test]
    fn model_entries_keep_the_electron_fields() {
        let entry = ModelEntry {
            filename: "a.gguf".into(),
            size: 5,
            path: PathBuf::from("m/a.gguf"),
            architecture: "llama".into(),
            context_length: None,
            block_count: Some(32.0),
            file_type: None,
            capabilities: vec!["vision".into()],
            base_models: vec!["Qwen/Qwen3.6-35B-A3B".into()],
            parts_missing: false,
        };
        let value = model_value(&entry);
        assert_eq!(value["name"], value["filename"]);
        assert_eq!(value["contextLength"], Value::Null);
        assert_eq!(value["blockCount"], json!(32.0));
        assert_eq!(value["baseModels"], json!(["Qwen/Qwen3.6-35B-A3B"]));
    }

    #[test]
    fn download_args_are_read_from_the_renderer_object() {
        let args = [json!({
            "url": "https://huggingface.co/acme/M-GGUF/resolve/main/m.gguf",
            "filename": "m.gguf",
            "hold": true,
            "cid": "c1"
        })];
        assert_eq!(
            download_args(&args),
            DownloadArgs {
                url: "https://huggingface.co/acme/M-GGUF/resolve/main/m.gguf".into(),
                filename: "m.gguf".into(),
                hold: true,
                cid: Some("c1".into()),
            }
        );
        let bare = download_args(&[json!({
            "url": "https://a.test/m.gguf",
            "filename": "m.gguf",
            "cid": ""
        })]);
        assert_eq!(bare.cid, None);
        assert!(!bare.hold);
    }

    #[test]
    fn download_args_still_take_two_plain_strings() {
        let args = [json!("https://a.test/m.gguf"), json!("m.gguf")];
        assert_eq!(
            download_args(&args),
            DownloadArgs {
                url: "https://a.test/m.gguf".into(),
                filename: "m.gguf".into(),
                hold: false,
                cid: None,
            }
        );
        assert_eq!(download_args(&[]).url, "");
    }

    #[test]
    fn download_progress_uses_renderer_field_names() {
        let value = progress_value(
            &Progress {
                phase: Phase::Downloading,
                completed: 1,
                total: 2,
                percent: 50.0,
                remaining_seconds: None,
            },
            "a.gguf",
        );
        assert_eq!(value["phase"], json!("downloading"));
        assert_eq!(value["remainingSeconds"], Value::Null);
        assert_eq!(value["label"], json!("a.gguf"));
    }
}
