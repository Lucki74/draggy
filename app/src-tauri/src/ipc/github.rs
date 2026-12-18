//! GitHub sign-in and the PR card. The token is kept in the keystore, which hands every value it holds to the log
//! scrubber, and never goes back to the renderer: the renderer learns only the login it belongs to.

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use draggy_agent_tools::github::{
    self, DevicePoll, GitRepo, GithubGroup, HttpApi, RepoSource, TokenSource,
};
use draggy_storage::Workspace;
use serde_json::{Value, json};
use tauri::AppHandle;

use super::storage::{js_string, refused, with_storage};
use super::web::keys::with_store;
use super::{IpcError, Registry};

const OWNER: &str = "github:account";
/// The OAuth app the device flow signs in to, set at build time. Without one, a pasted token is the way in.
const CLIENT_ID: Option<&str> = option_env!("DRAGGY_GITHUB_CLIENT_ID");

/// The token and login for this run when the keystore could not start.
static THIS_RUN: Mutex<Option<(String, String)>> = Mutex::new(None);

pub fn register_all(registry: &mut Registry) {
    register!(registry, "github:status" => github_status);
    register!(registry, "github:setToken" => github_set_token);
    register!(registry, "github:signOut" => github_sign_out);
    register!(registry, "github:deviceStart" => github_device_start);
    register!(registry, "github:devicePoll" => github_device_poll);
    register!(registry, "github:tool" => github_tool);
    register!(registry, "github:pr" => github_pr);
    register!(registry, "github:ciLog" => github_ci_log);
}

fn stored(app: &AppHandle, field: &str) -> Option<String> {
    with_store(app, |store| store.get(OWNER, field))
        .flatten()
        .filter(|value| !value.is_empty())
}

/// The token Draggy signed in with, else `GITHUB_TOKEN` or `GH_TOKEN`.
pub fn token(app: &AppHandle) -> Option<String> {
    stored(app, "token")
        .or_else(|| {
            THIS_RUN
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .as_ref()
                .map(|(token, _)| token.clone())
        })
        .or_else(github::env_token)
}

pub fn token_source(app: &AppHandle) -> TokenSource {
    let app = app.clone();
    Arc::new(move || token(&app))
}

fn login(app: &AppHandle) -> Option<String> {
    stored(app, "login").or_else(|| {
        THIS_RUN
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .map(|(_, login)| login.clone())
    })
}

fn keep(app: &AppHandle, token: &str, login: &str) {
    let saved = with_store(app, |store| {
        store.set(OWNER, "token", token).is_ok() && store.set(OWNER, "login", login).is_ok()
    })
    .unwrap_or(false);
    *THIS_RUN.lock().unwrap_or_else(PoisonError::into_inner) =
        (!saved).then(|| (token.to_owned(), login.to_owned()));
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

/// `github:status []`: whether a token is there, whose it is, and whether the device flow is offered.
async fn github_status(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let signed_in = token(&app).is_some();
    Ok(json!({
        "signedIn": signed_in,
        "login": if signed_in { login(&app) } else { None },
        "deviceFlow": CLIENT_ID.is_some_and(|id| !id.is_empty()),
    }))
}

/// `github:setToken [token]`: checks a pasted token with GitHub, then keeps it.
async fn github_set_token(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let token = js_string(args.first()).trim().to_owned();
    if token.is_empty() {
        return Ok(refused("Paste a token first."));
    }
    let checked = token.clone();
    let found = blocking(move || {
        github::whoami(&HttpApi::new(
            runtime(),
            Arc::new(move || Some(checked.clone())),
        ))
    })
    .await
    .unwrap_or_else(|| Err("The check stopped.".to_owned()));
    Ok(match found {
        Ok(login) => {
            keep(&app, &token, &login);
            json!({ "success": true, "login": login })
        }
        Err(error) => refused(&github::redact(&error, Some(&token))),
    })
}

/// `github:signOut []`: forgets the token.
async fn github_sign_out(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    with_store(&app, |store| store.delete(OWNER).is_ok());
    *THIS_RUN.lock().unwrap_or_else(PoisonError::into_inner) = None;
    Ok(json!({ "success": true }))
}

/// `github:deviceStart []`: the code the user types on github.com.
async fn github_device_start(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(client) = CLIENT_ID.filter(|id| !id.is_empty()) else {
        return Ok(refused(
            "This build has no GitHub sign-in. Paste a token instead.",
        ));
    };
    let started = blocking(move || github::device_start(&HttpApi::anonymous(runtime()), client))
        .await
        .unwrap_or_else(|| Err("The sign-in stopped.".to_owned()));
    Ok(match started {
        Ok(code) => json!({ "success": true, "code": code }),
        Err(error) => refused(&error),
    })
}

/// `github:devicePoll [deviceCode]`: whether the user has entered the code yet. On success the token is kept.
async fn github_device_poll(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(client) = CLIENT_ID.filter(|id| !id.is_empty()) else {
        return Ok(json!({ "status": "failed", "error": "No GitHub sign-in in this build." }));
    };
    let device = js_string(args.first());
    let polled = blocking(move || {
        let anonymous = HttpApi::anonymous(runtime());
        match github::device_poll(&anonymous, client, &device) {
            DevicePoll::Token(token) => {
                let checked = token.clone();
                let api = HttpApi::new(runtime(), Arc::new(move || Some(checked.clone())));
                match github::whoami(&api) {
                    Ok(login) => Ok((token, login)),
                    Err(error) => Err(DevicePoll::Failed(error)),
                }
            }
            other => Err(other),
        }
    })
    .await
    .unwrap_or_else(|| Err(DevicePoll::Failed("The sign-in stopped.".to_owned())));
    Ok(match polled {
        Ok((token, login)) => {
            keep(&app, &token, &login);
            json!({ "status": "done", "login": login })
        }
        Err(DevicePoll::Pending) => json!({ "status": "pending" }),
        Err(DevicePoll::SlowDown) => json!({ "status": "slowDown" }),
        Err(DevicePoll::Failed(error)) => json!({ "status": "failed", "error": error }),
        Err(DevicePoll::Token(_)) => json!({ "status": "failed" }),
    })
}

/// The tool group for a project, or why there is none.
async fn group_for(app: &AppHandle, workspace_id: &str) -> Result<GithubGroup, Value> {
    let root = root_of(app, workspace_id)
        .await
        .ok_or_else(|| refused("This project has no folder."))?;
    Ok(GithubGroup::for_project(root, runtime(), token_source(app)))
}

/// `github:tool [workspaceId, name, args]`: one GitHub tool for the TypeScript loop, run as the Rust loop runs it.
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
    let text = blocking(move || group.call(&name, &input))
        .await
        .unwrap_or_default();
    Ok(json!(text))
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

/// `github:ciLog [workspaceId, number]`: the failing steps of a pull request's CI, for the Fix CI button.
async fn github_ci_log(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(root) = root_of(&app, &js_string(args.first())).await else {
        return Ok(refused("This project has no folder."));
    };
    let number = args.get(1).and_then(Value::as_u64).unwrap_or_default();
    let token = token_source(&app);
    let secret = token();
    let found = blocking(move || {
        let repo = GitRepo {
            root,
            runtime: runtime(),
        }
        .repo()?;
        github::ci_report(&HttpApi::new(runtime(), token), &repo, number)
    })
    .await
    .unwrap_or_else(|| Err("The check stopped.".to_owned()));
    Ok(match found {
        Ok(report) => json!({ "success": true, "log": github::redact(&report, secret.as_deref()) }),
        Err(error) => refused(&github::redact(&error, secret.as_deref())),
    })
}
