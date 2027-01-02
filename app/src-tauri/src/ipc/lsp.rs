//! `lsp:*` channels: the language servers that check the agent's edits, for the web loop's file tools and the
//! settings page. The Rust loop reaches the same manager through `diagnostics`.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock, Once};
use std::time::Duration;

use draggy_agent_tools::{Diagnostics, LspDiagnostics};
use draggy_lsp::{Check, EDIT_TIMEOUT, Manager, TOOL_TIMEOUT};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager as _};

use super::{IpcError, Registry};
use crate::AppState;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "lsp:check" => check);
    register!(registry, "lsp:servers" => servers);
    register!(registry, "lsp:settings" => settings);
    register!(registry, "lsp:setWarnings" => set_warnings);
}

/// Every language server the app started, for both loops.
static MANAGER: LazyLock<Arc<Manager>> = LazyLock::new(Manager::new);
static WARNINGS: AtomicBool = AtomicBool::new(false);
static LOADED: Once = Once::new();

fn settings_path(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().storage.data_dir().join("lsp.json")
}

/// Whether warnings are reported as well as errors, read once from `lsp.json`.
fn warnings(app: &AppHandle) -> bool {
    LOADED.call_once(|| {
        let saved = std::fs::read_to_string(settings_path(app))
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(&text).ok());
        let on = saved.is_some_and(|value| value["warnings"] == true);
        WARNINGS.store(on, Ordering::Release);
    });
    WARNINGS.load(Ordering::Acquire)
}

/// The Rust loop's checks for a project folder, as `lsp:check` does them for the web loop.
pub(crate) fn diagnostics(
    app: &AppHandle,
    root: &Path,
    runtime: &tokio::runtime::Handle,
    sandboxed: bool,
) -> Arc<dyn Diagnostics> {
    Arc::new(LspDiagnostics {
        manager: MANAGER.clone(),
        root: root.to_path_buf(),
        runtime: runtime.clone(),
        sandboxed,
        warnings: warnings(app),
    })
}

/// `check(workspaceId, paths, {sandboxed, tool})`: reads each file and asks its server.
async fn check(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = args.first().and_then(Value::as_str).unwrap_or_default();
    let paths: Vec<String> = args
        .get(1)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let options = args.get(2).cloned().unwrap_or(Value::Null);
    let sandboxed = options["sandboxed"] != false;
    let tool = options["tool"] == true;
    let Some(root) = super::storage::workspace_root(&app, workspace).await else {
        return Ok(
            json!({ "report": null, "covered": false, "answered": false, "error": "This conversation has no project folder." }),
        );
    };
    let data = app.state::<AppState>().storage.data_dir().to_path_buf();
    let context =
        crate::agent::tools::project_context(&root, &data, tokio::runtime::Handle::current());
    let mut resolved = Vec::new();
    for path in &paths {
        match context.resolve(path, true, "read") {
            Ok(path) => resolved.push(path),
            Err(error) if tool => {
                return Ok(
                    json!({ "report": null, "covered": false, "answered": false, "error": error }),
                );
            }
            Err(_) => {}
        }
    }
    let check = Check {
        sandboxed,
        timeout: if tool { TOOL_TIMEOUT } else { EDIT_TIMEOUT },
    };
    let found =
        draggy_agent_tools::diagnostics::found(&MANAGER, &root, &resolved, check, warnings(&app))
            .await;
    let path = resolved.first().map(|path| path.display().to_string());
    Ok(
        json!({ "report": found.report, "covered": found.covered, "answered": found.answered, "path": path }),
    )
}

/// Every server the app knows, and where it was found on PATH.
async fn servers(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    MANAGER.rescan();
    let found = tauri::async_runtime::spawn_blocking(draggy_lsp::servers::available)
        .await
        .unwrap_or_default();
    Ok(Value::Array(
        found
            .into_iter()
            .map(|(server, path)| {
                json!({
                    "id": server.id,
                    "program": server.program,
                    "extensions": server.extensions,
                    "path": path.map(|path| path.display().to_string()),
                    "runsProjectCode": server.runs_project_code,
                })
            })
            .collect(),
    ))
}

async fn settings(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "warnings": warnings(&app) }))
}

async fn set_warnings(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let on = args.first().and_then(Value::as_bool).unwrap_or(false);
    warnings(&app);
    WARNINGS.store(on, Ordering::Release);
    let path = settings_path(&app);
    if let Err(error) = std::fs::write(&path, json!({ "warnings": on }).to_string()) {
        app.state::<AppState>()
            .diag
            .warn("lsp", &format!("settings not saved: {error}"), None);
    }
    Ok(json!({ "warnings": on }))
}

/// Stops every server, as the app quits.
pub(crate) fn stop_all() {
    let manager = MANAGER.clone();
    tauri::async_runtime::block_on(async move {
        let _ = tokio::time::timeout(Duration::from_secs(2), manager.stop_all()).await;
    });
}
