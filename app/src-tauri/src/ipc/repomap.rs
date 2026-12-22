//! `repomap:tool`: `repo_map` and `code_search` for the web loop, over the same index the Rust loop and
//! `draggy acp` use.

use std::path::Path;
use std::sync::Arc;

use draggy_repomap::RepoIndex;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry};
use crate::AppState;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "repomap:tool" => tool);
}

/// The index of a folder, kept in the app's cache, and the watcher that keeps it current.
pub(crate) fn index(app: &AppHandle, workspace: &str, root: &Path) -> Option<Arc<RepoIndex>> {
    super::files::ensure_workspace_watcher(app, workspace, root);
    let cache = app.state::<AppState>().storage.data_dir().join("cache");
    match draggy_repomap::shared(root, &cache) {
        Ok(index) => Some(index),
        Err(error) => {
            tracing::warn!(%error, "repo map unavailable");
            None
        }
    }
}

/// `tool(workspaceId, name, args)`: the tool's text.
async fn tool(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = args
        .first()
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let name = args
        .get(1)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let input = args.get(2).cloned().unwrap_or(Value::Null);
    let Some(root) = super::storage::workspace_root(&app, &workspace).await else {
        return Ok(json!(format!(
            "TOOL ERROR ({name}): This conversation has no folder."
        )));
    };
    let Some(index) = index(&app, &workspace, &root) else {
        return Ok(json!(format!(
            "TOOL ERROR ({name}): The map of this folder could not be opened."
        )));
    };
    let embedder = super::library::code_embedder(&app, tokio::runtime::Handle::current());
    let text = super::storage::blocking(move || {
        draggy_agent_tools::repomap::run(&index, Some(embedder.as_ref()), &name, &input)
    })
    .await?;
    Ok(json!(text))
}
