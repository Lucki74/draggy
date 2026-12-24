//! Handlers for the model download and lookup channels.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, Once, PoisonError};

use draggy_models::download::Cancel;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;

use super::storage::blocking;
use super::{IpcError, Registry};
use crate::AppState;
use crate::models::{drives, hub, large_store, location};

pub fn register_all(registry: &mut Registry) {
    register!(registry, "largemodel:plan" => plan);
    register!(registry, "largemodel:download" => download);
    register!(registry, "largemodel:cancel" => cancel);
    register!(registry, "largemodel:mirrors-get" => mirrors_get);
    register!(registry, "largemodel:mirrors-set" => mirrors_set);
    register!(registry, "search-models" => search_models);
    register!(registry, "models:org-avatar" => org_avatar);
    register!(registry, "resolve-model-url" => resolve_model_url);
    register!(registry, "model-size" => model_size);
    register!(registry, "models:location" => location_state);
    register!(registry, "models:set-location" => set_location);
    register!(registry, "models:pick-location" => pick_location);
}

/// Where models are kept, where they could go, and whether that can still change.
async fn location_state(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let engines = Arc::clone(&app.state::<AppState>().engines);
    blocking(move || {
        let current = engines.models_dir();
        json!({
            "current": current.to_string_lossy(),
            "chosen": location::chosen(&engines.user_data),
            "locked": location::is_locked(&engines.user_data, &current),
            "candidates": location::to_json(&location::candidates(&engines.user_data)),
        })
    })
    .await
}

/// Refused once the current folder holds models: nothing here moves them.
async fn set_location(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let engines = Arc::clone(&app.state::<AppState>().engines);
    let dir = PathBuf::from(text(args.first()));
    blocking(move || {
        let current = engines.models_dir();
        if dir != current && location::is_locked(&engines.user_data, &current) {
            return json!({ "success": false, "error": "has-models" });
        }
        match location::save(&engines.user_data, &dir) {
            Ok(()) => {
                engines.set_models_dir(dir);
                json!({ "success": true })
            }
            Err(error) => json!({ "success": false, "error": error }),
        }
    })
    .await
}

/// A folder of the user's own. Models go in `Draggy/models` inside it unless it is a `models` folder.
async fn pick_location(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let dialog_app = app.clone();
    let picked = blocking(move || dialog_app.dialog().file().blocking_pick_folder()).await?;
    Ok(match picked.and_then(|folder| folder.into_path().ok()) {
        Some(path) => {
            let dir = models_folder_in(&path);
            json!({ "success": true, "path": dir.to_string_lossy() })
        }
        None => json!({ "success": false }),
    })
}

fn models_folder_in(picked: &Path) -> PathBuf {
    if picked
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case("models"))
    {
        picked.to_path_buf()
    } else {
        picked.join("Draggy").join("models")
    }
}

fn target_for(app: &AppHandle, repo: &str, files: &[large_store::RepoFile]) -> large_store::Target {
    let engines = &app.state::<AppState>().engines;
    if location::saved_is_present(&engines.user_data) {
        let dir = engines.models_dir();
        large_store::plan_preferring(repo, files, &drives::drives_for(&dir), &dir)
    } else {
        large_store::plan_target(repo, files, &drives::drives())
    }
}

/// The one repository download allowed at a time.
static ACTIVE: Mutex<Option<Arc<Cancel>>> = Mutex::new(None);

/// Holds the busy slot until dropped.
struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

fn claim(cancel: Arc<Cancel>) -> Option<Busy> {
    let mut slot = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_some() {
        return None;
    }
    *slot = Some(cancel);
    Some(Busy)
}

fn text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::String(text)) => text.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn data_dir() -> Result<std::path::PathBuf, IpcError> {
    crate::paths::data_dir(std::env::var_os("APPDATA")).map_err(IpcError::Failed)
}

async fn plan(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let repo = text(args.first());
    let client = match hub::client() {
        Ok(client) => client,
        Err(error) => return Ok(json!({ "success": false, "error": error })),
    };
    let files = match large_store::fetch_manifest(client.as_ref(), &repo).await {
        Ok(files) => files,
        Err(error) => return Ok(json!({ "success": false, "error": error })),
    };
    let target = target_for(&app, &repo, &files);
    Ok(json!({
        "success": true,
        "files": files.len(),
        "totalBytes": large_store::total_bytes(&files),
        "target": target.to_json(),
    }))
}

async fn download(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let cancel = Arc::new(Cancel::new());
    let Some(_busy) = claim(cancel.clone()) else {
        return Ok(json!({ "ok": false, "error": "busy" }));
    };
    let options = args.first().cloned().unwrap_or(Value::Null);
    let repo = text(options.get("repo"));
    let client = match hub::client() {
        Ok(client) => client,
        Err(error) => return Ok(json!({ "ok": false, "error": error })),
    };
    let files = match large_store::fetch_manifest(client.as_ref(), &repo).await {
        Ok(files) => files,
        Err(error) => return Ok(json!({ "ok": false, "error": error })),
    };
    let volume = match target_for(&app, &repo, &files) {
        large_store::Target::Found { volume, .. } => volume,
        large_store::Target::Refused { reason, need_bytes } => {
            let mut refusal = json!({ "ok": false, "error": reason });
            if let Some(need) = need_bytes {
                refusal["needBytes"] = json!(need);
            }
            return Ok(refusal);
        }
    };
    let dest = match options.get("destDir").and_then(Value::as_str) {
        Some(dir) if !dir.is_empty() => std::path::PathBuf::from(dir),
        _ => large_store::default_dir(&volume, &repo),
    };
    let diag = Some(app.state::<AppState>().diag.clone());
    // The folder locks once bytes are on disk, so a download that never got going leaves it changeable.
    let user_data = app.state::<AppState>().engines.user_data.clone();
    let started = Once::new();
    let emitter = app.clone();
    let request = large_store::Request {
        repo,
        files,
        dest,
        bandwidth_bps: number(options.get("bandwidthBps")).max(0.0) as u64,
        cancel,
        diag,
        progress: Arc::new(move |progress: Value| {
            if progress["doneBytes"]
                .as_i64()
                .is_some_and(|bytes| bytes > 0)
            {
                started.call_once(|| location::mark_downloaded(&user_data));
            }
            crate::ipc::emit(&emitter, "largemodel-progress", progress);
        }),
    };
    Ok(large_store::download_repo(client, request).await)
}

async fn cancel(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let active = ACTIVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(cancel) = active {
        cancel.cancel();
    }
    Ok(json!({ "success": true }))
}

async fn mirrors_get(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let store = large_store::Mirrors::new(&data_dir()?);
    Ok(store.get(&text(args.first())))
}

async fn mirrors_set(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let store = large_store::Mirrors::new(&data_dir()?);
    let paths = match args.get(1) {
        Some(Value::Array(paths)) => paths.clone(),
        _ => Vec::new(),
    };
    store
        .set(&text(args.first()), &paths)
        .map_err(IpcError::Failed)
}

async fn search_models(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let query = text(args.first());
    let hub = match hub::hub() {
        Ok(hub) => hub,
        Err(error) => return Ok(json!({ "success": false, "error": error })),
    };
    let models = hub.search(&query, hub::now_ms()).await;
    Ok(json!({ "success": true, "models": models }))
}

/// A Hugging Face organization's avatar from the disk cache, or from the hub on a miss.
async fn org_avatar(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let org = text(args.first());
    let Ok(data_dir) = crate::paths::data_dir(std::env::var_os("APPDATA")) else {
        return Ok(json!({ "success": false }));
    };
    let url = crate::models::avatars::avatar(&data_dir, &org).await;
    Ok(json!({ "success": true, "url": url }))
}

async fn model_size(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let name = text(args.first());
    let tag = match args.get(1) {
        Some(Value::String(tag)) if !tag.is_empty() => tag.clone(),
        _ => "latest".to_owned(),
    };
    let hub = match hub::hub() {
        Ok(hub) => hub,
        Err(error) => return Ok(json!({ "success": false, "error": error })),
    };
    Ok(match hub.model_size(&name, &tag).await {
        Some(bytes) => json!({ "success": true, "bytes": bytes }),
        None => json!({ "success": false, "error": "Size lookup unavailable" }),
    })
}

async fn resolve_model_url(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let reference = text(args.first());
    let include_draft = args
        .get(1)
        .and_then(|options| options.get("includeDraft"))
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let hub = hub::hub().map_err(IpcError::Failed)?;
    let download = hub.resolve_download(&reference, include_draft).await;
    Ok(serde_json::to_value(download).unwrap_or(Value::Null))
}
