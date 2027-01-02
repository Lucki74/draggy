//! Handlers for the image engine channels: model downloads, the engine install, the server and image jobs.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

use base64::Engine as _;
use draggy_engine::sd_runner;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry, emit};
use crate::AppState;
use crate::engines::image_models::families::{self, Family, ModelFile};
use crate::engines::image_models::{self, CatalogueEntry, InstallError, InstallProgress};
use crate::engines::sd::{self as sdlogic, Init, Placement};
use crate::engines::sd_install::{self, Setup, ZipExtractor};
use crate::engines::sysinfo;
use crate::engines::{Engines, host_platform, locked, now_ms, to_fixed1};
use crate::images::cloud::jobs::Jobs;
use crate::models::hub;
use crate::storage::checkpoints::RecycleBin;
use draggy_models::download::{
    Cancel, DownloadError, DownloadRequest, Downloaded, Downloader, ReqwestClient, SystemEnv,
};
use draggy_models::huggingface::Download as Resolved;
use draggy_tools::files::Recycler;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "sd:download-repo" => download_repo);
    register!(registry, "sd:cancel-download" => cancel_download);
    register!(registry, "sd:delete-model" => delete_model);
    register!(registry, "sd:unused-parts" => list_unused_parts);
    register!(registry, "sd:remove-unused-parts" => remove_unused_parts);
    register!(registry, "sd:status" => sd_status);
    register!(registry, "sd:configure" => sd_configure);
    register!(registry, "sd:setup-engine" => sd_setup_engine);
    register!(registry, "sd:generate" => sd_generate);
    register!(registry, "sd:cancel" => sd_cancel);
    register!(registry, "sd:stop" => sd_stop);
}

/// A repository download in flight: what the renderer calls it, the staged names it fetches, and what stops it.
struct Running {
    reference: String,
    model_id: String,
    staged: Vec<String>,
    cancel: Cancel,
}

/// The downloads in flight by number, as the same reference can be asked for twice.
type Downloads = HashMap<u64, Running>;

/// Held while a model or unused parts are removed, so no download starts to count on one of them meanwhile.
static RUNNING: LazyLock<tokio::sync::Mutex<Downloads>> = LazyLock::new(Default::default);

fn in_flight(running: &Downloads) -> Vec<String> {
    running
        .values()
        .flat_map(|download| download.staged.clone())
        .collect()
}

/// Cancels the downloads of a reference or model id. False when there are none.
fn cancel_running(running: &Downloads, id: &str) -> bool {
    let mut found = false;
    for download in running.values() {
        if download.reference == id || download.model_id == id {
            download.cancel.cancel();
            found = true;
        }
    }
    found
}

/// The staged names that no running download fetches.
fn unwanted<'a>(names: &'a [String], running: &Downloads) -> Vec<&'a String> {
    let wanted = |name: &String| running.values().any(|other| other.staged.contains(name));
    names.iter().filter(|name| !wanted(name)).collect()
}

/// Removes what cancelled downloads left of these staged names. A running download may go on with the same file.
fn clear_partials(engines: &Engines, names: &[String], running: &Downloads) {
    if let Some(downloader) = engines.models_dl.as_ref() {
        for name in unwanted(names, running) {
            downloader.cancel(&image_dir(engines), name, true);
        }
    }
}

/// The model and picture size the Settings picked. Lives until the app quits.
#[derive(Clone, Default)]
struct Config {
    model: String,
    resolution: Option<(i64, i64)>,
    cloud: Option<CloudChoice>,
}

static CONFIG: LazyLock<Mutex<Config>> = LazyLock::new(|| Mutex::new(Config::default()));

fn text(args: &[Value], index: usize) -> String {
    match args.get(index) {
        Some(Value::String(text)) => text.clone(),
        _ => String::new(),
    }
}

fn image_dir(engines: &Engines) -> PathBuf {
    engines.models_dir().join("image")
}

/// Emits one `sd:progress` event. The percent has one decimal place, as the renderer expects.
fn progress_event(
    app: &AppHandle,
    model_id: &str,
    reference: &str,
    status: &str,
    completed: u64,
    total: u64,
    remaining: Option<u64>,
) {
    let percent = if total > 0 {
        (completed as f64 / total as f64 * 1000.0).round() / 10.0
    } else {
        0.0
    };
    emit(
        app,
        "sd:progress",
        json!({
            "status": status,
            "modelId": model_id,
            "reference": reference,
            "completed": completed,
            "total": total,
            "percent": percent,
            "remainingSeconds": remaining,
        }),
    );
}

/// Fetches one file into the image folder, reporting its bytes on top of `base`.
async fn fetch_file(
    app: &AppHandle,
    downloader: &Downloader<ReqwestClient, SystemEnv>,
    request: DownloadRequest,
    reference: &str,
    model_id: &str,
    base: u64,
    total: u64,
) -> Result<Downloaded, DownloadError> {
    let sink = app.clone();
    let reference = reference.to_owned();
    let model_id = model_id.to_owned();
    downloader
        .download(request, move |p| {
            progress_event(
                &sink,
                &model_id,
                &reference,
                "model-download",
                base + p.completed,
                total,
                p.remaining_seconds,
            );
        })
        .await
}

/// Downloads a model from a Hugging Face reference. A model Draggy knows also gets the pinned files it needs.
async fn download_repo(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let reference = text(&args, 0);
    // Checked before gigabytes are fetched for an engine that cannot start here.
    if let Some(version) = sd_install::newer_macos_needed() {
        return Ok(json!({ "success": false, "error": sd_install::needs_macos(version) }));
    }
    let engines = app.state::<AppState>().engines.clone();
    let refused =
        || json!({ "success": false, "error": "That model cannot be downloaded as one file" });
    let hub = hub::hub().map_err(IpcError::Failed)?;
    let Some(resolved) = hub.resolve_download(&reference, false).await else {
        return Ok(refused());
    };
    if resolved.parts.is_some() {
        return Ok(refused());
    }
    let repo = reference.split(':').next().unwrap_or("").to_lowercase();
    let known = image_models::CATALOGUE.iter().find(|entry| {
        entry
            .files
            .iter()
            .any(|f| f.hf_repo.to_lowercase() == repo && f.filename == resolved.filename)
    });
    // A model not in the catalogue gets the encoders and VAE its family needs, found from its name.
    let family = match known {
        Some(_) => None,
        None => families::family_of(&[reference.as_str(), resolved.filename.as_str()]),
    };
    let parts = family.map(families::parts_of).unwrap_or_default();
    let dir = image_dir(&engines);

    let staged: Vec<String> = match known {
        Some(entry) => entry
            .files
            .iter()
            .map(|f| format!("{}{}", f.filename, image_models::UNVERIFIED))
            .collect(),
        None => std::iter::once(resolved.filename.clone())
            .chain(
                parts
                    .iter()
                    .map(|p| format!("{}{}", p.filename, image_models::UNVERIFIED)),
            )
            .collect(),
    };
    let model_id = match known {
        Some(entry) => entry.id.to_owned(),
        None => format!("file:{}", resolved.filename),
    };
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let cancel = Cancel::new();
    let running = Running {
        reference: reference.clone(),
        model_id: model_id.clone(),
        staged: staged.clone(),
        cancel: cancel.clone(),
    };
    RUNNING.lock().await.insert(number, running);
    let outcome = run_download(
        &app, &engines, &dir, &reference, &model_id, known, family, &resolved, &parts, &cancel,
    )
    .await;
    let mut running = RUNNING.lock().await;
    running.remove(&number);
    if cancel.is_cancelled() {
        clear_partials(&engines, &staged, &running);
    }
    Ok(outcome)
}

#[allow(clippy::too_many_arguments)]
async fn run_download(
    app: &AppHandle,
    engines: &Engines,
    dir: &Path,
    reference: &str,
    model_id: &str,
    known: Option<&'static CatalogueEntry>,
    family: Option<&'static Family>,
    resolved: &Resolved,
    parts: &[ModelFile],
    cancel: &Cancel,
) -> Value {
    let Some(downloader) = engines.models_dl.as_ref() else {
        return json!({ "success": false, "error": "network unavailable" });
    };
    let total: u64 = match known {
        Some(entry) => entry.files.iter().map(|f| f.size).sum(),
        None => resolved.size + parts.iter().map(|p| p.size).sum::<u64>(),
    };
    let outcome: Result<(), Value> = async {
        if let Some(entry) = known {
            install(
                app,
                downloader,
                dir,
                reference,
                model_id,
                entry.files,
                0,
                total,
                cancel,
            )
            .await?;
        } else {
            let names = std::iter::once((resolved.filename.as_str(), resolved.size))
                .chain(parts.iter().map(|part| (part.filename, part.size)));
            image_models::refuse_other_files(dir, names).map_err(install_failure)?;
            // Before the file, so the parts it will need are known while it is still arriving.
            image_models::record_family(dir, &resolved.filename, family.map(|f| f.id))
                .map_err(io_failure)?;
            image_models::install_unpinned(dir, resolved, cancel, |request| {
                fetch_file(app, downloader, request, reference, model_id, 0, total)
            })
            .await
            .map_err(install_failure)?;
            if !parts.is_empty() {
                install(
                    app,
                    downloader,
                    dir,
                    reference,
                    model_id,
                    parts,
                    resolved.size,
                    total,
                    cancel,
                )
                .await?;
            }
        }
        Ok(())
    }
    .await;
    match outcome {
        Ok(()) => {
            progress_event(app, model_id, reference, "model-done", total, total, None);
            json!({ "success": true })
        }
        Err(value) => value,
    }
}

/// Installs files with progress counted from `origin` bytes. Failures come back as the renderer's result shape.
#[allow(clippy::too_many_arguments)]
async fn install(
    app: &AppHandle,
    downloader: &Downloader<ReqwestClient, SystemEnv>,
    dir: &Path,
    reference: &str,
    model_id: &str,
    files: &[ModelFile],
    origin: u64,
    total: u64,
    cancel: &Cancel,
) -> Result<(), Value> {
    // Bytes finished before the file in flight, shared with the fetch that reports that file.
    let done = Arc::new(AtomicU64::new(origin));
    let fetch_done = Arc::clone(&done);
    let verify_app = app.clone();
    let verify_id = model_id.to_owned();
    let verify_ref = reference.to_owned();
    let result = image_models::install_files(
        files,
        dir,
        cancel,
        |request| {
            let base = fetch_done.load(Ordering::SeqCst);
            fetch_file(app, downloader, request, reference, model_id, base, total)
        },
        move |progress: InstallProgress| match progress.stage {
            "model-verify" => progress_event(
                &verify_app,
                &verify_id,
                &verify_ref,
                "model-verify",
                0,
                total,
                None,
            ),
            "model-wait" => progress_event(
                &verify_app,
                &verify_id,
                &verify_ref,
                "model-download",
                origin + progress.completed,
                total,
                None,
            ),
            _ => done.store(origin + progress.completed, Ordering::SeqCst),
        },
    )
    .await;
    result.map_err(install_failure)
}

fn io_failure(error: std::io::Error) -> Value {
    json!({ "success": false, "error": error.to_string() })
}

fn install_failure(error: InstallError) -> Value {
    match error {
        InstallError::Cancelled => json!({ "success": false, "cancelled": true }),
        InstallError::Hash { filename } => json!({
            "success": false,
            "code": "E_MODEL_HASH",
            "error": format!("{filename} did not match its pinned hash"),
        }),
        InstallError::InTheWay { filename } => json!({
            "success": false,
            "error": format!("The image model folder already has another file called {filename}. Move or delete it, then download the model again."),
        }),
        InstallError::Download(message) | InstallError::Io(message) => {
            json!({ "success": false, "error": message })
        }
    }
}

/// Stops the downloads of a reference, a catalogue id or a `file:` id. Without one, removes what an earlier one left.
async fn cancel_download(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    let engines = app.state::<AppState>().engines.clone();
    let running = RUNNING.lock().await;
    if !cancel_running(&running, &id) {
        let names: Vec<String> = match image_models::catalogue_entry(&id) {
            Some(entry) => entry
                .files
                .iter()
                .map(|f| format!("{}{}", f.filename, image_models::UNVERIFIED))
                .collect(),
            None => id
                .strip_prefix("file:")
                .and_then(|name| Path::new(name).file_name())
                .map(|n| vec![n.to_string_lossy().into_owned()])
                .unwrap_or_default(),
        };
        clear_partials(&engines, &names, &running);
    }
    Ok(json!({ "success": true }))
}

/// Deletes a model of the catalogue or a `file:` one, with the shared parts nothing else needs.
async fn delete_model(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    let engines = app.state::<AppState>().engines.clone();
    let dir = image_dir(&engines);
    if engines.sd.loaded_model().as_deref() == Some(id.as_str()) {
        engines.sd.stop().await;
    }
    let running = RUNNING.lock().await;
    let deleted = tokio::task::spawn_blocking(move || {
        image_models::delete_image_model(&dir, &id, &in_flight(&running))
    })
    .await
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    match deleted {
        Ok(true) => Ok(json!({ "success": true })),
        Ok(false) => Ok(json!({ "success": false, "error": "Unknown image model" })),
        Err(error) => Ok(io_failure(error)),
    }
}

/// The shared parts that no picture model needs, with the models they are for.
async fn list_unused_parts(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let dir = image_dir(&app.state::<AppState>().engines);
    let in_flight = in_flight(&*RUNNING.lock().await);
    let parts =
        tokio::task::spawn_blocking(move || image_models::unused_parts(&dir, &in_flight)).await;
    let parts = parts
        .map_err(|error| IpcError::Failed(error.to_string()))?
        .map_err(|error| IpcError::Failed(error.to_string()))?;
    let files: Vec<Value> = parts
        .iter()
        .map(|part| {
            json!({
                "filename": part.filename,
                "size": part.size,
                "models": families::families_with(part.filename),
            })
        })
        .collect();
    Ok(json!(files))
}

/// Moves the listed parts to the trash, except one that a model needs by now. Answers with the names that stayed.
async fn remove_unused_parts(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let offered: Vec<String> = args
        .first()
        .and_then(|names| serde_json::from_value(names.clone()).ok())
        .unwrap_or_default();
    let dir = image_dir(&app.state::<AppState>().engines);
    let running = RUNNING.lock().await;
    let failed = tokio::task::spawn_blocking(move || {
        let recycle = |path: &Path| RecycleBin.recycle(path);
        image_models::remove_unused_parts(&dir, &in_flight(&running), &offered, recycle)
    })
    .await
    .map_err(|error| IpcError::Failed(error.to_string()))?
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(json!(failed))
}

/// A failed result in the renderer's shape.
fn failure(code: &str, message: impl Into<String>) -> Value {
    json!({ "success": false, "code": code, "error": message.into() })
}

/// The picture folder's file name for a chat-stored starting image, as a data URL the engine reads.
fn created_init(data: &Path, name: &str) -> Result<String, String> {
    const UNREADABLE: &str = "The starting image could not be read";
    let file = Path::new(name)
        .file_name()
        .ok_or_else(|| UNREADABLE.to_string())?;
    let mime = sdlogic::created_mime(&file.to_string_lossy())
        .ok_or_else(|| "The starting image is not a PNG, JPEG or WebP picture".to_string())?;
    let bytes =
        fs::read(super::files::created_dir(data).join(file)).map_err(|_| UNREADABLE.to_string())?;
    let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
    Ok(format!("data:{mime};base64,{encoded}"))
}

/// The engine state the Settings page shows: the install, the runners, the chosen model and the server.
async fn sd_status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let engines = app.state::<AppState>().engines.clone();
    let dir = image_dir(&engines);
    let host = host_platform();
    let nvidia = sd_install::has_nvidia_driver();
    let (_, vram) = engines.specs().await;
    let installed = sd_install::find_sd_binary(&engines.user_data, None);
    let models = image_models::list_image_models(&dir);
    let config = locked(&CONFIG).clone();
    let model = sdlogic::chosen_model(&models, &config.model);
    // A cloud model needs no engine on this machine; the key is checked when a picture is asked for.
    let ready = config.cloud.is_some() || (installed.is_some() && !model.is_empty());
    let needs_macos = sd_install::newer_macos_needed();
    let runners = match needs_macos {
        Some(_) => Vec::new(),
        None => sd_runner::runners_for(host.os, host.arch, nvidia, false),
    };
    Ok(json!({
        "success": true,
        "release": sd_runner::release_for(host.os),
        "installed": installed.is_some(),
        "runner": installed.as_ref().map(|found| found.runner.clone()),
        "runners": runners,
        "needsMacos": needs_macos,
        "defaultRunner": sd_runner::default_runner(host.os, host.arch, vram, nvidia, false),
        "model": model,
        "models": models,
        "ready": ready,
        "cloud": config.cloud.is_some(),
        "server": engines.sd.status(),
    }))
}

/// Saves the chosen model, cloud model and picture size. A model name over 300 characters is refused.
async fn sd_configure(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let body = args.first().cloned().unwrap_or(Value::Null);
    let model = body.get("model").and_then(Value::as_str).unwrap_or("");
    if model.chars().count() > 300 {
        return Ok(failure("E_REQUEST", "The model name is too long"));
    }
    let resolution = sdlogic::parse_resolution(body.get("resolution").unwrap_or(&Value::Null));
    let cloud = body.get("cloud").and_then(|cloud| {
        let field = |name: &str| cloud.get(name).and_then(Value::as_str).unwrap_or("").trim();
        let (provider, model) = (field("provider"), field("model"));
        (!provider.is_empty() && !model.is_empty() && model.chars().count() <= 300).then(|| {
            CloudChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
            }
        })
    });
    *locked(&CONFIG) = Config {
        model: model.to_owned(),
        resolution,
        cloud,
    };
    // Whether pictures can be made may have changed, so the renderer reads the status again.
    emit(&app, "sd:progress", json!({ "status": "configured" }));
    Ok(json!({ "success": true }))
}

/// Stops the server and installs the best engine for this machine, reporting progress as engine-download.
async fn sd_setup_engine(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    let engines = state.engines.clone();
    engines.sd.stop().await;
    let Some(net) = engines.net.as_ref() else {
        return Ok(json!({
            "success": false,
            "runner": null,
            "kind": null,
            "error": "The network is not available",
        }));
    };
    let (_, vram) = engines.specs().await;
    let progress = |mut value: Value| {
        value["status"] = json!("engine-download");
        emit(&app, "sd:progress", value);
    };
    let result =
        sd_install::ensure_engine(&engines.user_data, net, &ZipExtractor, vram, &progress).await;
    match &result {
        Setup::Ready { runner, .. } => {
            state
                .diag
                .info("sd", &format!("image engine ready: {runner}"), None);
        }
        Setup::Failed { kind, .. } => {
            state
                .diag
                .warn("sd", &format!("image engine setup failed: {kind}"), None);
        }
    }
    Ok(result.to_value())
}

/// Runs one image job end to end: checks the request, starts or reuses the server, draws, and saves the picture.
pub(crate) async fn sd_generate(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    let engines = state.engines.clone();
    let raw = args.first().cloned().unwrap_or(Value::Null);
    let mut parsed = match sdlogic::parse_request(&raw) {
        Ok(parsed) => parsed,
        Err(error) => return Ok(failure(error.code, error.message)),
    };
    let request_id = parsed.request_id.clone();
    // Checked before minutes of work, so a refused path costs nothing.
    let project_out = match &parsed.destination {
        sdlogic::Destination::Project {
            workspace,
            path,
            overwrite,
            ..
        } => {
            let target = match super::files::project_target(workspace, path) {
                Ok(target) => target,
                Err(message) => return Ok(failure("E_PATH", message)),
            };
            if !overwrite && target.exists() {
                let name = target
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                return Ok(failure("E_EXISTS", format!("{name} already exists")));
            }
            Some((workspace.clone(), path.clone()))
        }
        sdlogic::Destination::Chat => None,
    };
    let progress = |value: Value| {
        let mut event = value;
        event["requestId"] = json!(request_id);
        emit(&app, "sd:progress", event);
    };

    let dir = image_dir(&engines);
    let config = locked(&CONFIG).clone();
    if let Some(cloud) = config.cloud.as_ref().filter(|_| parsed.model.is_empty()) {
        return Ok(cloud_job(
            &app,
            &engines,
            cloud,
            &parsed,
            project_out,
            config.resolution,
            &progress,
        )
        .await);
    }
    let (_, vram) = engines.specs().await;
    let wanted = if parsed.model.is_empty() {
        config.model.clone()
    } else {
        parsed.model.clone()
    };
    let chosen = sdlogic::chosen_model(&image_models::list_image_models(&dir), &wanted);
    let missing = || failure("E_MODEL_MISSING", "The image model is not downloaded");
    if chosen.is_empty() {
        return Ok(missing());
    }
    let Some(resolved) = image_models::resolve_image_model(&dir, &chosen) else {
        return Ok(missing());
    };

    let host = host_platform();
    let nvidia = sd_install::has_nvidia_driver();
    let preferred = sd_runner::default_runner(host.os, host.arch, vram, nvidia, false);
    let Some(found) = sd_install::find_sd_binary(&engines.user_data, preferred) else {
        return Ok(failure(
            "E_ENGINE_MISSING",
            "The image engine is not installed",
        ));
    };
    let (binary, runner) = (found.path, found.runner);

    let loras_dir = image_models::loras_dir(&dir);
    let available = image_models::list_loras(&dir);
    let mut lora_inputs = Vec::new();
    for (name, multiplier) in &parsed.loras {
        let file = available
            .iter()
            .find(|lora| lora["name"].as_str() == Some(name.as_str()))
            .and_then(|lora| lora["file"].as_str());
        let Some(file) = file else {
            return Ok(failure("E_LORA", format!("There is no LoRA called {name}")));
        };
        lora_inputs.push(json!({
            "path": loras_dir.join(file).to_string_lossy(),
            "multiplier": multiplier,
        }));
    }
    parsed.input["lora"] = Value::Array(lora_inputs);

    let has_init = match &parsed.init {
        Init::None => false,
        Init::Project {
            workspace,
            path,
            optional,
        } => match super::files::read_project_image(workspace, path) {
            Ok(url) => {
                parsed.input["initImage"] = json!(url);
                true
            }
            // A reference the chat tracked may have been moved or deleted; that is text-only, not a failure.
            Err(_) if *optional => false,
            Err(message) => return Ok(failure("E_INIT_IMAGE", message)),
        },
        Init::Data(url) => {
            parsed.input["initImage"] = json!(url);
            true
        }
        Init::Created(name) => match created_init(&engines.user_data, name) {
            Ok(url) => {
                parsed.input["initImage"] = json!(url);
                true
            }
            Err(message) => return Ok(failure("E_INIT_IMAGE", message)),
        },
    };
    let no_size = parsed.input["width"].is_null() && parsed.input["height"].is_null();
    if let Some((width, height)) = config.resolution.filter(|_| no_size) {
        parsed.input["width"] = json!(width);
        parsed.input["height"] = json!(height);
    }

    let family = resolved.family;
    let hints = [chosen.as_str()];
    let mode = families::reference_mode_of(family, &hints);
    let defaults = families::defaults_for(family, &hints);
    let need = image_models::memory_need_gb(&resolved, vram);
    let mut took_chat = false;
    let mut placement = Placement::Gpu;
    let running = engines.sd.loaded_model().as_deref() == Some(chosen.as_str());
    if !running {
        let gb = 1024_f64.powi(3);
        if raw.get("stopChat").and_then(Value::as_bool) == Some(true) {
            stop_chat_model(&engines).await;
            took_chat = true;
        }
        let free_vram = sd_install::free_vram_gb().await;
        let chat = engines.llama().await.status();
        let loaded = loaded_chat_gb(chat.running, chat.model.as_deref());
        let memory = sysinfo::memory();
        let plan_memory = sdlogic::Memory {
            free_vram_gb: free_vram,
            total_vram_gb: vram,
            loaded_llm_gb: loaded,
            unified: false,
            free_ram_gb: memory.free_bytes as f64 / gb,
            total_ram_gb: memory.total_bytes as f64 / gb,
            runner: runner.clone(),
        };
        placement = sdlogic::plan_memory(need, &plan_memory);
        if placement == Placement::Fail {
            return Ok(json!({
                "success": false,
                "code": "E_VRAM",
                "error": "Not enough memory for this image model",
                "params": { "needGB": to_fixed1(need) },
            }));
        }
        if placement == Placement::UnloadChat {
            stop_chat_model(&engines).await;
            took_chat = true;
            placement =
                sdlogic::placement_after_unload(need, vram, free_vram.unwrap_or(0.0) + loaded);
        }
    }
    let offload = placement == Placement::Offload;

    if !running {
        progress(json!({ "status": "loading-model" }));
        if let Err((code, message)) = start_engine(
            &engines,
            &binary,
            &resolved,
            &chosen,
            &loras_dir,
            &sdlogic::engine_flags(offload, false),
        )
        .await
        {
            state
                .diag
                .warn("sd", &format!("server start failed: {code}"), None);
            return Ok(failure(&code, message));
        }
        if took_chat {
            engines.sd.set_took_chat_memory(true);
        }
    }

    let limits = sdlogic::limits_from(&engines.sd.capabilities().await);
    let reference = has_init.then_some(mode);
    let clamped = match sdlogic::clamp_request(&parsed.input, limits, defaults, reference) {
        Ok(clamped) => clamped,
        Err(error) => return Ok(failure(error.code, error.message)),
    };
    let body = sdlogic::build_job_body(&clamped);

    let mut generated = engines
        .sd
        .generate(&request_id, body.clone(), &progress)
        .await;
    if matches!(&generated, Err(error) if error.code == "E_CRASH") {
        state.diag.warn(
            "sd",
            "sd-server stopped during a job; restarting it once in safe mode",
            None,
        );
        if let Err((code, message)) = start_engine(
            &engines,
            &binary,
            &resolved,
            &chosen,
            &loras_dir,
            &sdlogic::engine_flags(offload, true),
        )
        .await
        {
            return Ok(failure(&code, message));
        }
        generated = engines.sd.generate(&request_id, body, &progress).await;
    }
    // The image engine gives the chat model's memory back once its last job is done.
    if took_chat && engines.sd.pending_jobs() == 0 {
        engines.sd.stop().await;
    }

    let bytes = match generated {
        Ok(bytes) => bytes,
        Err(error) => {
            let status = if error.code == "E_CANCELLED" {
                "cancelled"
            } else {
                "error"
            };
            progress(json!({ "status": status, "error": error.message }));
            if status == "error" {
                state
                    .diag
                    .warn("sd", &format!("generate failed: {}", error.code), None);
            }
            return Ok(failure(error.code, error.message));
        }
    };

    let meta = json!({
        "width": clamped.width,
        "height": clamped.height,
        "seed": clamped.seed,
        "model": chosen,
        "referenceUsed": reference.is_some(),
        "referenceDropped": clamped.reference_dropped,
    });
    let saved = save_picture(
        &app,
        &engines,
        project_out,
        &parsed.destination,
        &bytes,
        &clamped.prompt,
        meta,
    );
    if saved["success"] == json!(true) {
        progress(json!({ "status": "done" }));
    }
    Ok(saved)
}

/// The cloud pictures being drawn, for `sd:cancel`.
static CLOUD_JOBS: LazyLock<Jobs> = LazyLock::new(Jobs::default);

/// The reply for a failed cloud job. A provider that no longer makes pictures names the saved model as gone.
fn cloud_failure(failed: Value, model: &str) -> Value {
    if failed["code"] != "unknown-provider" {
        return failed;
    }
    let mut reply = failure("E_MODEL_GONE", "unknown-provider");
    reply["params"] = json!({ "model": model });
    reply
}

/// The cloud model the Settings picked: provider id and model id.
#[derive(Clone, Default)]
struct CloudChoice {
    provider: String,
    model: String,
}

/// One job on the cloud model: the provider draws it and the picture is saved like a local one.
async fn cloud_job(
    app: &AppHandle,
    engines: &Engines,
    cloud: &CloudChoice,
    parsed: &sdlogic::Parsed,
    project_out: Option<(String, String)>,
    resolution: Option<(i64, i64)>,
    progress: &impl Fn(Value),
) -> Value {
    let prompt = parsed.input["prompt"].as_str().unwrap_or("").to_owned();
    let (width, height) = cloud_size(&parsed.input, resolution);
    progress(json!({ "status": "generating" }));
    let drawing = super::images::render(app, &cloud.provider, &cloud.model, &prompt, width, height);
    let bytes = match CLOUD_JOBS.run(&parsed.request_id, drawing).await {
        Some(Ok(bytes)) => bytes,
        None => {
            progress(json!({ "status": "cancelled" }));
            return failure("E_CANCELLED", "Cancelled");
        }
        Some(Err(failed)) => {
            let failure = cloud_failure(failed, &cloud.model);
            let why = failure.get("kind").or(failure.get("code"));
            app.state::<AppState>().diag.warn(
                "sd",
                "cloud picture failed",
                Some(json!({ "why": why })),
            );
            progress(json!({ "status": "error", "error": failure["error"] }));
            return failure;
        }
    };
    let meta = cloud_meta(&cloud.model, &parsed.init, &bytes);
    let saved = save_picture(
        app,
        engines,
        project_out,
        &parsed.destination,
        &bytes,
        &prompt,
        meta,
    );
    if saved["success"] == json!(true) {
        progress(json!({ "status": "done" }));
    }
    saved
}

/// The size to ask a provider for: the request's own, else the one from Settings. A batch asks for the size of the
/// picture it varies, and one over the limit keeps its shape.
fn cloud_size(input: &Value, resolution: Option<(i64, i64)>) -> (u32, u32) {
    let (width, height) = resolution.unwrap_or((1024, 1024));
    let asked = |name: &str, fallback: i64| input[name].as_f64().unwrap_or(fallback as f64);
    let (width, height) = (asked("width", width), asked("height", height));
    let shrink = (2048.0 / width.max(height)).min(1.0);
    let side = |length: f64| (length * shrink).round().clamp(64.0, 2048.0) as u32;
    (side(width), side(height))
}

/// What a cloud picture's reply says about it. Providers may draw another size than they were asked for, take no
/// seed from Draggy, and are sent the text alone.
fn cloud_meta(model: &str, init: &Init, bytes: &[u8]) -> Value {
    let mut meta = json!({ "model": model, "referenceDropped": *init != Init::None });
    if let Some((width, height)) = crate::images::size::size_of(bytes) {
        meta["width"] = json!(width);
        meta["height"] = json!(height);
    }
    meta
}

/// `target` with the ending of the format the picture came in. A path that changes takes a free name: the request
/// allowed replacing `target` alone.
fn path_for_format(target: &str, ext: &str, exists: impl Fn(&str) -> bool) -> String {
    let (stem, ending) = target.rsplit_once('.').unwrap_or((target, ""));
    let ending = ending.to_ascii_lowercase();
    if ending == ext || (ending == "jpeg" && ext == "jpg") {
        return target.to_owned();
    }
    let first = format!("{stem}.{ext}");
    if !exists(&first) {
        return first;
    }
    (2..)
        .map(|count| format!("{stem}-{count}.{ext}"))
        .find(|path| !exists(path))
        .unwrap_or(first)
}

/// Writes a finished picture to the project target or the created folder and merges `meta` into the reply.
fn save_picture(
    app: &AppHandle,
    engines: &Engines,
    project_out: Option<(String, String)>,
    destination: &sdlogic::Destination,
    bytes: &[u8],
    prompt: &str,
    meta: Value,
) -> Value {
    let with_meta = |mut reply: Value| {
        if let (Some(reply), Some(meta)) = (reply.as_object_mut(), meta.as_object()) {
            reply.extend(meta.clone());
        }
        reply
    };
    // A cloud provider may send JPEG or WebP; the file keeps the format it came in.
    let (mime, ext) = crate::images::cloud::format_of(bytes).unwrap_or(("image/png", "png"));
    if let Some((workspace, target)) = project_out {
        let target = path_for_format(&target, ext, |path| {
            super::files::project_target(&workspace, path).is_ok_and(|file| file.exists())
        });
        let data_url = format!(
            "data:{mime};base64,{}",
            base64::engine::general_purpose::STANDARD.encode(bytes)
        );
        let chat = match destination {
            sdlogic::Destination::Project { chat, .. } => chat.clone(),
            sdlogic::Destination::Chat => None,
        };
        return match super::files::write_project_image(
            &workspace,
            &target,
            &data_url,
            chat.as_deref(),
        ) {
            Ok((path, checkpoint_id, created)) => {
                super::files::announce(
                    app,
                    &workspace,
                    &json!({ "success": true, "path": path.to_string_lossy() }),
                );
                with_meta(json!({
                    "success": true,
                    "path": path.to_string_lossy(),
                    "filename": path.file_name().map(|n| n.to_string_lossy().into_owned()),
                    "checkpointId": checkpoint_id,
                    "created": created,
                }))
            }
            Err(message) => failure(
                "E_SAVE",
                if message.is_empty() {
                    "The image could not be saved".to_owned()
                } else {
                    message
                },
            ),
        };
    }

    let out_dir = super::files::created_dir(&engines.user_data);
    if let Err(error) = fs::create_dir_all(&out_dir) {
        return failure("E_FAILED", error.to_string());
    }
    let stamp = sdlogic::stamp_of(now_ms() / 1000);
    let name = image_models::requests::output_name(prompt, &stamp, |candidate| {
        out_dir.join(candidate).with_extension(ext).exists()
    });
    let name = match name.strip_suffix(".png") {
        Some(stem) if ext != "png" => format!("{stem}.{ext}"),
        _ => name,
    };
    let path = out_dir.join(&name);
    if let Err(error) = fs::write(&path, bytes) {
        return failure("E_FAILED", error.to_string());
    }
    with_meta(json!({
        "success": true,
        "path": path.to_string_lossy(),
        "filename": name,
        "created": true,
    }))
}

/// Cancels one request by id. Returns whether the request was known and the cancel was taken.
pub(crate) async fn sd_cancel(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = text(&args, 0);
    let engines = app.state::<AppState>().engines.clone();
    let stopped = CLOUD_JOBS.cancel(&id) || engines.sd.cancel(&id).await;
    Ok(json!({ "success": stopped }))
}

/// Stops the image server and frees its memory.
async fn sd_stop(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let engines = app.state::<AppState>().engines.clone();
    engines.sd.stop().await;
    Ok(json!({ "success": true }))
}

/// Stops the chat model so its memory goes to the image engine.
async fn stop_chat_model(engines: &Engines) {
    engines.llama().await.stop().await;
}

/// Size in GB of the chat model file that is running, 0 when none runs or the file cannot be read.
fn loaded_chat_gb(running: bool, model: Option<&Path>) -> f64 {
    if !running {
        return 0.0;
    }
    model
        .and_then(|path| std::fs::metadata(path).ok())
        .map_or(0.0, |meta| meta.len() as f64 / 1024_f64.powi(3))
}

/// Starts the image engine with one model and its LoRA folder, plus the placement flags. Returns the failure code and message.
async fn start_engine(
    engines: &Engines,
    binary: &Path,
    resolved: &image_models::Resolved,
    chosen: &str,
    loras_dir: &Path,
    flags: &[&'static str],
) -> Result<(), (String, String)> {
    let mut args = image_models::model_args(resolved)
        .map_err(|message| ("E_MODEL_MISSING".to_owned(), message))?;
    args.push("--lora-model-dir".into());
    args.push(loras_dir.to_string_lossy().into_owned());
    args.extend(flags.iter().map(|flag| (*flag).to_owned()));
    let gb = 1024_f64.powi(3);
    let size_gb = resolved
        .paths
        .iter()
        .map(|(_, path)| fs::metadata(path).map_or(0, |m| m.len()))
        .sum::<u64>() as f64
        / gb;
    let deadline = Duration::from_millis(sdlogic::load_deadline_ms(size_gb));
    let setup = crate::engines::EngineSetup::new(engines).await;
    engines
        .sd
        .start(binary, &args, chosen, deadline, &setup.env)
        .await
        .map_err(|error| (error.code.to_owned(), error.message))
}

#[cfg(test)]
mod loaded_chat_tests {
    use super::loaded_chat_gb;
    use std::path::Path;

    #[test]
    fn nothing_loaded_counts_as_zero() {
        assert_eq!(
            loaded_chat_gb(false, Some(Path::new("/nope/model.gguf"))),
            0.0
        );
        assert_eq!(loaded_chat_gb(true, None), 0.0);
        assert_eq!(
            loaded_chat_gb(true, Some(Path::new("/definitely/missing.gguf"))),
            0.0
        );
    }

    #[test]
    fn running_model_counts_its_file_size_in_gb() {
        let dir = std::env::temp_dir().join(format!("loaded-chat-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("chat.gguf");
        std::fs::write(&file, vec![0_u8; 1024 * 1024]).unwrap();
        let gb = loaded_chat_gb(true, Some(&file));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!((gb - 1.0 / 1024.0).abs() < 1e-9);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_provider_without_pictures_names_the_saved_model() {
        let failed = |code: &str| json!({ "success": false, "code": code });
        let gone = cloud_failure(failed("unknown-provider"), "black-forest-labs/FLUX.2-pro");
        assert_eq!(gone["code"], "E_MODEL_GONE");
        assert_eq!(gone["params"]["model"], "black-forest-labs/FLUX.2-pro");
        assert_eq!(cloud_failure(failed("E_CLOUD"), "m"), failed("E_CLOUD"));
    }
}

#[cfg(test)]
mod running_tests {
    use super::*;

    fn running(reference: &str, model_id: &str, staged: &[&str]) -> Running {
        Running {
            reference: reference.to_owned(),
            model_id: model_id.to_owned(),
            staged: staged.iter().map(|name| (*name).to_owned()).collect(),
            cancel: Cancel::new(),
        }
    }

    #[test]
    fn a_cancel_reaches_every_download_of_its_model_and_no_other() {
        let downloads = Downloads::from([
            (0, running("x/flux", "file:flux.gguf", &[])),
            (1, running("x/flux", "file:flux.gguf", &[])),
            (2, running("x/chroma", "file:chroma.gguf", &[])),
        ]);
        let cancelled = || [0, 1, 2].map(|number| downloads[&number].cancel.is_cancelled());
        assert!(!cancel_running(&downloads, "x/other"));
        assert_eq!(cancelled(), [false; 3]);
        assert!(cancel_running(&downloads, "x/flux"));
        assert_eq!(cancelled(), [true, true, false]);
        assert!(cancel_running(&downloads, "file:chroma.gguf"));
        assert_eq!(cancelled(), [true; 3]);
    }

    #[test]
    fn a_part_that_another_download_fetches_is_not_cleared() {
        let names = ["flux.gguf", "vae.unverified"].map(str::to_owned);
        let other = running("x/chroma", "file:chroma.gguf", &["vae.unverified"]);
        assert_eq!(
            unwanted(&names, &Downloads::from([(0, other)])),
            ["flux.gguf"]
        );
        assert_eq!(unwanted(&names, &Downloads::new()).len(), 2);
    }
}

#[cfg(test)]
mod cloud_tests {
    use super::*;
    use crate::images::cloud::decode_b64;

    #[test]
    fn a_provider_is_asked_for_the_size_the_request_names() {
        let input = |extra: Value| {
            let mut raw = json!({ "requestId": "r1", "prompt": "a fox" });
            let raw = raw.as_object_mut().expect("object");
            raw.extend(extra.as_object().expect("object").clone());
            let raw = Value::Object(raw.clone());
            sdlogic::parse_request(&raw).expect("request").input
        };
        let wide = input(json!({ "width": 1536, "height": 864 }));
        assert_eq!(cloud_size(&wide, Some((512, 512))), (1536, 864));
        let large = input(json!({ "width": 4096, "height": 2304 }));
        assert_eq!(cloud_size(&large, None), (2048, 1152), "it keeps its shape");
        assert_eq!(cloud_size(&input(json!({})), Some((512, 768))), (512, 768));
        assert_eq!(cloud_size(&input(json!({})), None), (1024, 1024));
    }

    #[test]
    fn a_picture_is_saved_under_the_ending_of_its_format() {
        let path = |target: &str, ext: &str| {
            path_for_format(target, ext, |path| matches!(path, "a/b.jpg" | "a/b-2.jpg"))
        };
        assert_eq!(path("a/fox.png", "webp"), "a/fox.webp");
        assert_eq!(path("a.b/fox.v2.png", "jpg"), "a.b/fox.v2.jpg");
        assert_eq!(path("a/b.png", "jpg"), "a/b-3.jpg", "another file is kept");
        // The request named these itself, so whether they may be replaced was checked before.
        for (target, ext) in [("a/b.JPG", "jpg"), ("a/b.jpeg", "jpg"), ("a/b.png", "png")] {
            assert_eq!(path(target, ext), target);
        }
    }

    #[test]
    fn a_cloud_picture_tells_its_real_size_and_that_the_reference_was_not_used() {
        let png = decode_b64("iVBORw0KGgoAAAANSUhEUgAAADAAAAAgCAIAAADbtmxL").expect("base64");
        let reference = Init::Created("fox.png".to_owned());
        assert_eq!(
            cloud_meta("m", &reference, &png),
            json!({ "model": "m", "referenceDropped": true, "width": 48, "height": 32 })
        );
        assert_eq!(
            cloud_meta("m", &Init::None, b"?"),
            json!({ "model": "m", "referenceDropped": false })
        );
    }
}
