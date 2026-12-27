//! Handlers for the git channels. Read calls take a workspace or chat folder; stage, unstage, commit and
//! switch branch write to it. Failures come back as `{ success: false, error }`.

mod ops;

use draggy_js::truthy;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use draggy_tools::fs_guard::{Guard, ResolveOptions};
use draggy_tools::git::{self, ChangesQuery, Compared, MAX_DIFF_FILES, SpawnRunner, to_pathspec};
use rusqlite::{Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry};
use crate::{AppState, paths};
use ops::{DiffOptions, Git};

static GIT: LazyLock<Git<SpawnRunner>> = LazyLock::new(|| Git::new(SpawnRunner));
static CHANGES: LazyLock<git::Git> = LazyLock::new(git::Git::default);

pub fn register_all(registry: &mut Registry) {
    register!(registry, "git:status" => status);
    register!(registry, "git:diff" => diff);
    register!(registry, "git:log" => log);
    register!(registry, "git:changes" => changes);
    register!(registry, "git:branches" => branches);
    register!(registry, "git:stage" => stage);
    register!(registry, "git:unstage" => unstage);
    register!(registry, "git:commit" => commit);
    register!(registry, "git:checkout" => checkout);
}

const NO_FOLDER: &str = "This conversation has no project folder.";

async fn status(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(json!({ "success": true, "available": false, "isRepo": false }));
    };
    if let Some(gone) = folder_missing(&root) {
        return Ok(gone);
    }
    Ok(GIT.status(&diag, &root).await)
}

/// The status of a project whose folder was deleted, moved or is on a drive that is not connected.
/// A folder that is there but cannot be read is not called missing.
fn folder_missing(root: &Path) -> Option<Value> {
    matches!(root.try_exists(), Ok(false)).then(
        || json!({ "success": true, "available": false, "isRepo": false, "folderMissing": true }),
    )
}

/// Args: workspace, target, staged, untracked, ignoreWhitespace.
async fn diff(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    let relative = match pathspec(&root, args.get(1)) {
        Ok(relative) => relative,
        Err(error) => return Ok(fail(error)),
    };
    let opts = DiffOptions {
        relative: &relative,
        staged: truthy(args.get(2)),
        untracked: truthy(args.get(3)),
        ignore_whitespace: truthy(args.get(4)),
    };
    let scope = guard().scope(&root);
    let allow = |absolute: &Path| scope.allows(absolute);
    Ok(GIT.diff(&diag, &root, &opts, &allow).await)
}

/// What the page asks of `git:changes`: a commit or the uncommitted work, and one file to read by itself.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct ChangesArgs {
    commit: Option<String>,
    path: Option<String>,
    from: Option<String>,
    ignore_whitespace: bool,
}

/// Args: workspace, the query. Every changed file with its line counts, and the text of the ones that are not long.
async fn changes(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    let asked = args.get(1).cloned().unwrap_or_else(|| json!({}));
    let asked: ChangesArgs = match serde_json::from_value(asked) {
        Ok(asked) => asked,
        Err(error) => return Ok(fail(error.to_string())),
    };
    let query = ChangesQuery {
        compared: asked
            .commit
            .as_deref()
            .map_or(Compared::LastCommit, Compared::Commit),
        path: asked.path.as_deref(),
        from: asked.from.as_deref(),
        ignore_whitespace: asked.ignore_whitespace,
    };
    let scope = guard().scope(&root);
    let read = CHANGES.changes(&root, &query, |path| scope.allows(path));
    Ok(match read.await {
        Ok(found) => json!({
            "success": true,
            "files": found.files,
            "skipped": found.skipped,
            "uncounted": found.uncounted,
        }),
        Err(error) => fail(error.to_string()),
    })
}

async fn log(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    Ok(GIT
        .log(&diag, &root, js_number(args.get(1)), truthy(args.get(2)))
        .await)
}

async fn branches(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    Ok(GIT.branches(&diag, &root).await)
}

/// Args: workspace, targets (a list of paths, or one).
async fn stage(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    let paths = match relative_paths(&root, args.get(1)) {
        Ok(paths) => paths,
        Err(error) => return Ok(fail(error)),
    };
    Ok(GIT.stage(&diag, &root, &paths).await)
}

async fn unstage(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    let paths = match relative_paths(&root, args.get(1)) {
        Ok(paths) => paths,
        Err(error) => return Ok(fail(error)),
    };
    Ok(GIT.unstage(&diag, &root, &paths).await)
}

async fn commit(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    Ok(GIT.commit(&diag, &root, &nullish_text(args.get(1))).await)
}

async fn checkout(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let diag = app.state::<AppState>().diag.clone();
    let Some(root) = folder(text_of(args.first())).await else {
        return Ok(no_folder());
    };
    Ok(GIT.checkout(&diag, &root, &nullish_text(args.get(1))).await)
}

fn fail(error: impl Into<String>) -> Value {
    json!({ "success": false, "error": error.into() })
}

fn no_folder() -> Value {
    fail(NO_FOLDER)
}

/// Draggy's data folder, the same one the rest of the app opens. None when APPDATA is missing.
fn data_dir() -> Option<PathBuf> {
    paths::data_dir(std::env::var_os("APPDATA")).ok()
}

/// The guard that keeps Draggy's own storage out of reach.
fn guard() -> Guard {
    Guard::new(data_dir())
}

/// The folder a workspace id or `chat:<id>` names. The database read and any folder creation run off the
/// runtime. None when there is no folder.
async fn folder(id: String) -> Option<PathBuf> {
    let data_dir = data_dir()?;
    tauri::async_runtime::spawn_blocking(move || root_for(&data_dir, &id))
        .await
        .ok()
        .flatten()
}

fn root_for(data_dir: &Path, id: &str) -> Option<PathBuf> {
    // A chat with no project keeps its folder under the data folder, made on first use.
    if let Some(chat) = id.strip_prefix("chat:") {
        if !is_chat_id(chat) {
            return None;
        }
        let dir = data_dir.join("chats").join(chat);
        return std::fs::create_dir_all(&dir).ok().map(|()| dir);
    }
    let conn = Connection::open_with_flags(
        data_dir.join("draggy.db"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .ok()?;
    conn.query_row(
        "SELECT root_path FROM workspaces WHERE id = ?1",
        [id],
        |row| row.get::<_, Option<String>>(0),
    )
    .ok()
    .flatten()
    .filter(|root| !root.is_empty())
    .map(PathBuf::from)
}

fn is_chat_id(text: &str) -> bool {
    !text.is_empty()
        && text.len() <= 128
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// A path the renderer named, as git should see it inside the project. The same guard as reading the file,
/// which also keeps a credentials file out of a diff or a commit asked for by name.
fn pathspec(root: &Path, target: Option<&Value>) -> Result<String, String> {
    let text = text_of(target);
    if text.trim().is_empty() || text.trim() == "." {
        return Ok(".".to_owned());
    }
    let resolved = guard()
        .resolve_within(&[root.to_path_buf()], &text, ResolveOptions::default())
        .map_err(|refusal| refusal.0)?;
    // The guard answers with the real path, so the folder is compared in the same form.
    let real_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    to_pathspec(&real_root, &resolved).ok_or_else(|| "That path is outside the project.".to_owned())
}

/// Each target as a pathspec, at most `MAX_DIFF_FILES` of them. A single target counts as a list of one.
fn relative_paths(root: &Path, targets: Option<&Value>) -> Result<Vec<String>, String> {
    let list: Vec<Option<&Value>> = match targets {
        Some(Value::Array(items)) => items.iter().map(Some).collect(),
        other => vec![other],
    };
    list.into_iter()
        .take(MAX_DIFF_FILES)
        .map(|target| pathspec(root, target))
        .collect()
}

/// `String(value || "")`: the text of a truthy argument, empty otherwise.
fn text_of(value: Option<&Value>) -> String {
    if truthy(value) {
        nullish_text(value)
    } else {
        String::new()
    }
}

/// `String(value ?? "")`: the text of an argument, empty only when it is missing or null.
fn nullish_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Bool(flag)) => flag.to_string(),
        Some(Value::Number(number)) => number.to_string(),
        Some(other) => other.to_string(),
    }
}

/// `Number(value)` for a log limit. None stands for NaN, which the log call reads as "use the default".
fn js_number(value: Option<&Value>) -> Option<f64> {
    match value {
        None => None,
        Some(Value::Null) => Some(0.0),
        Some(Value::Bool(flag)) => Some(f64::from(u8::from(*flag))),
        Some(Value::Number(number)) => number.as_f64(),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                Some(0.0)
            } else {
                trimmed.parse().ok()
            }
        }
        Some(_) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_project_folder_that_is_gone_is_said_to_be_missing() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = dir.path().join("notes");
        std::fs::create_dir(&project).expect("folder");
        assert_eq!(folder_missing(&project), None);

        std::fs::remove_dir(&project).expect("removes");
        let status = folder_missing(&project).expect("missing");
        assert_eq!(status["folderMissing"], true);
        assert_eq!(status["isRepo"], false);
    }

    #[test]
    fn a_file_in_the_project_becomes_a_path_git_understands() {
        let project = tempfile::tempdir().expect("a folder");
        std::fs::create_dir(project.path().join("src")).expect("a folder inside");
        std::fs::write(project.path().join("src/kept.ts"), "").expect("a file");
        let whole = project.path().join("src/kept.ts");
        let ask = |path: &str| pathspec(project.path(), Some(&json!(path)));

        assert_eq!(ask("src/kept.ts").as_deref(), Ok("src/kept.ts"));
        assert_eq!(ask("src/deleted.ts").as_deref(), Ok("src/deleted.ts"));
        assert_eq!(ask(&whole.to_string_lossy()).as_deref(), Ok("src/kept.ts"));
        assert!(ask("../other.ts").is_err());
    }
}
