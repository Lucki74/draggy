//! A git worktree per task. A task is a project of its own whose folder is the worktree and whose settings keep the
//! task's branch and the project it came from, so its chats, files and diff work as in any project. The channels
//! start a task, show its diff, merge it back, name its unsaved work, discard it, and lock it to one session at a time.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use draggy_storage::{Workspace, WorkspaceKind};
use draggy_tools::git::SpawnRunner;
use draggy_tools::worktree::{self, MergeMode, MergeOutcome, TaskWorktree, Worktrees};
use serde_json::{Value, json};
use tauri::AppHandle;

use super::storage::{js_string, refused, with_storage};
use super::{IpcError, Registry};
use crate::agent::subagent::{ChildPlace, PlaceChild};
use crate::agent::tools::ToolSetup;

static TREES: LazyLock<Worktrees<SpawnRunner>> = LazyLock::new(|| Worktrees::new(SpawnRunner));

pub fn register_all(registry: &mut Registry) {
    register!(registry, "worktree:create" => worktree_create);
    register!(registry, "worktree:diff" => worktree_diff);
    register!(registry, "worktree:merge" => worktree_merge);
    register!(registry, "worktree:pending" => worktree_pending);
    register!(registry, "worktree:discard" => worktree_discard);
    register!(registry, "worktree:lock" => worktree_lock);
    register!(registry, "worktree:release" => worktree_release);
}

/// A task project's link back: the project it came from and its worktree.
struct Task {
    parent_id: String,
    task: TaskWorktree,
}

fn task_of(workspace: &Workspace) -> Option<Task> {
    let link = workspace.settings.get("worktree")?;
    Some(Task {
        parent_id: link.get("parentId")?.as_str()?.to_string(),
        task: serde_json::from_value(link.get("task")?.clone()).ok()?,
    })
}

async fn workspace(app: &AppHandle, id: &str) -> Option<Workspace> {
    let id = id.to_string();
    let found = with_storage(app, "worktree", Value::Null, move |storage| {
        Ok(serde_json::to_value(storage.get_workspace(&id)?).unwrap_or(Value::Null))
    })
    .await
    .ok()?;
    serde_json::from_value(found).ok()
}

fn salt() -> u32 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            elapsed.subsec_nanos() ^ elapsed.as_secs() as u32
        })
}

/// Starts a task from a project: its worktree on a new branch, locked for `owner`, and the task project saved.
async fn start(
    app: &AppHandle,
    parent_id: &str,
    label: &str,
    owner: &str,
) -> Result<(Workspace, TaskWorktree), String> {
    let parent = workspace(app, parent_id)
        .await
        .ok_or_else(|| "The project was not found.".to_string())?;
    if task_of(&parent).is_some() {
        return Err("A task cannot start a task of its own.".to_string());
    }
    let root = parent
        .root_path
        .clone()
        .filter(|root| !root.is_empty())
        .ok_or_else(|| "This project has no folder.".to_string())?;
    let id = worktree::task_id(label, salt());
    let task = TREES
        .create(Path::new(&root), &id)
        .await
        .map_err(|error| error.0)?;
    worktree::acquire(&task.top(), &id, owner).map_err(|error| error.0)?;
    let mut settings = match &parent.settings {
        Value::Object(map) => Value::Object(map.clone()),
        _ => json!({}),
    };
    settings["worktree"] = json!({ "parentId": parent.id, "task": task });
    let name = if parent.name.is_empty() {
        id.clone()
    } else {
        format!("{} · {id}", parent.name)
    };
    let draft = Workspace {
        id: format!("wt-{id}"),
        name,
        kind: WorkspaceKind::Project,
        root_path: Some(task.path.to_string_lossy().into_owned()),
        permission_mode: parent.permission_mode.clone(),
        settings,
        grants: parent.grants.clone(),
        ..Workspace::default()
    };
    let saved = with_storage(app, "worktree", Value::Null, move |storage| {
        Ok(serde_json::to_value(storage.save_workspace(&draft)?).unwrap_or(Value::Null))
    })
    .await
    .ok()
    .and_then(|saved| serde_json::from_value::<Workspace>(saved).ok());
    match saved {
        Some(saved) => Ok((saved, task)),
        None => {
            worktree::release(&task.top(), &id, owner);
            let _ = TREES.prune(Path::new(&root), &task).await;
            Err("The task could not be saved.".to_string())
        }
    }
}

/// Makes worktrees for the children of a turn in a project, each locked to the child while it runs.
pub(crate) fn child_place(app: &AppHandle, setup: &ToolSetup) -> Option<PlaceChild> {
    setup.project_root.as_ref()?;
    let app = app.clone();
    let parent = setup.workspace_id.clone();
    Some(Arc::new(move |label: &str| {
        let owner = worktree::lock_owner("subagent");
        let (workspace, task) =
            tauri::async_runtime::block_on(start(&app, &parent, label, &owner))?;
        let (top, id) = (task.top(), task.id.clone());
        Ok(ChildPlace {
            workspace_id: workspace.id,
            root: task.path.clone(),
            branch: task.branch.clone(),
            release: Some(Box::new(move || worktree::release(&top, &id, &owner))),
        })
    }))
}

/// The task and its parent's folder, or the reply that says which is missing.
async fn task_and_parent(app: &AppHandle, id: &str) -> Result<(Task, PathBuf), Value> {
    let Some(task) = workspace(app, id).await.as_ref().and_then(task_of) else {
        return Err(refused("This project is not a task worktree."));
    };
    let parent_root = workspace(app, &task.parent_id)
        .await
        .and_then(|parent| parent.root_path)
        .filter(|root| !root.is_empty());
    match parent_root {
        Some(root) => Ok((task, PathBuf::from(root))),
        None => Err(refused("The project this task came from is gone.")),
    }
}

/// `worktree:create [parentId, label, session]`: the new task project.
async fn worktree_create(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let parent = js_string(args.first());
    let label = js_string(args.get(1));
    let owner = worktree::lock_owner(&js_string(args.get(2)));
    Ok(match start(&app, &parent, &label, &owner).await {
        Ok((workspace, task)) => json!({ "success": true, "workspace": workspace, "task": task }),
        Err(error) => refused(&error),
    })
}

/// `worktree:diff [workspaceId]`: everything the task changed since it started, as a unified diff.
async fn worktree_diff(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (task, _) = match task_and_parent(&app, &js_string(args.first())).await {
        Ok(found) => found,
        Err(reply) => return Ok(reply),
    };
    Ok(match TREES.diff(&task.task).await {
        Ok(diff) => json!({ "success": true, "diff": diff, "task": task.task }),
        Err(error) => refused(&error.0),
    })
}

/// `worktree:merge [workspaceId, mode, message]`: lands the task on the branch it came from and removes it.
async fn worktree_merge(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (task, parent_root) = match task_and_parent(&app, &js_string(args.first())).await {
        Ok(found) => found,
        Err(reply) => return Ok(reply),
    };
    let mode = if js_string(args.get(1)) == "fastForward" {
        MergeMode::FastForward
    } else {
        MergeMode::Squash
    };
    let message = js_string(args.get(2));
    let message = if message.trim().is_empty() {
        task.task.id.clone()
    } else {
        message
    };
    let outcome = match TREES
        .merge_back(&parent_root, &task.task, mode, &message)
        .await
    {
        Ok(outcome) => outcome,
        Err(error) => return Ok(refused(&error.0)),
    };
    if !matches!(outcome, MergeOutcome::Conflicts { .. })
        && let Err(error) = TREES.prune(&parent_root, &task.task).await
    {
        return Ok(refused(&error.0));
    }
    Ok(json!({ "success": true, "result": outcome, "parentId": task.parent_id }))
}

/// `worktree:pending [workspaceId]`: whether the task holds work that a discard would lose. Reads only.
async fn worktree_pending(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (task, parent_root) = match task_and_parent(&app, &js_string(args.first())).await {
        Ok(found) => found,
        Err(reply) => return Ok(reply),
    };
    Ok(match TREES.pending(&parent_root, &task.task).await {
        Ok(pending) => json!({ "success": true, "pending": pending }),
        Err(error) => refused(&error.0),
    })
}

/// `worktree:discard [workspaceId]`: removes the worktree and its branch, keeping nothing.
async fn worktree_discard(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (task, parent_root) = match task_and_parent(&app, &js_string(args.first())).await {
        Ok(found) => found,
        Err(reply) => return Ok(reply),
    };
    Ok(match TREES.prune(&parent_root, &task.task).await {
        Ok(()) => json!({ "success": true, "parentId": task.parent_id }),
        Err(error) => refused(&error.0),
    })
}

/// `worktree:lock [workspaceId, session]`: holds the task for one session; another live one is refused.
async fn worktree_lock(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(task) = workspace(&app, &js_string(args.first()))
        .await
        .as_ref()
        .and_then(task_of)
    else {
        // An ordinary project has nothing to lock.
        return Ok(json!({ "success": true }));
    };
    let owner = worktree::lock_owner(&js_string(args.get(1)));
    Ok(
        match worktree::acquire(&task.task.top(), &task.task.id, &owner) {
            Ok(()) => json!({ "success": true }),
            Err(error) => refused(&error.0),
        },
    )
}

/// `worktree:release [workspaceId, session]`: gives the session's lock back.
async fn worktree_release(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    if let Some(task) = workspace(&app, &js_string(args.first()))
        .await
        .as_ref()
        .and_then(task_of)
    {
        let owner = worktree::lock_owner(&js_string(args.get(1)));
        worktree::release(&task.task.top(), &task.task.id, &owner);
    }
    Ok(json!({ "success": true }))
}
