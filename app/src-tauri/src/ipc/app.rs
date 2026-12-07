//! The handlers ported so far: app info, renderer log lines and the quit handshake.

use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry};
use crate::AppState;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "app:version" => app_version);
    register!(registry, "logs:write" => logs_write);
    register!(registry, "logs:batch" => logs_write);
    register!(registry, "app:saves-flushed" => saves_flushed);
    register!(registry, "cli-link:state" => cli_link_state);
    register!(registry, "cli-link:install" => cli_link_install);
    register!(registry, "cli-link:remove" => cli_link_remove);
}

/// Same fields as the Electron answer; the `electron` and `node` ones are empty until the UI drops them.
async fn app_version(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let arch = match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "arm64",
        other => other,
    };
    Ok(json!({
        "version": app.package_info().version.to_string(),
        "electron": "",
        "node": "",
        "chrome": tauri::webview_version().unwrap_or_default(),
        "platform": "win32",
        "arch": arch,
        "packaged": !cfg!(debug_assertions),
    }))
}

/// One entry or a batch; the writer clamps, scrubs and rate-limits them.
async fn logs_write(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    if let Some(entries) = args.first() {
        app.state::<AppState>().diag.ingest_renderer(entries);
    }
    Ok(Value::Null)
}

async fn saves_flushed(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    app.state::<AppState>().quit.note_flushed();
    Ok(Value::Null)
}

/// The macOS command line tool row's state; null elsewhere, where the row does not exist.
async fn cli_link_state(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    #[cfg(unix)]
    if cfg!(target_os = "macos") {
        return Ok(json!(crate::cli_link::report()));
    }
    Ok(Value::Null)
}

async fn cli_link_install(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    cli_link_change(args, true).await
}

async fn cli_link_remove(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    cli_link_change(args, false).await
}

/// The argument is the text macOS shows in its administrator prompt.
async fn cli_link_change(args: Vec<Value>, install: bool) -> Result<Value, IpcError> {
    #[cfg(unix)]
    if cfg!(target_os = "macos") {
        use crate::cli_link::{Change, apply};
        let prompt = args.first().and_then(Value::as_str).unwrap_or_default();
        let change = if install {
            Change::Install
        } else {
            Change::Remove
        };
        return Ok(json!(apply(change, prompt).await));
    }
    let _ = (args, install);
    Ok(Value::Null)
}
