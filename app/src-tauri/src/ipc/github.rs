//! The GitHub tools and the PR card. The token stays in the keystore, which hands every value it holds to the log
//! scrubber, and never goes to the renderer.

use std::path::PathBuf;
use std::sync::Arc;

use draggy_agent_tools::github::{self, GitRepo, GithubGroup, HttpApi, RepoSource, TokenSource};
use draggy_storage::Workspace;
use serde_json::{Value, json};
use tauri::AppHandle;

use super::storage::{js_string, refused, with_storage};
use super::web::keys::with_store;
use super::{IpcError, Registry};

/// Keystore owners: the GitHub extension, and the sign-in that Settings had before it.
const EXTENSION: &str = "github";
const OLD_SIGN_IN: &str = "github:account";
pub fn register_all(registry: &mut Registry) {
    register!(registry, "github:tool" => github_tool);
    register!(registry, "github:destination" => github_destination);
    register!(registry, "github:pr" => github_pr);
    register!(registry, "github:ciLog" => github_ci_log);
}

fn stored(app: &AppHandle, owner: &str, field: &str) -> Option<String> {
    with_store(app, |store| store.get(owner, field))
        .flatten()
        .filter(|value| !value.is_empty())
}

/// The GitHub extension's token, else one an older build signed in with, else `GITHUB_TOKEN` or `GH_TOKEN`.
pub fn token(app: &AppHandle) -> Option<String> {
    stored(app, EXTENSION, "GITHUB_PERSONAL_ACCESS_TOKEN")
        .or_else(|| stored(app, OLD_SIGN_IN, "token"))
        .or_else(github::env_token)
}

pub fn token_source(app: &AppHandle) -> TokenSource {
    let app = app.clone();
    Arc::new(move || token(&app))
}

fn runtime() -> tokio::runtime::Handle {
    tauri::async_runtime::handle().inner().clone()
}

/// Runs GitHub calls off the async runtime: they block on it.
async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tauri::async_runtime::spawn_blocking(work).await.ok()
}

async fn root_of(app: &AppHandle, id: &str) -> Option<PathBuf> {
    let id = id.to_owned();
    let found = with_storage(app, "github", Value::Null, move |storage| {
        Ok(serde_json::to_value(storage.get_workspace(&id)?).unwrap_or(Value::Null))
    })
    .await
    .ok()?;
    let workspace: Workspace = serde_json::from_value(found).ok()?;
    workspace
        .root_path
        .filter(|root| !root.is_empty())
        .map(PathBuf::from)
}

/// The tool group for a project, or why there is none.
async fn group_for(app: &AppHandle, workspace_id: &str) -> Result<GithubGroup, Value> {
    let root = root_of(app, workspace_id)
        .await
        .ok_or_else(|| refused("This project has no folder."))?;
    Ok(GithubGroup::for_project(root, runtime(), token_source(app)))
}

/// `github:tool [workspaceId, name, args, approved]`: one GitHub tool for the TypeScript loop, run as the Rust loop
/// runs it. `approved` is the place that was looked up, and agreed to where it may be somebody else's.
async fn github_tool(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let name = js_string(args.get(1));
    let group = match group_for(&app, &js_string(args.first())).await {
        Ok(group) => group,
        Err(_) => {
            return Ok(json!(format!(
                "TOOL ERROR ({name}): This project has no folder."
            )));
        }
    };
    let input = args.get(2).cloned().unwrap_or(Value::Null);
    let approved = args.get(3).and_then(Value::as_str).map(str::to_owned);
    let text = blocking(move || group.call(&name, &input, approved.as_deref()))
        .await
        .unwrap_or_default();
    Ok(json!(text))
}

/// `github:destination [workspaceId, name, args]`: where a call that posts would post to, for the approval card, and
/// whether that may belong to someone else.
async fn github_destination(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let name = js_string(args.get(1));
    let group = match group_for(&app, &js_string(args.first())).await {
        Ok(group) => group,
        Err(_) => {
            return Ok(refused(&format!(
                "TOOL ERROR ({name}): This project has no folder."
            )));
        }
    };
    let input = args.get(2).cloned().unwrap_or(Value::Null);
    let found = blocking(move || group.posts_to(&name, &input))
        .await
        .unwrap_or_else(|| Err("TOOL ERROR: The check stopped.".to_owned()));
    Ok(match found {
        Ok(place) => json!({
            "success": true,
            "target": place.as_ref().map(|place| &place.target),
            "others": place.as_ref().is_some_and(|place| place.others),
        }),
        Err(error) => refused(&error),
    })
}

/// `github:pr [workspaceId]`: the open pull request of the project's branch with its checks, or none.
async fn github_pr(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    if token(&app).is_none() {
        return Ok(json!({ "success": true, "pr": null }));
    }
    let Some(root) = root_of(&app, &js_string(args.first())).await else {
        return Ok(json!({ "success": true, "pr": null }));
    };
    let token = token_source(&app);
    let found = blocking(move || {
        let repo = GitRepo {
            root,
            runtime: runtime(),
        }
        .repo()?;
        github::pr_card(&HttpApi::new(runtime(), token), &repo, None)
    })
    .await
    .unwrap_or_else(|| Err("The check stopped.".to_owned()));
    Ok(match found {
        Ok(card) => json!({ "success": true, "pr": card }),
        Err(error) => refused(&error),
    })
}

/// `github:ciLog [workspaceId, repo, number]`: the failing steps of a pull request's CI, for the Fix CI button. `repo`
/// is the `owner/name` its card gave.
async fn github_ci_log(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(root) = root_of(&app, &js_string(args.first())).await else {
        return Ok(refused("This project has no folder."));
    };
    let place = js_string(args.get(1));
    let number = args.get(2).and_then(Value::as_u64).unwrap_or_default();
    let token = token_source(&app);
    let secret = token();
    let found = blocking(move || {
        let repo = GitRepo {
            root,
            runtime: runtime(),
        }
        .repo()?;
        github::ci_report(&HttpApi::new(runtime(), token), &repo, &place, number)
    })
    .await
    .unwrap_or_else(|| Err("The check stopped.".to_owned()));
    Ok(match found {
        Ok(report) => json!({ "success": true, "log": github::redact(&report, secret.as_deref()) }),
        Err(error) => refused(&github::redact(&error, secret.as_deref())),
    })
}
