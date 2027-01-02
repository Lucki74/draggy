//! Handlers for the command channels: a run in the foreground or as a task, detach, cancel and reset.

use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::storage::workspace_root;
use super::terminals::{option, refused, tasks_manager, text};
use super::{IpcError, Registry, emit};
use crate::AppState;
use crate::terminals::commands::{self, Request};
use crate::terminals::elevate;
use crate::terminals::new_files::Look;
use crate::terminals::tasks::StartOptions;
use crate::terminals::vm;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "commands:run" => commands_run);
    register!(registry, "commands:detach" => commands_detach);
    register!(registry, "commands:resetState" => commands_reset_state);
    register!(registry, "commands:folder" => commands_folder);
    register!(registry, "commands:cancel" => commands_cancel);
    register!(registry, "sandbox:status" => sandbox_status);
    register!(registry, "sandbox:image" => sandbox_image);
    register!(registry, "sandbox:install" => sandbox_install);
    register!(registry, "sandbox:setTier" => sandbox_set_tier);
    register!(registry, "sandbox:cancelInstall" => sandbox_cancel_install);
    register!(registry, "sandbox:remove" => sandbox_remove);
    register!(registry, "sandbox:storage" => sandbox_storage);
    register!(registry, "sandbox:installWsl" => sandbox_install_wsl);
    register!(registry, "sandbox:prepare" => sandbox_prepare);
    register!(registry, "sandbox:gitNotice" => sandbox_git_notice);
    register!(registry, "sandbox:backend" => sandbox_backend);
    register!(registry, "sandbox:setBackend" => sandbox_set_backend);
    register!(registry, "sandbox:pullDocker" => sandbox_pull_docker);
}

/// Whether the sandbox may have the network now. A reply keeps the settings it began with, so a switch turned off
/// since is read from the saved ones.
pub(crate) fn network_allowed(app: &AppHandle) -> bool {
    let raw = app
        .state::<AppState>()
        .storage
        .handle()
        .and_then(|db| db.get_value(crate::theme::SETTINGS_KEY).ok().flatten());
    network_allowed_in(raw.as_deref())
}

/// Only a saved "off" counts: missing or broken settings leave the choice to the caller.
fn network_allowed_in(raw: Option<&str>) -> bool {
    raw.and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|settings| settings.get("sandboxNetwork")?.as_bool())
        != Some(false)
}

/// Where the model's commands run: a project folder, or the chat's own folder for a chat with none.
async fn command_root(
    app: &AppHandle,
    workspace: &str,
    chat_id: &str,
    chat_folder: bool,
) -> Result<(PathBuf, bool), String> {
    match workspace_root(app, workspace).await {
        Some(root) => Ok((root, false)),
        None if chat_folder => chat_dir(app, chat_id).map(|dir| (dir, true)),
        None => Err("Commands run inside a project, and this conversation has none.".to_owned()),
    }
}

fn data_dir(app: &AppHandle) -> PathBuf {
    app.state::<AppState>().storage.data_dir().to_path_buf()
}

async fn sandbox_status(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let fresh = flag(args.first(), "fresh");
    let ask = flag(args.first(), "ask");
    Ok(vm::status(&data_dir(&app), resource_dir(&app).as_deref(), fresh, ask).await)
}

/// The pinned image's name, when it is the one set up here; otherwise null.
async fn sandbox_image(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let ready = vm::status(&data_dir(&app), resource_dir(&app).as_deref(), false, false).await["state"]
        == "ready";
    Ok(draggy_tools::vm::setup::image_name()
        .filter(|_| ready)
        .map_or(
            Value::Null,
            |(name, suite)| json!({ "name": name, "suite": suite }),
        ))
}

/// Downloads the sandbox. The renderer calls it only after the user agreed to the download.
async fn sandbox_install(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    // A tier switches a set-up sandbox once its image is in place; none sets up the chosen tier.
    let tier = args.first().and_then(Value::as_str);
    let emitter = app.clone();
    let on_progress = move |received: u64, total: u64| {
        let progress = json!({ "received": received, "total": total });
        emit(&emitter, "sandbox:progress", progress);
    };
    Ok(vm::install(
        &data_dir(&app),
        resource_dir(&app).as_deref(),
        tier,
        on_progress,
    )
    .await)
}

/// Stops the sandbox download that runs now. Its install call then answers `cancelled`.
async fn sandbox_cancel_install(_app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": vm::cancel_install() }))
}

/// Deletes the downloaded sandbox. The renderer calls it only after the user confirmed.
async fn sandbox_remove(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(vm::remove(&data_dir(&app), resource_dir(&app).as_deref()).await)
}

/// The disk space the sandbox takes, for Settings.
async fn sandbox_storage(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(vm::storage(&data_dir(&app), resource_dir(&app).as_deref()))
}

/// Picks the sandbox tier the next install downloads. Nothing is downloaded here.
async fn sandbox_set_tier(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let tier = text(args.first());
    Ok(vm::set_tier(&data_dir(&app), resource_dir(&app).as_deref(), &tier).await)
}

/// Where commands run, Docker's state and the hosts in `~/.ssh/config`, for Settings.
async fn sandbox_backend(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(vm::backend(&data_dir(&app), resource_dir(&app).as_deref()).await)
}

/// Keeps the backend the user picked: `{ backend, dockerImage, sshHost }`.
async fn sandbox_set_backend(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let choice = args
        .first()
        .cloned()
        .and_then(|value| serde_json::from_value::<vm::Choice>(value).ok());
    let Some(choice) = choice else {
        return Ok(refused("That is not a sandbox backend."));
    };
    Ok(vm::set_backend(
        &data_dir(&app),
        resource_dir(&app).as_deref(),
        choice,
    ))
}

/// Downloads the Docker image, only after the user clicked to download it.
async fn sandbox_pull_docker(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(vm::pull_docker(&data_dir(&app), resource_dir(&app).as_deref()).await)
}

/// Installs WSL on Windows, behind its administrator prompt. The renderer calls it only after the user agreed.
async fn sandbox_install_wsl(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(vm::install_wsl(&data_dir(&app), resource_dir(&app).as_deref()).await)
}

/// Boots the VM for a chat that can run commands, so its first command does not wait for the boot.
async fn sandbox_prepare(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = text(args.first());
    let options = args.get(1);
    let chat_id = opt_text(options, "chatId").unwrap_or_else(|| "default".to_owned());
    let Ok((root, from_chat)) =
        command_root(&app, &workspace, &chat_id, flag(options, "chatFolder")).await
    else {
        return Ok(json!({ "success": false }));
    };
    let network = !from_chat && flag(options, "vmNetwork") && network_allowed(&app);
    Ok(vm::prepare(
        &data_dir(&app),
        resource_dir(&app).as_deref(),
        &root,
        network,
    )
    .await)
}

/// What a sandbox did to git in the chat's folder, for the notice shown when a chat opens.
async fn sandbox_git_notice(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = text(args.first());
    let options = args.get(1);
    let chat_id = opt_text(options, "chatId").unwrap_or_else(|| "default".to_owned());
    match command_root(&app, &workspace, &chat_id, flag(options, "chatFolder")).await {
        Ok((root, _)) => Ok(vm::git_notice(&root).await),
        Err(_) => Ok(Value::Null),
    }
}

async fn commands_run(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = text(args.first());
    let run_id = text(args.get(1));
    let command = text(args.get(2));
    let options = args.get(3);
    // Before the first wait, since Stop can be pressed during it.
    let elevated = flag(options, "elevated").then(|| elevate::Listed::new(&run_id));

    let chat_id = opt_text(options, "chatId")
        .or_else(|| (!workspace.is_empty()).then(|| workspace.clone()))
        .unwrap_or_else(|| "default".to_owned());
    let (root, from_chat) =
        match command_root(&app, &workspace, &chat_id, flag(options, "chatFolder")).await {
            Ok(found) => found,
            Err(error) => return Ok(refused(&error)),
        };

    let look = Look::start(&root, &workspace, from_chat.then_some(chat_id.as_str()));
    if let Some(listed) = elevated.filter(|_| !from_chat) {
        let timeout = option(options, "timeoutMs").and_then(Value::as_f64);
        let result = elevate::run_elevated(&app, listed, &command, &root, timeout).await;
        if let Some(chunk) = result["output"].as_str().filter(|chunk| !chunk.is_empty()) {
            emit(
                &app,
                "commands:output",
                json!({ "runId": run_id, "chunk": chunk }),
            );
        }
        return Ok(look.end(result).await);
    }

    let sandboxed = in_sandbox(from_chat, options);
    // The sandbox is the project's VM, or WSL container on Windows: the project read-write, the network as set.
    if sandboxed {
        let background = flag(options, "background");
        let output_app = app.clone();
        let output_run = run_id.clone();
        let run = vm::VmRun {
            run_id: run_id.clone(),
            root,
            command,
            shell: opt_text(options, "shell"),
            timeout: option(options, "timeoutMs").and_then(Value::as_f64),
            network: !from_chat && flag(options, "vmNetwork") && network_allowed(&app),
            on_output: Arc::new(move |chunk: &str| {
                emit(
                    &output_app,
                    "commands:output",
                    json!({ "runId": output_run, "chunk": chunk }),
                );
            }),
            record: Some(super::files::recorder(&workspace, &chat_id)),
        };
        if background {
            let data = data_dir(&app);
            let resources = resource_dir(&app);
            let tasks = tasks_manager(&app);
            return Ok(vm::start_background(
                &data,
                resources.as_deref(),
                run,
                tasks,
                &chat_id,
            ));
        }
        let result = vm::run(&data_dir(&app), resource_dir(&app).as_deref(), run).await;
        return Ok(look.end(result).await);
    }
    let shell = opt_text(options, "shell");
    let default_shell = opt_text(options, "defaultShell");
    if flag(options, "background") {
        let started = tasks_manager(&app).start(&StartOptions {
            chat_id: &chat_id,
            cwd: &root,
            command: &command,
            shell: shell.as_deref(),
            default_shell: default_shell.as_deref(),
            cols: 120,
            rows: 30,
        });
        return Ok(match started {
            Ok(started) => {
                let mut body = json!({
                    "success": true,
                    "background": true,
                    "taskId": started.task.get("id").cloned().unwrap_or(Value::Null),
                    "shell": started.task.get("shell").cloned().unwrap_or(Value::Null),
                    "task": started.task,
                });
                if let Some(notice) = started.notice {
                    body["notice"] = json!(notice);
                }
                body
            }
            Err(error) => refused(&error),
        });
    }

    let output_app = app.clone();
    let output_run = run_id.clone();
    let request = Request {
        run_id: (!run_id.is_empty()).then(|| run_id.clone()),
        root,
        command,
        shell,
        default_shell,
        timeout: option(options, "timeoutMs").and_then(Value::as_f64),
        chat_id,
        on_output: Arc::new(move |chunk: &str| {
            emit(
                &output_app,
                "commands:output",
                json!({ "runId": output_run, "chunk": chunk }),
            );
        }),
    };
    Ok(look
        .end(commands::run(tasks_manager(&app), request).await)
        .await)
}

/// A command meant for the sandbox runs in the VM or is refused, never on this computer. A chat's own folder is
/// always sandboxed unless the user approved that one command outside it.
fn in_sandbox(from_chat: bool, options: Option<&Value>) -> bool {
    !flag(options, "outsideSandbox") && (from_chat || flag(options, "sandbox"))
}

async fn commands_detach(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(commands::detach(&text(args.first())))
}

async fn commands_reset_state(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": commands::reset_state(&text(args.first())) }))
}

/// Where a chat's last command ended, for the web loop's path rules.
async fn commands_folder(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let folder = commands::last_folder(&text(args.first())).unwrap_or_default();
    Ok(json!(folder.to_string_lossy()))
}

async fn commands_cancel(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let run_id = text(args.first());
    Ok(
        json!({ "success": vm::cancel(&run_id) || elevate::cancel(&run_id) || commands::cancel(&run_id) }),
    )
}

pub(super) fn opt_text(options: Option<&Value>, name: &str) -> Option<String> {
    option(options, name)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(super) fn flag(options: Option<&Value>, name: &str) -> bool {
    option(options, name).and_then(Value::as_bool) == Some(true)
}

pub(super) fn resource_dir(app: &AppHandle) -> Option<PathBuf> {
    app.path().resource_dir().ok()
}

/// The chat's own folder under the app data, made on first use.
pub(super) fn chat_dir(app: &AppHandle, chat_id: &str) -> Result<PathBuf, String> {
    let dir = app
        .state::<AppState>()
        .storage
        .chat_dir(chat_id)
        .ok_or_else(|| "That chat has no folder.".to_owned())?;
    fs::create_dir_all(&dir).map_err(|_| "The chat folder could not be created.".to_owned())?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_network_switched_off_mid_reply_is_off_for_the_next_command() {
        for (raw, allowed) in [
            (Some(r#"{"sandboxNetwork":false}"#), false),
            (Some(r#"{"sandboxNetwork":true}"#), true),
            (Some("{}"), true),
            (Some("not json"), true),
            (None, true),
        ] {
            assert_eq!(network_allowed_in(raw), allowed, "{raw:?}");
        }
    }

    #[test]
    fn only_an_approved_command_leaves_the_sandbox() {
        let table = [
            // (from chat, options) -> sandboxed
            (false, json!({}), false),
            (false, json!({ "sandbox": false }), false),
            (false, json!({ "sandbox": true }), true),
            (
                false,
                json!({ "sandbox": true, "outsideSandbox": false }),
                true,
            ),
            (
                false,
                json!({ "sandbox": true, "outsideSandbox": true }),
                false,
            ),
            (false, json!({ "outsideSandbox": true }), false),
            (true, json!({}), true),
            (true, json!({ "sandbox": false }), true),
            (true, json!({ "outsideSandbox": false }), true),
            (true, json!({ "outsideSandbox": true }), false),
            // Only a real true counts: a string or a number never takes a command out of the sandbox.
            (
                false,
                json!({ "sandbox": true, "outsideSandbox": "true" }),
                true,
            ),
            (true, json!({ "outsideSandbox": 1 }), true),
        ];
        for (from_chat, options, want) in table {
            assert_eq!(
                in_sandbox(from_chat, Some(&options)),
                want,
                "chat {from_chat} {options}"
            );
        }
        assert!(in_sandbox(true, None));
        assert!(!in_sandbox(false, None));
    }
}
