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
use crate::terminals::launch;
use crate::terminals::tasks::StartOptions;
use crate::terminals::vm;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "commands:run" => commands_run);
    register!(registry, "commands:detach" => commands_detach);
    register!(registry, "commands:resetState" => commands_reset_state);
    register!(registry, "commands:cancel" => commands_cancel);
    register!(registry, "sandbox:status" => sandbox_status);
    register!(registry, "sandbox:image" => sandbox_image);
    register!(registry, "sandbox:install" => sandbox_install);
    register!(registry, "sandbox:installWsl" => sandbox_install_wsl);
    register!(registry, "sandbox:prepare" => sandbox_prepare);
    register!(registry, "sandbox:gitNotice" => sandbox_git_notice);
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
    Ok(vm::status(&data_dir(&app), resource_dir(&app).as_deref(), fresh).await)
}

/// The pinned image's name, when it is the one set up here; otherwise null.
async fn sandbox_image(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let ready =
        vm::status(&data_dir(&app), resource_dir(&app).as_deref(), false).await["state"] == "ready";
    Ok(draggy_tools::vm::setup::image_name()
        .filter(|_| ready)
        .map_or(
            Value::Null,
            |(name, suite)| json!({ "name": name, "suite": suite }),
        ))
}

/// Downloads the sandbox. The renderer calls it only after the user agreed to the download.
async fn sandbox_install(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(vm::install(&data_dir(&app), resource_dir(&app).as_deref()).await)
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
    let network = !from_chat && flag(options, "vmNetwork");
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

    let chat_id = opt_text(options, "chatId")
        .or_else(|| (!workspace.is_empty()).then(|| workspace.clone()))
        .unwrap_or_else(|| "default".to_owned());
    let (root, from_chat) =
        match command_root(&app, &workspace, &chat_id, flag(options, "chatFolder")).await {
            Ok(found) => found,
            Err(error) => return Ok(refused(&error)),
        };

    if flag(options, "elevated") && !from_chat {
        let timeout = option(options, "timeoutMs").and_then(Value::as_f64);
        let result = elevate::run_elevated(&command, &root, timeout).await;
        if let Some(chunk) = result["output"].as_str().filter(|chunk| !chunk.is_empty()) {
            emit(
                &app,
                "commands:output",
                json!({ "runId": run_id, "chunk": chunk }),
            );
        }
        return Ok(result);
    }

    let place = route(from_chat, options, cfg!(any(target_os = "linux", windows)));
    // The sandbox is the project's VM, or WSL container on Windows: the project read-write, the network as set.
    #[cfg(any(target_os = "linux", windows))]
    if place == Route::Vm {
        if flag(options, "background") {
            return Ok(refused(
                "Background tasks cannot run in the sandbox VM yet. Run the command in the foreground with a longer timeout_seconds.",
            ));
        }
        let output_app = app.clone();
        let output_run = run_id.clone();
        let run = vm::VmRun {
            run_id: run_id.clone(),
            root,
            command,
            shell: opt_text(options, "shell"),
            timeout: option(options, "timeoutMs").and_then(Value::as_f64),
            network: !from_chat && flag(options, "vmNetwork"),
            on_output: Arc::new(move |chunk: &str| {
                emit(
                    &output_app,
                    "commands:output",
                    json!({ "runId": output_run, "chunk": chunk }),
                );
            }),
        };
        return Ok(vm::run(&data_dir(&app), resource_dir(&app).as_deref(), run).await);
    }
    // macOS has no sandbox yet: a boxed command is refused, so the model asks to run it outside.
    if place != Route::Host {
        return Ok(refused(launch::NO_SANDBOX));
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
        auto_detach: option(options, "autoDetach").and_then(Value::as_bool) != Some(false),
        on_output: Arc::new(move |chunk: &str| {
            emit(
                &output_app,
                "commands:output",
                json!({ "runId": output_run, "chunk": chunk }),
            );
        }),
    };
    Ok(commands::run(tasks_manager(&app), request).await)
}

/// Where a command goes. One meant for the sandbox never falls through to this computer.
#[derive(Debug, PartialEq, Eq)]
enum Route {
    Vm,
    Refused,
    Host,
}

/// A chat's own folder is always sandboxed unless the user approved running outside it.
fn route(from_chat: bool, options: Option<&Value>, has_vm: bool) -> Route {
    let sandboxed = !flag(options, "outsideSandbox") && (from_chat || flag(options, "sandbox"));
    match (sandboxed, has_vm) {
        (false, _) => Route::Host,
        (true, true) => Route::Vm,
        (true, false) => Route::Refused,
    }
}

async fn commands_detach(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(commands::detach(&text(args.first())))
}

async fn commands_reset_state(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(json!({ "success": commands::reset_state(&text(args.first())) }))
}

async fn commands_cancel(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let run_id = text(args.first());
    Ok(json!({ "success": vm::cancel(&run_id) || commands::cancel(&run_id) }))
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

    fn options(sandbox: Option<bool>, outside: Option<bool>) -> Value {
        let mut options = serde_json::Map::new();
        if let Some(sandbox) = sandbox {
            options.insert("sandbox".into(), json!(sandbox));
        }
        if let Some(outside) = outside {
            options.insert("outsideSandbox".into(), json!(outside));
        }
        Value::Object(options)
    }

    #[test]
    fn routes_each_command_by_its_options() {
        let table = [
            // (from chat, sandbox, outsideSandbox, has a VM) -> route
            (false, None, None, true, Route::Host),
            (false, Some(false), None, true, Route::Host),
            (false, Some(true), None, true, Route::Vm),
            (false, Some(true), None, false, Route::Refused),
            (false, Some(true), Some(true), true, Route::Host),
            (true, None, None, true, Route::Vm),
            (true, Some(false), None, true, Route::Vm),
            (true, None, None, false, Route::Refused),
            (true, None, Some(true), true, Route::Host),
            (true, Some(true), Some(true), false, Route::Host),
        ];
        for (from_chat, sandbox, outside, has_vm, want) in table {
            let options = options(sandbox, outside);
            assert_eq!(
                route(from_chat, Some(&options), has_vm),
                want,
                "chat {from_chat} sandbox {sandbox:?} outside {outside:?} vm {has_vm}"
            );
        }
        assert_eq!(route(false, None, true), Route::Host);
        assert_eq!(route(true, None, false), Route::Refused);
    }

    #[test]
    fn a_sandboxed_command_never_routes_to_the_host() {
        let flags = [None, Some(false), Some(true)];
        for from_chat in [false, true] {
            for sandbox in flags {
                for outside in flags {
                    for has_vm in [false, true] {
                        let options = options(sandbox, outside);
                        let sandboxed =
                            outside != Some(true) && (from_chat || sandbox == Some(true));
                        if sandboxed {
                            assert_ne!(
                                route(from_chat, Some(&options), has_vm),
                                Route::Host,
                                "chat {from_chat} sandbox {sandbox:?} vm {has_vm}"
                            );
                        }
                    }
                }
            }
        }
    }
}
