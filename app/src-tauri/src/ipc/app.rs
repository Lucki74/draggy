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

/// The "Command line tool" row's state. Non-null on macOS and in Linux AppImage builds (where
/// `APPIMAGE` is set); null on Windows and Linux .deb/.rpm, where the row does not exist.
/// `cli_link::report` reads the gate from its own `current_mode`, so the row appears everywhere
/// the module knows how to serve.
async fn cli_link_state(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    #[cfg(unix)]
    if let Some(report) = crate::cli_link::report() {
        return Ok(json!(report));
    }
    Ok(Value::Null)
}

async fn cli_link_install(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    cli_link_change(args, true).await
}

async fn cli_link_remove(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    cli_link_change(args, false).await
}

/// The argument is the text macOS shows in its administrator prompt (AppImage ignores it; the
/// AppImage install is user-space and never asks).
async fn cli_link_change(args: Vec<Value>, install: bool) -> Result<Value, IpcError> {
    #[cfg(unix)]
    {
        use crate::cli_link::{Change, apply};
        let prompt = args.first().and_then(Value::as_str).unwrap_or_default();
        let change = if install {
            Change::Install
        } else {
            Change::Remove
        };
        if let Some(report) = apply(change, prompt).await {
            return Ok(json!(report));
        }
    }
    let _ = (args, install);
    Ok(Value::Null)
}
