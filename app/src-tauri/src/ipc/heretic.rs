//! `heretic:*` channels: build a model with its refusals removed, report progress, cancel.

use std::sync::{Arc, Mutex, PoisonError};

use draggy_engine::binary_manager::TarExtractor;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry, emit};
use crate::AppState;
use crate::engines::heretic::{self, Job, Request};
use crate::engines::{RUNNER, host_platform};

pub fn register_all(registry: &mut Registry) {
    register!(registry, "heretic:build" => build);
    register!(registry, "heretic:cancel" => cancel);
}

/// The one build allowed at a time.
static ACTIVE: Mutex<Option<Arc<Job>>> = Mutex::new(None);

/// Holds the busy slot until dropped.
struct Busy;

impl Drop for Busy {
    fn drop(&mut self) {
        *ACTIVE.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

fn claim(job: Arc<Job>) -> Option<Busy> {
    let mut slot = ACTIVE.lock().unwrap_or_else(PoisonError::into_inner);
    if slot.is_some() {
        return None;
    }
    *slot = Some(job);
    Some(Busy)
}

fn field<'a>(options: &'a Value, key: &str) -> &'a str {
    options.get(key).and_then(Value::as_str).unwrap_or_default()
}

async fn build(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let options = args.first().cloned().unwrap_or(Value::Null);
    let request = match Request::parse(
        field(&options, "repo"),
        field(&options, "quant"),
        field(&options, "name"),
    ) {
        Ok(request) => request,
        Err(error) => return Ok(json!({ "success": false, "error": error })),
    };
    let job = Arc::new(Job::new());
    let Some(_busy) = claim(job.clone()) else {
        return Ok(json!({ "success": false, "error": "A build is already running" }));
    };
    let state = app.state::<AppState>();
    let engines = state.engines.clone();
    let Some(net) = engines.net.as_ref() else {
        return Ok(json!({ "success": false, "error": "The network is not available" }));
    };
    let extractor = TarExtractor::for_platform(&RUNNER, &host_platform());
    let progress = |value: Value| {
        emit(&app, "heretic-progress", value);
    };
    let result = heretic::build(
        &engines.user_data,
        &engines.models_dir(),
        net,
        &extractor,
        &request,
        &job,
        &progress,
    )
    .await;
    match result {
        Ok(filename) => Ok(json!({ "success": true, "filename": filename })),
        Err(error) => {
            let cancelled = error == "Cancelled";
            if !cancelled {
                state
                    .diag
                    .warn("heretic", &format!("build failed: {error}"), None);
            }
            Ok(json!({ "success": false, "cancelled": cancelled, "error": error }))
        }
    }
}

async fn cancel(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let active = ACTIVE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    if let Some(job) = active {
        job.cancel().await;
    }
    Ok(json!({ "success": true }))
}
