//! The handlers ported so far: app info, links to the system browser, renderer log lines and the quit handshake.

use serde_json::{Value, json};
use tauri::{AppHandle, Manager, Url};
use tauri_plugin_opener::OpenerExt;

use super::{IpcError, Registry};
use crate::AppState;
#[cfg(target_os = "macos")]
use crate::top_row::page_zoom;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "app:version" => app_version);
    register!(registry, "app:open-link" => open_link);
    register!(registry, "logs:write" => logs_write);
    register!(registry, "logs:batch" => logs_write);
    register!(registry, "app:saves-flushed" => saves_flushed);
    register!(registry, "window:page-zoom" => page_zoom);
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
        "platform": super::hardware::node_platform(),
        "arch": arch,
        "packaged": !cfg!(debug_assertions),
        "canElevate": crate::terminals::elevate::available(),
    }))
}

/// Hands a web, mail or phone link to the system browser, mail program or phone.
async fn open_link(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let link = args.first().and_then(Value::as_str).unwrap_or_default();
    let url = system_link(link)
        .ok_or_else(|| IpcError::Failed("not a web, mail or phone link".to_owned()))?;
    app.opener()
        .open_url(url.as_str(), None::<&str>)
        .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(Value::Null)
}

fn system_link(link: &str) -> Option<Url> {
    let url = Url::parse(link).ok()?;
    matches!(url.scheme(), "http" | "https" | "mailto" | "tel").then_some(url)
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

/// Only the macOS top row follows the zoom, so elsewhere the page is told its plain size.
#[cfg(not(target_os = "macos"))]
async fn page_zoom(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!(1.0))
}

#[cfg(test)]
mod tests {
    use super::system_link;

    #[test]
    fn only_web_mail_and_phone_links_go_to_the_system() {
        for link in [
            "https://example.com/a?b=c",
            "http://example.com/",
            "mailto:someone@example.com",
            "tel:+100",
        ] {
            assert_eq!(system_link(link).map(String::from).as_deref(), Some(link));
        }
        for link in [
            "",
            "example.com",
            "file:///etc/passwd",
            "draggy://settings",
            "javascript:alert(1)",
            "ms-settings:",
        ] {
            assert_eq!(system_link(link), None, "{link}");
        }
    }
}
