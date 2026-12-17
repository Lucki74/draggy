//! `risk:*` channels for smart approvals: report the model's state, install or remove it, rate one command.

use std::fs;
use std::sync::atomic::{AtomicBool, Ordering};

use draggy_engine::binary_manager::TarExtractor;
use draggy_risk::RaterError;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry, emit};
use crate::AppState;
use crate::engines::risk::{self, Layout, MODEL};
use crate::engines::{RUNNER, host_platform};

pub fn register_all(registry: &mut Registry) {
    register!(registry, "risk:status" => status);
    register!(registry, "risk:install" => install);
    register!(registry, "risk:remove" => remove);
    register!(registry, "risk:rate" => rate);
}

/// One install at a time.
static INSTALLING: AtomicBool = AtomicBool::new(false);
/// The idle sweep starts with the first rating.
static SWEEPING: AtomicBool = AtomicBool::new(false);

async fn status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let state = app.state::<AppState>();
    Ok(risk::status(&state.engines.user_data, MODEL.loaded()))
}

async fn install(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    if INSTALLING.swap(true, Ordering::AcqRel) {
        return Ok(json!({ "success": false, "error": "The risk model is already installing" }));
    }
    let state = app.state::<AppState>();
    let engines = state.engines.clone();
    let result = match engines.net.as_ref() {
        None => Err("The network is not available".to_string()),
        Some(net) => {
            let extractor = TarExtractor::for_platform(&RUNNER, &host_platform());
            let progress = |value: Value| {
                emit(&app, "risk-progress", value);
            };
            risk::install(&engines.user_data, net, &extractor, &progress).await
        }
    };
    INSTALLING.store(false, Ordering::Release);
    MODEL.reset();
    match result {
        Ok(()) => Ok(json!({ "success": true })),
        Err(error) => {
            state
                .diag
                .warn("risk", &format!("install failed: {error}"), None);
            Ok(json!({ "success": false, "error": error }))
        }
    }
}

async fn remove(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    MODEL.reset();
    let state = app.state::<AppState>();
    let layout = Layout::new(&state.engines.user_data);
    for dir in [&layout.model, &layout.runtime] {
        if let Err(error) = fs::remove_dir_all(dir)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            return Ok(json!({ "success": false, "error": error.to_string() }));
        }
    }
    Ok(json!({ "success": true }))
}

fn sweep() {
    if SWEEPING.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async {
        loop {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            MODEL.tick();
        }
    });
}

fn error_name(error: &RaterError) -> String {
    match error {
        RaterError::Timeout => "timeout".into(),
        RaterError::Missing => "missing".into(),
        RaterError::Rejected(_) => "rejected".into(),
        RaterError::Engine(message) => message.clone(),
    }
}

async fn rate(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let segment = args
        .first()
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string();
    let shell = args.get(1).and_then(Value::as_str).map(str::to_string);
    sweep();
    let state = app.state::<AppState>();
    match MODEL.rate(&state.engines.user_data, segment, shell).await {
        Ok(band) => Ok(json!({ "success": true, "band": risk::band_name(band) })),
        Err(error) => {
            if let RaterError::Engine(message) = &error {
                state
                    .diag
                    .warn("risk", &format!("rating failed: {message}"), None);
            }
            Ok(json!({ "success": false, "error": error_name(&error) }))
        }
    }
}
