//! The files a person keeps with a project in Chat: copies in `project-files/<project>`, where the folder is the list.
//! Short ones go to the model whole. The others are looked through with the Library's search, which indexes the folder.

mod folder;

use std::collections::HashSet;
use std::io;

use draggy_documents::office_files::DOCUMENT_TEXT_LIMIT;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::library;
use super::storage::{blocking, js_string};
use super::{IpcError, Registry};
use folder::{Kept, discard, discard_all, folder, keep, kept, mark, marked, unmark};

use crate::AppState;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "project-files:list" => list);
    register!(registry, "project-files:add" => add);
    register!(registry, "project-files:remove" => remove);
    register!(registry, "project-files:turn" => turn);
}

fn failure(error: impl std::fmt::Display) -> Value {
    json!({ "success": false, "error": error.to_string() })
}

/// The files with, for each one not sent whole, whether the search can look through it.
async fn read(
    app: &AppHandle,
    project: &str,
    window: Option<&Value>,
) -> Result<(Vec<Kept>, HashSet<String>), String> {
    let window = window
        .and_then(Value::as_u64)
        .and_then(|tokens| usize::try_from(tokens).ok());
    let folder = folder(&library::data_dir(app), project).ok_or("unknown project")?;
    let files = blocking(move || kept(&folder, window))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())?;
    let indexed = if files.iter().all(|file| file.whole) {
        HashSet::new()
    } else {
        library::indexed_names(app, project).await
    };
    Ok((files, indexed))
}

async fn list(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let project = js_string(args.first());
    Ok(match read(&app, &project, args.get(1)).await {
        Ok((files, indexed)) => {
            let files: Vec<Value> = files
                .iter()
                .map(|file| {
                    json!({
                        "name": file.name,
                        "whole": file.whole,
                        "searchable": indexed.contains(&file.name),
                        "cut": file.chars >= DOCUMENT_TEXT_LIMIT,
                        "unreadable": file.unreadable,
                    })
                })
                .collect();
            let folder = folder(&library::data_dir(&app), &project).unwrap_or_default();
            json!({ "success": true, "files": files, "folder": folder.to_string_lossy() })
        }
        Err(error) => failure(error),
    })
}

/// What a turn carries of the files: `ProjectFiles` of the agent.
async fn turn(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let project = js_string(args.first());
    Ok(match read(&app, &project, args.get(1)).await {
        Ok((files, indexed)) => {
            let (whole, long): (Vec<&Kept>, Vec<&Kept>) = files.iter().partition(|file| file.whole);
            let (searched, unread): (Vec<&str>, Vec<&str>) = long
                .iter()
                .map(|file| file.name.as_str())
                .partition(|name| indexed.contains(*name));
            let whole: Vec<Value> = whole
                .iter()
                .map(|file| json!({ "name": file.name, "text": &*file.text }))
                .collect();
            json!({ "success": true, "files": { "whole": whole, "searched": searched, "unread": unread } })
        }
        Err(error) => failure(error),
    })
}

async fn add(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(folder) = folder(&library::data_dir(&app), &js_string(args.first())) else {
        return Ok(failure("unknown project"));
    };
    let name = js_string(args.get(1));
    let Some(bytes) = super::documents::bytes_arg(args.get(2)) else {
        return Ok(failure("no file data"));
    };
    Ok(
        match blocking(move || keep(&folder, &name, &bytes)).await? {
            Ok(Ok(name)) => json!({ "success": true, "name": name }),
            Ok(Err(refusal)) => json!({ "success": false, "refused": refusal.code() }),
            Err(error) => failure(error),
        },
    )
}

async fn remove(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (project, name) = (js_string(args.first()), js_string(args.get(1)));
    let Some(folder) = folder(&library::data_dir(&app), &project) else {
        return Ok(failure("unknown project"));
    };
    if name.is_empty() {
        return Ok(failure("no file name"));
    }
    // The index goes first: a file still listed can be removed again, while text found in a gone file can't.
    if let Err(error) = library::forget(&app, &project, &name).await {
        return Ok(failure(error));
    }
    let gone = name.clone();
    if let Err(error) = blocking(move || discard(&folder, &gone)).await? {
        return Ok(failure(error));
    }
    // Once more, for an index run that wrote the file's text in between.
    Ok(match library::forget(&app, &project, &name).await {
        Ok(()) => json!({ "success": true }),
        Err(error) => failure(error),
    })
}

/// Notes that a project's files go with it, before the project itself does. A start then finishes what was cut short.
pub(super) async fn about_to_delete(app: &AppHandle, project: &str) {
    if let Some(folder) = folder(&library::data_dir(app), project)
        && let Err(error) = on_disk(move || mark(&folder)).await
    {
        warn_of_left_over(app, &error);
    }
}

/// Takes the note back when the project stayed. Otherwise deletes its files, then its index, then the note.
pub(super) async fn settle(app: &AppHandle, project: String, deleted: bool) {
    let folder = folder(&library::data_dir(app), &project);
    if deleted {
        if let Some(folder) = folder.clone()
            && let Err(error) = on_disk(move || discard_all(&folder)).await
        {
            warn_of_left_over(app, &error);
            return;
        }
        if !library::drop_project(app, project).await {
            return;
        }
    }
    if let Some(folder) = folder
        && let Err(error) = on_disk(move || unmark(&folder)).await
    {
        warn_of_left_over(app, &error);
    }
}

/// Finishes at a start the deletions the app was closed in.
pub(super) async fn drop_left_over(app: &AppHandle) {
    let data = library::data_dir(app);
    let noted = blocking(move || marked(&data)).await.unwrap_or_default();
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return;
    };
    if noted.is_empty() {
        return;
    }
    let listed = match blocking(move || storage.list_workspaces()).await {
        Ok(Ok(listed)) => listed,
        Ok(Err(error)) => return warn_of_left_over(app, &error.to_string()),
        Err(error) => return warn_of_left_over(app, &error.to_string()),
    };
    for project in noted {
        let deleted = listed.iter().all(|one| one.id != project);
        settle(app, project, deleted).await;
    }
}

async fn on_disk(work: impl FnOnce() -> io::Result<()> + Send + 'static) -> Result<(), String> {
    blocking(work)
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| error.to_string())
}

fn warn_of_left_over(app: &AppHandle, reason: &str) {
    app.state::<AppState>().diag.warn(
        "workspace",
        "files of a deleted project stay until the next start",
        Some(json!({ "reason": reason })),
    );
}
