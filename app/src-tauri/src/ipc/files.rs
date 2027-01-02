//! Handlers for the files channels: the project file tools (`fs:*`) and the folder of files the model made.
//! Blocking file work runs on the blocking pool; every answer keeps the Electron shape.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use notify::{RecommendedWatcher, RecursiveMode, Watcher};

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use draggy_agent::blocked_paths::{blocked_aliases, led_out, on_disk_in_command};
use draggy_agent::command_paths::CommandPaths;
use draggy_documents::office_files::{
    is_executable_name, is_pdf, validate_generated_name, write_generated_file,
};
use draggy_storage::{Checkpoint as StoredCheckpoint, CheckpointInput, Storage};
use draggy_tools::files::{
    Action, Checkpoint, CheckpointStore, ContentKind, FileOps, MediaFile, NewCheckpoint, Query,
    Recycler, StoreError, content_hash, keep_blob,
};
use draggy_tools::fs_guard::{self, Guard, ResolveOptions};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_opener::OpenerExt;

use super::documents::{pick_save_path, safe_name};
use super::pdf_writer;
use super::{IpcError, Registry};
use crate::AppState;

/// The most a preview of a created file shows.
const PREVIEW_LIMIT: usize = 200 * 1024;
/// The most a Word file is handed over whole, as base64.
const MAX_DOCX_BYTES: u64 = 20 * 1024 * 1024;

type Roots = Box<dyn Fn(&str) -> Vec<PathBuf> + Send + Sync>;

/// Everything the file channels share, built once on first use.
pub struct Services {
    ops: FileOps<Checkpoints, TrashBin, Roots>,
    guard: Guard,
    store: Checkpoints,
    storage: Arc<Mutex<Storage>>,
    chats: PathBuf,
    data: PathBuf,
}

static SERVICES: OnceLock<Result<Arc<Services>, String>> = OnceLock::new();

fn services() -> Result<Arc<Services>, String> {
    SERVICES
        .get_or_init(|| {
            let data = crate::paths::data_dir(std::env::var_os("APPDATA"))?;
            build(data).map(Arc::new)
        })
        .clone()
}

fn build(data: PathBuf) -> Result<Services, String> {
    let storage = Arc::new(Mutex::new(Storage::open(&data).map_err(|e| e.to_string())?));
    let chats = data.join("chats");
    let store = Checkpoints {
        storage: Arc::clone(&storage),
        blobs: data.join("checkpoints"),
    };
    let roots_storage = Arc::clone(&storage);
    let roots_chats = chats.clone();
    let roots: Roots =
        Box::new(move |workspace| folders_for(&roots_storage, &roots_chats, workspace));
    Ok(Services {
        ops: FileOps::new(Guard::new([data.clone()]), store.clone(), TrashBin, roots),
        guard: Guard::new([data.clone()]),
        store,
        storage,
        chats,
        data,
    })
}

impl Services {
    fn folders(&self, workspace: &str) -> Vec<PathBuf> {
        folders_for(&self.storage, &self.chats, workspace)
    }
}

/// The folders a conversation may reach: a `chat:` folder, or its workspace's root. Nothing else.
fn folders_for(storage: &Mutex<Storage>, chats: &Path, workspace: &str) -> Vec<PathBuf> {
    if let Some(chat) = workspace.strip_prefix("chat:") {
        let Some(dir) = chat_dir(chats, chat) else {
            return Vec::new();
        };
        return if fs::create_dir_all(&dir).is_ok() {
            vec![dir]
        } else {
            Vec::new()
        };
    }
    match lock(storage).get_workspace(workspace) {
        Ok(Some(found)) => found
            .root_path
            .filter(|root| !root.is_empty())
            .map(|root| vec![PathBuf::from(root)])
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// A chat's folder: a plain id only.
pub(crate) fn chat_dir(chats: &Path, id: &str) -> Option<PathBuf> {
    let valid = (1..=128).contains(&id.len())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    valid.then(|| chats.join(id))
}

fn lock(value: &Mutex<Storage>) -> MutexGuard<'_, Storage> {
    value.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Checkpoint rows live in storage; the bytes they name live beside them.
#[derive(Clone)]
pub struct Checkpoints {
    storage: Arc<Mutex<Storage>>,
    blobs: PathBuf,
}

impl Checkpoints {
    fn blob(&self, hash: &str) -> PathBuf {
        self.blobs.join(hash.get(..2).unwrap_or(hash)).join(hash)
    }
}

impl CheckpointStore for Checkpoints {
    fn keep(&self, bytes: &[u8]) -> Result<String, StoreError> {
        let hash = content_hash(bytes);
        keep_blob(&self.blob(&hash), bytes).map_err(store_io)?;
        Ok(hash)
    }

    fn read(&self, hash: &str) -> Option<Vec<u8>> {
        if !is_hash(hash) {
            return None;
        }
        let bytes = fs::read(self.blob(hash)).ok()?;
        // A damaged blob is never written back over a user's file.
        (content_hash(&bytes) == hash).then_some(bytes)
    }

    fn add(&self, entry: &NewCheckpoint) -> Result<i64, StoreError> {
        let input = CheckpointInput {
            workspace_id: Some(entry.workspace_id.clone()),
            chat_id: entry.chat_id.clone(),
            path: entry.path.to_string_lossy().into_owned(),
            action: Some(action_name(entry.action).to_owned()),
            detail: entry.detail.clone(),
            before_hash: entry.before_hash.clone(),
            after_hash: entry.after_hash.clone(),
            created_at: now_ms(),
        };
        lock(&self.storage).add_checkpoint(&input).map_err(store_db)
    }

    fn get(&self, id: i64) -> Result<Option<Checkpoint>, StoreError> {
        let row = lock(&self.storage).get_checkpoint(id).map_err(store_db)?;
        Ok(row.map(from_row))
    }

    fn drop_checkpoint(&self, id: i64) -> Result<(), StoreError> {
        lock(&self.storage).drop_checkpoint(id).map_err(store_db)
    }
}

fn from_row(row: StoredCheckpoint) -> Checkpoint {
    Checkpoint {
        id: row.id,
        entry: NewCheckpoint {
            workspace_id: row.workspace_id,
            chat_id: row.chat_id,
            path: PathBuf::from(row.path),
            action: match row.action.as_str() {
                "move" => Action::Move,
                "delete" => Action::Delete,
                _ => Action::Write,
            },
            detail: row.detail,
            before_hash: row.before_hash,
            after_hash: row.after_hash,
        },
    }
}

fn action_name(action: Action) -> &'static str {
    match action {
        Action::Write => "write",
        Action::Move => "move",
        Action::Delete => "delete",
    }
}

fn is_hash(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn now_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_millis() as f64)
}

fn store_io(error: io::Error) -> StoreError {
    StoreError(error.to_string())
}

fn store_db(error: draggy_storage::StorageError) -> StoreError {
    StoreError(error.to_string())
}

/// Undo and delete go to the Recycle Bin, not gone, so a mistake stays recoverable.
pub struct TrashBin;

impl Recycler for TrashBin {
    fn recycle(&self, path: &Path) -> io::Result<()> {
        trash::delete(path).map_err(io::Error::other)
    }
}

pub fn register_all(registry: &mut Registry) {
    register!(registry, "fs:list" => fs_list);
    register!(registry, "fs:read" => fs_read);
    register!(registry, "fs:readLines" => fs_read_lines);
    register!(registry, "fs:reveal" => fs_reveal);
    register!(registry, "fs:write" => fs_write);
    register!(registry, "fs:saveCopy" => fs_save_copy);
    register!(registry, "fs:edit" => fs_edit);
    register!(registry, "fs:move" => fs_move);
    register!(registry, "fs:delete" => fs_delete);
    register!(registry, "fs:search" => fs_search);
    register!(registry, "fs:blockedAliases" => fs_blocked_aliases);
    register!(registry, "fs:blockedInCommand" => fs_blocked_in_command);
    register!(registry, "fs:ledOut" => fs_led_out);
    register!(registry, "create-file" => create_file_channel);
    register!(registry, "read-created-file" => read_created_file);
    register!(registry, "list-created-files" => list_created_files);
    register!(registry, "open-created-files" => open_created_files);
    register!(registry, "open-file" => open_file);
    register!(registry, "reveal-created-file" => reveal_created_file);
    register!(registry, "delete-created-file" => delete_created_file);
}

/// Runs blocking file work off the async runtime. Failures of the work itself are answers, not IPC errors.
async fn run<F>(app: &AppHandle, op: &'static str, work: F) -> Result<Value, IpcError>
where
    F: FnOnce(&Services) -> Value + Send + 'static,
{
    let answer = tauri::async_runtime::spawn_blocking(move || match services() {
        Ok(services) => work(services.as_ref()),
        Err(error) => fail(error),
    })
    .await
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    log_outcome(app, op, &answer);
    Ok(answer)
}

fn fail(error: String) -> Value {
    json!({ "success": false, "error": error })
}

fn answer(result: Result<Value, String>) -> Value {
    result.unwrap_or_else(fail)
}

/// One line per operation: the op and its outcome. Paths and text are never logged.
fn log_outcome(app: &AppHandle, op: &str, outcome: &Value) {
    let diag = &app.state::<AppState>().diag;
    if outcome.get("success") == Some(&Value::Bool(false)) {
        diag.warn(
            "files",
            "file op refused",
            Some(json!({ "op": op, "outcome": "refused" })),
        );
    } else {
        diag.info(
            "files",
            "file op done",
            Some(json!({ "op": op, "outcome": "ok" })),
        );
    }
}

/// Tells the canvas a file changed.
pub(crate) fn announce(app: &AppHandle, workspace: &str, outcome: &Value) {
    if let Some(payload) = changed_event(workspace, outcome) {
        crate::ipc::emit(app, "file-changed", payload);
    }
}

/// The `file-changed` payload for an operation's outcome, when it changed a file.
fn changed_event(workspace: &str, outcome: &Value) -> Option<Value> {
    if outcome.get("success") != Some(&Value::Bool(true)) {
        return None;
    }
    let path = outcome.get("path").and_then(Value::as_str)?;
    let mut payload = json!({ "workspaceId": workspace, "path": path });
    if let Some(from) = outcome.get("from").and_then(Value::as_str) {
        payload["from"] = json!(from);
    }
    Some(payload)
}

/// The renderer's `String(value || "")`: falsy becomes empty, anything else is its text.
fn arg_text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

fn opt_text(value: Option<&Value>) -> Option<String> {
    Some(arg_text(value)).filter(|text| !text.is_empty())
}

/// Edit count: a missing or non-numeric value means one, and 0 also means one.
fn count_arg(value: Option<&Value>) -> i64 {
    let number = match value {
        Some(Value::Number(n)) => n.as_f64(),
        Some(Value::String(s)) => s.trim().parse::<f64>().ok(),
        Some(Value::Bool(true)) => Some(1.0),
        _ => None,
    };
    match number.map(|n| n as i64) {
        Some(0) | None => 1,
        Some(n) => n,
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

pub(crate) fn is_executable(name: &str) -> bool {
    is_executable_name(name)
}

async fn fs_list(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let target = arg_text(args.get(1));
    let watch_app = app.clone();
    run(&app, "list", move |s| {
        if let Some(root) = s.folders(&workspace).first() {
            ensure_workspace_watcher(&watch_app, &workspace, root);
        }
        answer(list_now(s, &workspace, &target))
    })
    .await
}

/// Watchers of project roots by workspace id. Dropping one stops it.
fn watchers() -> &'static Mutex<HashMap<String, RecommendedWatcher>> {
    static WATCHERS: OnceLock<Mutex<HashMap<String, RecommendedWatcher>>> = OnceLock::new();
    WATCHERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Folders the watcher never reports: VCS, dependencies, build output and app data.
const SKIPPED_FOLDERS: &[&str] = &[".git", "node_modules", "dist", "dist-electron", ".draggy"];

fn ignored_change(rel: &str) -> bool {
    rel.ends_with(".swp")
        || rel.ends_with('~')
        || SKIPPED_FOLDERS.iter().any(|name| {
            rel == *name
                || rel.starts_with(&format!("{name}/"))
                || rel.contains(&format!("/{name}/"))
        })
}

/// A read is not a change: git status opening the folder would otherwise ask for the next status.
fn is_change(event: &notify::Event) -> bool {
    !event.kind.is_access()
}

#[cfg(test)]
mod watcher_tests {
    #[cfg(unix)]
    use super::{as_opened, watched_folder};
    use super::{ignored_change, is_change, watch};
    use std::sync::mpsc;
    use std::time::Duration;

    /// Writes the file `name` and returns the events before its own.
    fn until_marker(
        root: &std::path::Path,
        events: &mpsc::Receiver<notify::Event>,
        name: &str,
    ) -> Vec<notify::Event> {
        std::fs::write(root.join(name), "").unwrap();
        let mut seen = Vec::new();
        loop {
            let event = events
                .recv_timeout(Duration::from_secs(30))
                .expect("the marker write was never reported");
            if event.paths.iter().any(|path| path.ends_with(name)) {
                return seen;
            }
            seen.push(event);
        }
    }

    /// The changes a real watcher reports from `act` until the write of `end` in a fresh repository, as the handler names them.
    fn reported(act: impl FnOnce(&std::path::Path), end: &str) -> Vec<String> {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let git = |args: &[&str]| {
            let ok = std::process::Command::new("git")
                .args(args)
                .current_dir(root)
                .output()
                .unwrap();
            assert!(ok.status.success(), "git {args:?}");
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("readme.md"), "hello\n").unwrap();
        git(&["add", "."]);
        git(&[
            "-c",
            "user.email=t@t",
            "-c",
            "user.name=t",
            "commit",
            "-q",
            "-m",
            "first",
        ]);
        std::fs::write(root.join("new.txt"), "untracked\n").unwrap();
        let (sender, events) = mpsc::channel();
        let _watcher = watch(root, send_changes(sender)).unwrap();
        // FSEvents can deliver the setup writes late, so marker writes bound what `act` caused.
        until_marker(root, &events, "before");
        act(root);
        until_marker(root, &events, end)
            .into_iter()
            .flat_map(|event| event.paths)
            .filter(|path| !path.ends_with("before"))
            // FSEvents has no read events, so git status shows only under .git; setup writes can surface at any time.
            .filter(|path| {
                !cfg!(target_os = "macos")
                    || !(path.ends_with("readme.md") || path.ends_with("new.txt"))
            })
            .map(|path| {
                let rel = path.strip_prefix(root).unwrap_or(&path).to_string_lossy();
                rel.replace('\\', "/")
            })
            .filter(|rel| !ignored_change(rel))
            .collect()
    }

    fn send_changes(sender: mpsc::Sender<notify::Event>) -> impl notify::EventHandler {
        move |result: notify::Result<notify::Event>| {
            if let Ok(event) = result
                && is_change(&event)
            {
                let _ = sender.send(event);
            }
        }
    }

    /// A project with the folder `inside` and a link to a folder elsewhere, opened by its own path and through a link.
    #[cfg(unix)]
    #[test]
    fn a_project_is_watched_but_not_what_a_link_in_it_leads_to() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let (project, outside) = (dir.path().join("project"), dir.path().join("outside"));
        std::fs::create_dir_all(project.join("inside")).unwrap();
        std::fs::create_dir(&outside).unwrap();
        symlink(&outside, project.join("link")).unwrap();
        symlink(&project, dir.path().join("opened")).unwrap();
        for root in [&project, &dir.path().join("opened")] {
            let folder = watched_folder(root);
            let (sender, events) = mpsc::channel();
            let _watcher = watch(&folder, send_changes(sender)).unwrap();
            // Directly in the project too, which a watched link would leave out.
            until_marker(root, &events, "first");
            std::fs::write(outside.join("far"), "").unwrap();
            let seen = until_marker(&root.join("inside"), &events, "second");
            let paths: Vec<_> = seen.iter().flat_map(|event| &event.paths).collect();
            assert!(!paths.iter().any(|path| path.ends_with("far")), "{paths:?}");
            let place = |root: &std::path::Path| root.join("inside/second");
            assert_eq!(as_opened(&place(&folder), &folder, root), place(root));
            assert_eq!(as_opened(&folder, &folder, root), **root);
            std::fs::remove_file(project.join("first")).unwrap();
            std::fs::remove_file(project.join("inside/second")).unwrap();
        }
    }

    #[test]
    fn git_status_is_not_a_change_but_a_write_is() {
        let status = |root: &std::path::Path| {
            std::process::Command::new("git")
                .args(["status", "--porcelain=v2"])
                .current_dir(root)
                .output()
                .unwrap();
        };
        assert_eq!(reported(status, "after"), Vec::<String>::new());
        // Returning means the write of a file no setup step touched was reported, awaited by name since FSEvents may reorder.
        reported(|_| {}, "fresh.txt");
    }

    #[test]
    fn skips_only_whole_folder_names() {
        assert!(ignored_change(".git/index"));
        assert!(ignored_change("node_modules/a/b.js"));
        assert!(ignored_change("app/dist/main.js"));
        assert!(ignored_change("notes.md.swp"));
        assert!(!ignored_change(".gitignore"));
        assert!(!ignored_change(".github/workflows/ci.yml"));
        assert!(!ignored_change("distance.ts"));
    }
}

/// The folder to watch for the project `root`. On Linux one that is a link would not be watched itself, and macOS names
/// changes by their real path. Windows takes the link, and its real paths begin in a way nothing else here expects.
fn watched_folder(root: &Path) -> PathBuf {
    if cfg!(windows) {
        return root.to_path_buf();
    }
    root.canonicalize().unwrap_or_else(|_| root.to_path_buf())
}

/// The path of a change in `watched` below `root`, the path that the page knows the project by.
fn as_opened(changed: &Path, watched: &Path, root: &Path) -> PathBuf {
    changed.strip_prefix(watched).map_or_else(
        |_| changed.to_path_buf(),
        |below| root.components().chain(below.components()).collect(),
    )
}

/// Watches `folder` and what lies below it, but not where a link in it leads: that can be a whole disk. macOS and
/// Windows never follow one.
fn watch(folder: &Path, handler: impl notify::EventHandler) -> notify::Result<RecommendedWatcher> {
    let config = notify::Config::default().with_follow_symlinks(false);
    let mut watcher = RecommendedWatcher::new(handler, config)?;
    watcher.watch(folder, RecursiveMode::Recursive)?;
    Ok(watcher)
}

/// Starts the watcher for a workspace root unless one runs. Outside changes reach the canvas as `file-changed`,
/// coalesced over 150 ms.
pub(crate) fn ensure_workspace_watcher(app: &AppHandle, workspace: &str, root: &Path) {
    let mut map = watchers().lock().unwrap_or_else(PoisonError::into_inner);
    if map.contains_key(workspace) || !root.exists() {
        return;
    }
    // Latest generation per changed path, so a burst across several files reports every one of them.
    let pending: Arc<Mutex<(u64, HashMap<PathBuf, u64>)>> =
        Arc::new(Mutex::new((0, HashMap::new())));
    let (root_path, folder) = (root.to_path_buf(), watched_folder(root));
    let watched = folder.clone();
    let (handler_app, id) = (app.clone(), workspace.to_owned());
    let handler = move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else { return };
        if !is_change(&event) {
            return;
        }
        draggy_repomap::changed(&event.paths);
        for changed in event.paths {
            let changed = as_opened(&changed, &watched, &root_path);
            let rel = changed
                .strip_prefix(&root_path)
                .unwrap_or(&changed)
                .to_string_lossy()
                .replace('\\', "/");
            if ignored_change(&rel) {
                continue;
            }
            let generation = {
                let mut slot = pending.lock().unwrap_or_else(PoisonError::into_inner);
                slot.0 += 1;
                let generation = slot.0;
                slot.1.insert(changed.clone(), generation);
                generation
            };
            let (pending, app, id) = (Arc::clone(&pending), handler_app.clone(), id.clone());
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(150)).await;
                let latest = {
                    let mut slot = pending.lock().unwrap_or_else(PoisonError::into_inner);
                    let latest = slot.1.get(&changed) == Some(&generation);
                    if latest {
                        slot.1.remove(&changed);
                    }
                    latest
                };
                if latest {
                    let path = changed;
                    let payload = json!({ "workspaceId": id, "path": path_text(&path) });
                    crate::ipc::emit(&app, "file-changed", payload);
                }
            });
        }
    };
    match watch(&folder, handler) {
        Ok(watcher) => {
            map.insert(workspace.to_owned(), watcher);
        }
        Err(error) => app.state::<AppState>().diag.debug(
            "fs",
            &format!("could not watch workspace: {error}"),
            None,
        ),
    }
}

/// Stops a workspace's watcher before the workspace is deleted.
pub(crate) fn close_workspace_watcher(workspace: &str) {
    watchers()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(workspace);
}

fn list_now(s: &Services, workspace: &str, target: &str) -> Result<Value, String> {
    let listing = s.ops.list(workspace, target).map_err(|e| e.to_string())?;
    let entries: Vec<Value> = listing
        .entries
        .iter()
        .map(|e| {
            json!({
                "name": e.name,
                "path": path_text(&e.path),
                "isDirectory": e.is_directory,
                "size": e.size,
                "modified": e.modified_ms,
            })
        })
        .collect();
    Ok(json!({
        "success": true,
        "path": path_text(&listing.path),
        "entries": entries,
        "truncated": listing.truncated,
    }))
}

pub(crate) async fn fs_read(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let target = arg_text(args.get(1));
    run(&app, "read", move |s| {
        answer(read_now(s, &workspace, &target))
    })
    .await
}

fn read_now(s: &Services, workspace: &str, target: &str) -> Result<Value, String> {
    let opened = s.ops.read(workspace, target).map_err(|e| e.to_string())?;
    let path = path_text(&opened.path);
    let mut reply = match opened.kind {
        ContentKind::Text => json!({
            "success": true,
            "path": path,
            "text": opened.text,
            "bytes": opened.bytes,
        }),
        kind => json!({
            "success": true,
            "path": path,
            "isImage": kind == ContentKind::Image,
            "isMedia": kind == ContentKind::Media,
            "mime": opened.mime,
            "dataUrl": opened.data_url,
            "text": opened.text,
            "bytes": opened.bytes,
        }),
    };
    if !opened.utf8 {
        reply["notUtf8"] = Value::Bool(true);
    }
    Ok(reply)
}

/// Writes the text the editor shows to a file the user picks. The open file and its workspace play no part in it.
async fn fs_save_copy(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let name = safe_name(&arg_text(args.first()));
    let text = arg_text(args.get(1));
    let ext = Path::new(&name)
        .extension()
        .map(|ext| ext.to_string_lossy().into_owned())
        .unwrap_or_default();
    let picked = pick_save_path(&app, &name, &ext.to_uppercase(), &ext).await;
    run(&app, "save-copy", move |_| {
        answer(write_copy(picked.as_deref(), &text))
    })
    .await
}

/// The copy saved last, which lies where the user picked and may be shown in its folder like a created file.
static LAST_COPY: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Takes the picked path as it is: the dialog asked about replacing that file and no other.
fn write_copy(picked: Option<&Path>, text: &str) -> Result<Value, String> {
    let Some(path) = picked else {
        return Ok(json!({ "success": true, "saved": false }));
    };
    fs::write(path, text).map_err(|e| e.to_string())?;
    *LAST_COPY.lock().unwrap_or_else(PoisonError::into_inner) = Some(path.to_owned());
    Ok(json!({ "success": true, "saved": true, "file": path.to_string_lossy() }))
}

fn is_last_copy(raw: &str) -> bool {
    let last = LAST_COPY.lock().unwrap_or_else(PoisonError::into_inner);
    last.as_deref()
        .is_some_and(|path| path.to_string_lossy() == raw)
}

/// Args: workspace, path, the first line, and how many (all the rest when absent).
async fn fs_read_lines(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let target = arg_text(args.get(1));
    let start = args.get(2).and_then(Value::as_u64).unwrap_or(1);
    let count = args.get(3).and_then(Value::as_u64);
    run(&app, "read", move |s| {
        answer(read_lines_now(s, &workspace, &target, start, count))
    })
    .await
}

fn read_lines_now(
    s: &Services,
    workspace: &str,
    target: &str,
    start: u64,
    count: Option<u64>,
) -> Result<Value, String> {
    let (path, lines) = s
        .ops
        .read_lines(workspace, target, start, count)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "success": true,
        "path": path_text(&path),
        "text": lines.text,
        "first": lines.first,
        "last": lines.last,
        "more": lines.more,
    }))
}

async fn fs_reveal(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let target = arg_text(args.get(1));
    let opener_app = app.clone();
    run(&app, "reveal", move |s| {
        answer(reveal_now(&opener_app, s, &workspace, &target))
    })
    .await
}

fn reveal_now(
    app: &AppHandle,
    s: &Services,
    workspace: &str,
    target: &str,
) -> Result<Value, String> {
    let found = s.ops.locate(workspace, target).map_err(|e| e.to_string())?;
    app.opener()
        .reveal_item_in_dir(&found)
        .map_err(|e| e.to_string())?;
    Ok(json!({ "success": true }))
}

pub(crate) async fn fs_write(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let target = arg_text(args.get(1));
    let contents = arg_text(args.get(2));
    let chat = opt_text(args.get(3));
    let for_event = workspace.clone();
    let outcome = run(&app, "write", move |s| {
        answer(write_now(
            s,
            &workspace,
            &target,
            &contents,
            chat.as_deref(),
        ))
    })
    .await?;
    announce(&app, &for_event, &outcome);
    Ok(outcome)
}

fn write_now(
    s: &Services,
    workspace: &str,
    target: &str,
    contents: &str,
    chat: Option<&str>,
) -> Result<Value, String> {
    let written = s
        .ops
        .write(workspace, target, contents, chat)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "success": true,
        "path": path_text(&written.path),
        "checkpointId": written.checkpoint_id,
        "created": written.created,
        "bytes": written.bytes,
    }))
}

/// One conversation's files as the agent's file tools reach them under the core runtime: the answers, log lines and
/// change events of `fs:read`, `fs:write` and `fs:edit`, without the trip through the window.
pub(crate) struct ChatFiles {
    services: Result<Arc<Services>, String>,
    news: Box<dyn FileNews>,
    workspace: String,
    chat: String,
}

/// Where the file channels' log lines and events go: the app's, or a test's record of them.
pub(crate) trait FileNews: Send + Sync {
    fn logged(&self, op: &str, outcome: &Value);
    fn emit(&self, event: &str, payload: Value);
}

impl FileNews for AppHandle {
    fn logged(&self, op: &str, outcome: &Value) {
        log_outcome(self, op, outcome);
    }

    fn emit(&self, event: &str, payload: Value) {
        crate::ipc::emit(self, event, payload);
    }
}

/// Tells no one.
#[cfg(test)]
pub(crate) struct Quiet;

#[cfg(test)]
impl FileNews for Quiet {
    fn logged(&self, _: &str, _: &Value) {}
    fn emit(&self, _: &str, _: Value) {}
}

/// `value` with every path under one of `roots` written from {root}, with `/` between its parts. A root counts only
/// where a separator follows it or it is the whole string, so a longer folder name is left alone. On Windows the
/// app answers in the verbatim form (`\\?\C:\...`), which counts as the root too.
#[cfg(test)]
pub(crate) fn rooted(value: &Value, roots: &[PathBuf]) -> Value {
    match value {
        Value::String(text) => {
            let mut shown = text.clone();
            let plain = roots.iter().map(|root| root.display().to_string());
            let forms = plain.flat_map(|root| {
                let verbatim = cfg!(windows).then(|| format!(r"\\?\{root}"));
                verbatim.into_iter().chain([root])
            });
            for root in forms {
                for separator in ['/', '\\'] {
                    shown = shown.replace(&format!("{root}{separator}"), "{root}/");
                }
                if shown == root {
                    shown = "{root}".to_owned();
                }
            }
            if shown == *text {
                return value.clone();
            }
            Value::String(shown.replace('\\', "/"))
        }
        Value::Array(items) => Value::Array(items.iter().map(|item| rooted(item, roots)).collect()),
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(key, item)| (key.clone(), rooted(item, roots)))
                .collect(),
        ),
        other => other.clone(),
    }
}

impl ChatFiles {
    pub(crate) fn new(app: &AppHandle, workspace: &str, chat: &str) -> Self {
        Self {
            services: services(),
            news: Box::new(app.clone()),
            workspace: workspace.to_owned(),
            chat: chat.to_owned(),
        }
    }

    /// The folder the channels reach for their workspace, made when missing.
    pub(crate) fn folder(&self) -> Option<PathBuf> {
        let services = self.services.as_ref().ok()?;
        services.folders(&self.workspace).into_iter().next()
    }

    /// Over a data folder of its own, telling `news`.
    #[cfg(test)]
    pub(crate) fn at(data: &Path, workspace: &str, chat: &str, news: Box<dyn FileNews>) -> Self {
        Self {
            services: build(data.to_path_buf()).map(Arc::new),
            news,
            workspace: workspace.to_owned(),
            chat: chat.to_owned(),
        }
    }

    fn answer(
        &self,
        op: &'static str,
        work: impl FnOnce(&Services) -> Result<Value, String>,
    ) -> Value {
        let outcome = match &self.services {
            Ok(services) => answer(work(services)),
            Err(error) => fail(error.clone()),
        };
        self.news.logged(op, &outcome);
        if op != "read"
            && let Some(payload) = changed_event(&self.workspace, &outcome)
        {
            self.news.emit("file-changed", payload);
        }
        outcome
    }
}

impl draggy_agent_tools::FileChannels for ChatFiles {
    fn workspace(&self) -> &str {
        &self.workspace
    }

    fn read(&self, target: &str) -> Value {
        self.answer("read", |services| {
            read_now(services, &self.workspace, target)
        })
    }

    fn read_lines(&self, target: &str, start: u64, count: Option<u64>) -> Value {
        self.answer("read", |services| {
            read_lines_now(services, &self.workspace, target, start, count)
        })
    }

    fn write(&self, target: &str, contents: &str) -> Value {
        self.answer("write", |services| {
            write_now(
                services,
                &self.workspace,
                target,
                contents,
                Some(&self.chat),
            )
        })
    }

    fn edit(&self, target: &str, find: &str, replace: &str, expected: f64) -> Value {
        self.answer("edit", |services| {
            edit_now(
                services,
                &self.workspace,
                target,
                find,
                replace,
                count_arg(Some(&json!(expected))),
                Some(&self.chat),
            )
        })
    }
}

async fn fs_edit(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let target = arg_text(args.get(1));
    let find = arg_text(args.get(2));
    let replace = arg_text(args.get(3));
    let expected = count_arg(args.get(4));
    let chat = opt_text(args.get(5));
    let for_event = workspace.clone();
    let outcome = run(&app, "edit", move |s| {
        answer(edit_now(
            s,
            &workspace,
            &target,
            &find,
            &replace,
            expected,
            chat.as_deref(),
        ))
    })
    .await?;
    announce(&app, &for_event, &outcome);
    Ok(outcome)
}

fn edit_now(
    s: &Services,
    workspace: &str,
    target: &str,
    find: &str,
    replace: &str,
    wanted: i64,
    chat: Option<&str>,
) -> Result<Value, String> {
    let edited = s
        .ops
        .edit(workspace, target, find, replace, wanted, chat)
        .map_err(|error| error.to_string())?;
    Ok(json!({
        "success": true,
        "path": path_text(&edited.path),
        "checkpointId": edited.checkpoint_id,
        "replaced": edited.replaced,
        "before": edited.before,
        "after": edited.after,
        "bytes": edited.bytes,
    }))
}

/// Checkpoints the files an SSH run changed under the chat that ran it.
pub(crate) fn recorder(workspace: &str, chat_id: &str) -> crate::terminals::vm::Recorder {
    let (workspace, chat_id) = (workspace.to_owned(), chat_id.to_owned());
    Arc::new(
        move |path: &Path, before: Option<&[u8]>, after: Option<&[u8]>| {
            record_synced(&workspace, Some(&chat_id), path, before, after);
        },
    )
}

/// A file a sandbox run on another host changed and Draggy copied back, recorded as an edit so Undo and Rewind take
/// it back. A failure only loses the checkpoint; the file is already in place.
pub(crate) fn record_synced(
    workspace: &str,
    chat: Option<&str>,
    path: &Path,
    before: Option<&[u8]>,
    after: Option<&[u8]>,
) {
    let Ok(s) = services() else {
        return;
    };
    let keep = |bytes: Option<&[u8]>| bytes.map(|bytes| s.store.keep(bytes)).transpose();
    let (Ok(before_hash), Ok(after_hash)) = (keep(before), keep(after)) else {
        return;
    };
    let action = if after.is_some() {
        Action::Write
    } else {
        Action::Delete
    };
    let _ = s.store.add(&NewCheckpoint {
        workspace_id: workspace.to_owned(),
        chat_id: chat.map(str::to_owned),
        path: path.to_path_buf(),
        action,
        detail: None,
        before_hash,
        after_hash,
    });
}

async fn fs_move(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let from = arg_text(args.get(1));
    let to = arg_text(args.get(2));
    let chat = opt_text(args.get(3));
    let for_event = workspace.clone();
    let outcome = run(&app, "move", move |s| {
        answer(
            s.ops
                .move_path(&workspace, &from, &to, chat.as_deref())
                .map(|m| {
                    json!({
                        "success": true,
                        "path": path_text(&m.path),
                        "from": path_text(&m.from),
                        "checkpointId": m.checkpoint_id,
                    })
                })
                .map_err(|e| e.to_string()),
        )
    })
    .await?;
    announce(&app, &for_event, &outcome);
    Ok(outcome)
}

async fn fs_delete(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let target = arg_text(args.get(1));
    let chat = opt_text(args.get(2));
    let for_event = workspace.clone();
    let outcome = run(&app, "delete", move |s| {
        answer(
            s.ops
                .remove(&workspace, &target, chat.as_deref())
                .map(|r| {
                    json!({
                        "success": true,
                        "path": path_text(&r.path),
                        "checkpointId": r.checkpoint_id,
                    })
                })
                .map_err(|e| e.to_string()),
        )
    })
    .await?;
    announce(&app, &for_event, &outcome);
    Ok(outcome)
}

fn texts(list: Option<&Value>) -> Vec<String> {
    list.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|text| text.as_str().map(str::to_owned))
        .collect()
}

/// What the web loop's command names and takes away as the disk has it, as the Rust loop asks itself.
async fn fs_blocked_in_command(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let of = |key: &str| texts(args.first().and_then(|paths| paths.get(key)));
    let paths = CommandPaths {
        named: of("named"),
        removed: of("removed"),
        unanswered: false,
    };
    let blocked = texts(args.get(1));
    let root = args.get(2).and_then(Value::as_str).map(str::to_owned);
    let found = tauri::async_runtime::spawn_blocking(move || {
        on_disk_in_command(&paths, &blocked, root.as_deref())
    })
    .await
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(json!({ "named": found.named, "removed": found.removed, "unanswered": found.unanswered }))
}

/// Which "Never allow" paths the web loop's call reaches by another name, as the Rust loop asks itself.
async fn fs_blocked_aliases(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (paths, blocked) = (texts(args.first()), texts(args.get(1)));
    let root = args.get(2).and_then(Value::as_str).map(str::to_owned);
    let found = tauri::async_runtime::spawn_blocking(move || {
        blocked_aliases(&paths, &blocked, root.as_deref())
    })
    .await
    .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(json!(found))
}

/// Where the web loop's paths really are when a link takes them out of the "Always allow" paths.
async fn fs_led_out(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let (paths, allowed) = (texts(args.first()), texts(args.get(1)));
    let found = tauri::async_runtime::spawn_blocking(move || led_out(&paths, &allowed))
        .await
        .map_err(|error| IpcError::Failed(error.to_string()))?;
    Ok(json!(found))
}

async fn fs_search(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace = arg_text(args.first());
    let spec = args.get(1);
    let query = Query {
        name: arg_text(spec.and_then(|q| q.get("name"))),
        text: arg_text(spec.and_then(|q| q.get("text"))),
        limit: spec.and_then(|q| q.get("limit")).and_then(Value::as_f64),
    };
    run(&app, "search", move |s| {
        answer(
            s.ops
                .search(&workspace, &query)
                .map(|found| {
                    let hits: Vec<Value> = found
                        .hits
                        .iter()
                        .map(|hit| {
                            let mut item =
                                json!({ "path": path_text(&hit.path), "name": hit.name });
                            if let Some(line) = hit.line {
                                item["line"] = json!(line);
                            }
                            if let Some(text) = &hit.text {
                                item["text"] = json!(text);
                            }
                            item
                        })
                        .collect();
                    json!({ "success": true, "hits": hits, "truncated": found.truncated })
                })
                .map_err(|e| e.to_string()),
        )
    })
    .await
}

pub(crate) fn created_dir(data: &Path) -> PathBuf {
    data.join("created_files")
}

/// The path a created-files channel may touch: lexically resolved and strictly below the folder. None when refused.
pub(crate) fn created_file_path(data: &Path, raw: &str) -> Option<PathBuf> {
    if raw.is_empty() {
        return None;
    }
    let dir = lexical(&absolute(&created_dir(data)));
    let resolved = lexical(&absolute(Path::new(raw)));
    is_inside(&dir, &resolved).then_some(resolved)
}

/// A media file of a workspace under the rules of `fs:read`, or of the created files when there is no workspace.
pub(crate) fn media_file(workspace: Option<&str>, target: &str) -> Result<MediaFile, String> {
    let services = services()?;
    match workspace {
        Some(workspace) => services
            .ops
            .media(workspace, target)
            .map_err(|e| e.to_string()),
        None => created_media(&services.data, target),
    }
}

/// A created file by its full path or its bare name. A link in the folder that leads elsewhere is refused.
fn created_media(data: &Path, raw: &str) -> Result<MediaFile, String> {
    let outside = || "That file is outside the output folder.".to_owned();
    let mut parts = Path::new(raw).components();
    let bare = matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none();
    let asked = if bare {
        created_dir(data).join(raw).to_string_lossy().into_owned()
    } else {
        raw.to_owned()
    };
    let path = created_file_path(data, &asked).ok_or_else(outside)?;
    let real = fs::canonicalize(path).map_err(|e| e.to_string())?;
    let folder = fs::canonicalize(created_dir(data)).map_err(|e| e.to_string())?;
    if !is_inside(&folder, &real) {
        return Err(outside());
    }
    MediaFile::at(real).map_err(|e| e.to_string())
}

/// `path.resolve` for an absolute or cwd-relative path. An odd path resolves to something outside and is refused.
fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Drops `.` and folds `..` lexically, as `path.resolve` does, so `folder\..\x` cannot escape.
fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// True only for a path strictly below `dir`. Windows names are compared case-insensitively.
fn is_inside(dir: &Path, candidate: &Path) -> bool {
    let dir: Vec<Component> = dir.components().collect();
    let candidate: Vec<Component> = candidate.components().collect();
    candidate.len() > dir.len()
        && dir
            .iter()
            .zip(&candidate)
            .all(|(a, b)| a.as_os_str().eq_ignore_ascii_case(b.as_os_str()))
}

async fn create_file_channel(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let filename = arg_text(args.first());
    let content = arg_text(args.get(1));
    let chat = opt_text(args.get(2));
    if validate_generated_name(&filename).is_ok_and(|safe| is_pdf(&safe)) {
        return Ok(create_pdf(&app, filename, content, chat).await);
    }
    run(&app, "create-file", move |s| {
        answer(create_file(s, &filename, &content, chat.as_deref()))
    })
    .await
}

/// Writes a file the model made into the chat's folder, or the shared created-files folder.
fn create_file(
    s: &Services,
    filename: &str,
    content: &str,
    chat: Option<&str>,
) -> Result<Value, String> {
    let (safe, filepath) = file_target(s, filename, chat)?;
    write_generated_file(&filepath, content).map_err(|e| e.to_string())?;
    Ok(json!({ "success": true, "filepath": path_text(&filepath), "filename": safe }))
}

/// The name and full path a generated file goes to, with its folder made.
fn file_target(
    s: &Services,
    filename: &str,
    chat: Option<&str>,
) -> Result<(String, PathBuf), String> {
    let safe = validate_generated_name(filename)?;
    let dir = match chat {
        Some(id) => chat_dir(&s.chats, id).ok_or_else(|| "That chat has no folder.".to_owned())?,
        None => created_dir(&s.data),
    };
    fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let filepath = dir.join(&safe);
    Ok((safe, filepath))
}

/// A PDF is printed by WebView2, so the target is resolved first and the print window opens after.
async fn create_pdf(
    app: &AppHandle,
    filename: String,
    content: String,
    chat: Option<String>,
) -> Value {
    let target = tauri::async_runtime::spawn_blocking(move || {
        services().and_then(|s| file_target(s.as_ref(), &filename, chat.as_deref()))
    })
    .await;
    let outcome = match target {
        Ok(Ok((safe, filepath))) => match pdf_writer::write_pdf(app, &filepath, &content).await {
            Ok(()) => {
                json!({ "success": true, "filepath": path_text(&filepath), "filename": safe })
            }
            Err(error) => fail(error),
        },
        Ok(Err(error)) => fail(error),
        Err(error) => fail(error.to_string()),
    };
    log_outcome(app, "create-file", &outcome);
    outcome
}

async fn read_created_file(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let raw = arg_text(args.first());
    run(
        &app,
        "read-created-file",
        move |s| match created_file_path(&s.data, &raw) {
            Some(path) => answer(preview(&path)),
            None => outside(),
        },
    )
    .await
}

fn outside() -> Value {
    fail("That file is outside the output folder.".to_owned())
}

/// The first part of a file as text, and the whole of a Word file so the renderer can draw it.
fn preview(path: &Path) -> Result<Value, String> {
    let size = fs::metadata(path).map_err(|e| e.to_string())?.len();
    let buffer = fs::read(path).map_err(|e| e.to_string())?;
    let shown = &buffer[..buffer.len().min(PREVIEW_LIMIT)];
    let is_word = path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("docx"));
    let mut out = json!({
        "success": true,
        "text": String::from_utf8_lossy(shown),
        "truncated": size > PREVIEW_LIMIT as u64,
        // A NUL byte in the first kilobyte means this is not text to show.
        "binary": buffer[..buffer.len().min(1024)].contains(&0),
    });
    if is_word && size <= MAX_DOCX_BYTES {
        out["data"] = json!(STANDARD.encode(&buffer));
    }
    Ok(out)
}

async fn list_created_files(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    run(&app, "list-created-files", |s| {
        answer(list_created(&s.data))
    })
    .await
}

/// The folder on disk is the record of what the model made: a file deleted outside the app stops being listed.
fn list_created(data: &Path) -> Result<Value, String> {
    let dir = created_dir(data);
    if !dir.exists() {
        return Ok(json!({ "success": true, "files": [] }));
    }
    let mut files: Vec<(f64, Value)> = Vec::new();
    for entry in fs::read_dir(&dir).map_err(|e| e.to_string())? {
        let Ok(entry) = entry else { continue };
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let modified = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0.0, |d| d.as_millis() as f64);
        let extension = Path::new(&name)
            .extension()
            .map(|ext| ext.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        files.push((
            modified,
            json!({
                "name": name,
                "path": path_text(&entry.path()),
                "size": meta.len(),
                "modified": modified,
                "extension": extension,
            }),
        ));
    }
    files.sort_by(|a, b| b.0.total_cmp(&a.0));
    let files: Vec<Value> = files.into_iter().map(|(_, file)| file).collect();
    Ok(json!({ "success": true, "files": files }))
}

async fn open_created_files(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let opener_app = app.clone();
    run(&app, "open-created-files", move |s| {
        let dir = created_dir(&s.data);
        if let Err(error) = fs::create_dir_all(&dir) {
            return fail(error.to_string());
        }
        // Answers with the shell's error text, empty on success.
        let text = match opener_app.opener().open_path(path_text(&dir), None::<&str>) {
            Ok(()) => String::new(),
            Err(error) => error.to_string(),
        };
        Value::String(text)
    })
    .await
}

/// What a click on Open does with a path the checks let through.
#[derive(Debug, PartialEq, Eq)]
enum Opening {
    Open(PathBuf),
    Reveal(PathBuf),
}

/// Why Open did nothing. The renderer words each one with the file's name.
#[derive(Debug, PartialEq, Eq)]
enum Refused {
    Missing,
    Outside,
    NotFile,
}

impl Refused {
    fn code(&self) -> &'static str {
        match self {
            Refused::Missing => "missing",
            Refused::Outside => "refused",
            Refused::NotFile => "notFile",
        }
    }
}

/// The Open buttons. The project comes from the workspace's stored root, never from a path the page sends.
async fn open_file(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let raw = arg_text(args.first());
    let workspace = arg_text(args.get(1));
    let opener_app = app.clone();
    run(&app, "open-file", move |s| {
        let roots = if workspace.is_empty() {
            Vec::new()
        } else {
            s.folders(&workspace)
        };
        let launched = match opening(&s.data, &roots, &s.guard, &raw) {
            Ok(Opening::Reveal(path)) => {
                opener_app.opener().reveal_item_in_dir(&path).map(|()| true)
            }
            Ok(Opening::Open(path)) => opener_app
                .opener()
                .open_path(path_text(&path), None::<&str>)
                .map(|()| false),
            Err(refused) => return json!({ "success": false, "reason": refused.code() }),
        };
        match launched {
            Ok(revealed) => json!({ "success": true, "revealed": revealed }),
            Err(error) => {
                json!({ "success": false, "reason": "failed", "error": error.to_string() })
            }
        }
    })
    .await
}

/// A file Draggy made in its own folders, or one inside the chat's project. The check runs on the real path with
/// every link followed, and that same path is what opens. Folders and anything that runs code are only shown.
fn opening(data: &Path, roots: &[PathBuf], guard: &Guard, raw: &str) -> Result<Opening, Refused> {
    let raw = raw.trim();
    let real = made_by_draggy(data, raw).unwrap_or_else(|| in_project(roots, guard, raw))?;
    let meta = fs::metadata(&real).map_err(|_| Refused::Missing)?;
    if has_stream(&real) || !(meta.is_file() || meta.is_dir()) {
        return Err(Refused::NotFile);
    }
    let no_extension = real.extension().is_none();
    if meta.is_dir()
        || is_executable(&path_text(&real))
        || (no_extension && marked_executable(&meta))
    {
        return Ok(Opening::Reveal(real));
    }
    Ok(Opening::Open(real))
}

/// A path under the output folder or the chats folder, with credential names below it refused as in the project.
/// None when it names neither, so the project rule decides.
fn made_by_draggy(data: &Path, raw: &str) -> Option<Result<PathBuf, Refused>> {
    if raw.is_empty() {
        return None;
    }
    let asked = lexical(&absolute(Path::new(raw)));
    let dir = [created_dir(data), data.join("chats")]
        .into_iter()
        .find(|dir| names_inside(dir, &asked))?;
    let real = match fs::canonicalize(&asked) {
        Ok(real) => real,
        Err(_) => return Some(Err(Refused::Missing)),
    };
    let still_inside = fs::canonicalize(&dir).is_ok_and(|dir| {
        fs_guard::is_inside(&dir, &real)
            && !real
                .iter()
                .skip(dir.iter().count())
                .any(|part| fs_guard::is_denied_name(&part.to_string_lossy()))
    });
    Some(if still_inside {
        Ok(real)
    } else {
        Err(Refused::Outside)
    })
}

/// A file in the project, resolved by the file tools' guard. A path that does not even name the project is refused
/// before the disk is touched, so a share on another machine is never contacted.
fn in_project(roots: &[PathBuf], guard: &Guard, raw: &str) -> Result<PathBuf, Refused> {
    let named = roots.iter().find_map(|root| {
        let asked = lexical(&absolute(&root.join(raw)));
        names_inside(root, &asked).then_some((root, asked))
    });
    let Some((root, asked)) = named.filter(|_| !raw.is_empty()) else {
        return Err(Refused::Outside);
    };
    if !asked.exists() {
        return Err(Refused::Missing);
    }
    let options = ResolveOptions {
        must_exist: true,
        create_parents: false,
        op: "open",
    };
    guard
        .resolve_within(std::slice::from_ref(root), raw, options)
        .map_err(|_| Refused::Outside)
}

/// Whether `asked` lies below `dir` as written or below its real path. Only `dir` is looked up on disk.
fn names_inside(dir: &Path, asked: &Path) -> bool {
    is_inside(&lexical(&absolute(dir)), asked)
        || fs::canonicalize(dir).is_ok_and(|real| is_inside(&real, asked))
}

/// macOS runs a file with no extension in Terminal when it is marked executable. A named type opens by its type.
#[cfg(unix)]
fn marked_executable(meta: &fs::Metadata) -> bool {
    use std::os::unix::fs::PermissionsExt;
    meta.is_file() && meta.permissions().mode() & 0o111 != 0
}

#[cfg(not(unix))]
fn marked_executable(_meta: &fs::Metadata) -> bool {
    false
}

/// Windows reads `name:stream` as a hidden part of a file. Elsewhere a colon is an ordinary character.
#[cfg(windows)]
fn has_stream(path: &Path) -> bool {
    path.file_name()
        .is_some_and(|name| name.to_string_lossy().contains(':'))
}

#[cfg(not(windows))]
fn has_stream(_path: &Path) -> bool {
    false
}

async fn reveal_created_file(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let raw = arg_text(args.first());
    let opener_app = app.clone();
    run(&app, "reveal-created-file", move |s| {
        let saved = is_last_copy(&raw).then(|| PathBuf::from(&raw));
        let Some(path) = saved.or_else(|| created_file_path(&s.data, &raw)) else {
            return outside();
        };
        match opener_app.opener().reveal_item_in_dir(&path) {
            Ok(()) => json!({ "success": true }),
            Err(error) => fail(error.to_string()),
        }
    })
    .await
}

async fn delete_created_file(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let raw = arg_text(args.first());
    run(&app, "delete-created-file", move |s| {
        let Some(path) = created_file_path(&s.data, &raw) else {
            return outside();
        };
        // Into the recycle bin rather than gone, so a mis-click is recoverable.
        match TrashBin.recycle(&path) {
            Ok(()) => json!({ "success": true }),
            Err(error) => fail(error.to_string()),
        }
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_holds_the_text_as_it_is_under_the_name_the_user_picked() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("notes.md"), "mine").unwrap();
        let picked = dir.path().join("notes");
        let text = "data:text/plain;base64,eA==\r\né\n";
        let done = write_copy(Some(&picked), text).unwrap();
        let file = picked.to_string_lossy();
        assert_eq!(
            done,
            json!({ "success": true, "saved": true, "file": file })
        );
        assert_eq!(fs::read_to_string(&picked).unwrap(), text);
        // The user was not asked about this one.
        assert_eq!(
            fs::read_to_string(dir.path().join("notes.md")).unwrap(),
            "mine"
        );
        // Only what was just saved may be shown in its folder, never another path the page names.
        assert!(is_last_copy(&file));
        assert!(!is_last_copy(
            &dir.path().join("notes.md").to_string_lossy()
        ));
    }

    #[test]
    fn a_cancelled_copy_is_no_failure_and_a_refused_one_says_why() {
        let done = write_copy(None, "text").unwrap();
        assert_eq!(done, json!({ "success": true, "saved": false }));
        let dir = tempfile::tempdir().unwrap();
        assert!(write_copy(Some(&dir.path().join("gone/a.txt")), "text").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn only_paths_below_the_created_files_folder_open() {
        let data = PathBuf::from(r"C:\Users\x\AppData\Roaming\Draggy");
        let inside = r"C:\Users\x\AppData\Roaming\Draggy\created_files\a.txt";
        assert!(created_file_path(&data, inside).is_some());
        assert!(
            created_file_path(&data, r"C:\Users\x\AppData\Roaming\Draggy\created_files").is_none()
        );
        assert!(created_file_path(&data, r"C:\Users\x\Documents\a.txt").is_none());
        assert!(created_file_path(&data, "").is_none());
    }

    #[test]
    fn created_media_is_found_by_name_or_path_and_nowhere_else() {
        let dir = tempfile::tempdir().unwrap();
        let made = created_dir(dir.path());
        fs::create_dir_all(&made).unwrap();
        fs::write(made.join("song.mp3"), "sound").unwrap();
        fs::write(made.join("notes.txt"), "text").unwrap();
        fs::write(dir.path().join("secret.png"), "picture").unwrap();

        let found = created_media(dir.path(), "song.mp3").unwrap();
        assert_eq!((found.mime, found.bytes), ("audio/mpeg", 5));
        let by_path = made.join("song.mp3");
        assert!(created_media(dir.path(), &by_path.to_string_lossy()).is_ok());

        let outside = dir.path().join("secret.png");
        for refused in [
            "notes.txt",
            "gone.mp3",
            "../secret.png",
            &outside.to_string_lossy(),
        ] {
            assert!(created_media(dir.path(), refused).is_err(), "{refused}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_among_the_created_files_leads_nowhere_else() {
        let dir = tempfile::tempdir().unwrap();
        let made = created_dir(dir.path());
        fs::create_dir_all(&made).unwrap();
        fs::write(dir.path().join("secret.png"), "picture").unwrap();
        std::os::unix::fs::symlink(dir.path().join("secret.png"), made.join("a.png")).unwrap();
        assert!(created_media(dir.path(), "a.png").is_err());
    }

    #[test]
    fn traversal_out_of_the_folder_is_refused() {
        let data = PathBuf::from(r"C:\data");
        assert!(created_file_path(&data, r"C:\data\created_files\..\secret.txt").is_none());
    }

    #[cfg(windows)]
    #[test]
    fn folder_match_ignores_case_on_windows() {
        let dir = PathBuf::from(r"C:\data\created_files");
        assert!(is_inside(&dir, Path::new(r"c:\data\created_files\a.txt")));
    }

    #[cfg(windows)]
    #[test]
    fn lexical_folds_parent_and_current_steps() {
        assert_eq!(
            lexical(Path::new(r"C:\a\.\b\..\c.txt")),
            PathBuf::from(r"C:\a\c.txt")
        );
    }

    #[test]
    fn generated_names_with_a_drive_or_stream_are_refused() {
        assert_eq!(
            validate_generated_name(r"sub\notes.md").as_deref(),
            Ok("notes.md")
        );
        assert!(validate_generated_name("D:x.md").is_err());
        assert!(validate_generated_name(r"sub\C:x.md").is_err());
        assert!(validate_generated_name("notes.txt:hidden").is_err());
        assert!(validate_generated_name("..").is_err());
        assert!(validate_generated_name("run.ps1").is_err());
    }

    #[test]
    fn scripts_are_refused_by_extension() {
        assert!(is_executable("run.PS1"));
        assert!(is_executable("tool.exe"));
        assert!(!is_executable("notes.md"));
        assert!(is_executable("run.bat."));
        assert!(is_executable("run.cmd "));
        assert!(is_executable("run.bat::$DATA"));
        assert!(is_executable("help.chm"));
    }

    #[test]
    fn chat_folders_need_a_plain_id() {
        let chats = Path::new(r"C:\data\chats");
        assert!(chat_dir(chats, "abc_123-X").is_some());
        assert!(chat_dir(chats, "../x").is_none());
        assert!(chat_dir(chats, "").is_none());
    }

    #[test]
    fn count_arg_follows_electron_or() {
        assert_eq!(count_arg(None), 1);
        assert_eq!(count_arg(Some(&json!(0))), 1);
        assert_eq!(count_arg(Some(&json!("3"))), 3);
        assert_eq!(count_arg(Some(&json!("nope"))), 1);
    }

    #[test]
    fn an_edit_refuses_a_file_that_is_not_utf8_and_leaves_it_alone() {
        let dir = tempfile::tempdir().unwrap();
        let s = build(dir.path().to_path_buf()).unwrap();
        let folder = dir.path().join("chats").join("c1");
        fs::create_dir_all(&folder).unwrap();
        let original = b"x = 1\r\nname = Gr\xf6\xdfe\r\n";
        fs::write(folder.join("legacy.ini"), original).unwrap();

        let refused = edit_now(&s, "chat:c1", "legacy.ini", "x = 1", "x = 2", 1, None);
        assert!(refused.unwrap_err().contains("not UTF-8"));
        assert_eq!(fs::read(folder.join("legacy.ini")).unwrap(), original);

        fs::write(folder.join("plain.ini"), "x = 1\n").unwrap();
        edit_now(&s, "chat:c1", "plain.ini", "x = 1", "x = 2", 1, None).unwrap();
        assert_eq!(
            fs::read_to_string(folder.join("plain.ini")).unwrap(),
            "x = 2\n"
        );
    }

    /// Whoever has the file open keeps the whole old text, so a full disk or a crash can't cut it short.
    #[cfg(unix)]
    #[test]
    fn an_edit_never_writes_over_the_open_file_and_can_be_undone() {
        use std::io::Read;
        let dir = tempfile::tempdir().unwrap();
        let s = build(dir.path().to_path_buf()).unwrap();
        let folder = dir.path().join("chats").join("c1");
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("a.txt");
        fs::write(&file, "one two\n").unwrap();
        let mut open = fs::File::open(&file).unwrap();

        let answer = edit_now(&s, "chat:c1", "a.txt", "two", "three", 1, Some("c1")).unwrap();
        let mut old = String::new();
        open.read_to_string(&mut old).unwrap();
        assert_eq!(old, "one two\n");
        assert_eq!(fs::read_to_string(&file).unwrap(), "one three\n");
        let real = fs::canonicalize(&file).unwrap();
        let id = answer["checkpointId"].as_i64().unwrap();
        assert_eq!(
            answer,
            json!({ "success": true, "path": path_text(&real), "checkpointId": id, "replaced": 1,
                    "before": "one two\n", "after": "one three\n", "bytes": 10 })
        );
        s.ops.revert(id).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "one two\n");
    }

    #[test]
    fn checkpoint_blobs_round_trip_and_refuse_damage() {
        let dir = tempfile::tempdir().unwrap();
        let storage = Storage::open(dir.path()).unwrap();
        let store = Checkpoints {
            storage: Arc::new(Mutex::new(storage)),
            blobs: dir.path().join("checkpoints"),
        };
        let hash = store.keep(b"hello").unwrap();
        assert_eq!(store.read(&hash).as_deref(), Some(&b"hello"[..]));
        fs::write(store.blob(&hash), b"tampered").unwrap();
        assert!(store.read(&hash).is_none());
        assert!(store.read("../../etc").is_none());

        fs::write(store.blob(&hash), b"hel").unwrap();
        store.keep(b"hello").unwrap();
        assert_eq!(store.read(&hash).as_deref(), Some(&b"hello"[..]));
    }
}

/// The picture a project file holds, as a data URL, for an image request's starting image.
pub(crate) fn read_project_image(workspace: &str, target: &str) -> Result<String, String> {
    let s = services()?;
    let value = read_now(&s, workspace, target)?;
    match value.get("dataUrl").and_then(Value::as_str) {
        Some(url) if value["isImage"].as_bool() == Some(true) => Ok(url.to_owned()),
        _ => Err("That file is not an image".to_owned()),
    }
}

/// Where a project file lives: the workspace's first folder joined with a relative path. Refuses paths that leave it.
pub(crate) fn project_target(workspace: &str, target: &str) -> Result<PathBuf, String> {
    let s = services()?;
    if !stays_in_project(target) {
        return Err("The path is outside the project".to_owned());
    }
    let root = folders_for(&s.storage, &s.chats, workspace)
        .into_iter()
        .next()
        .ok_or_else(|| "The project folder is not available".to_owned())?;
    Ok(root.join(target))
}

/// Writes a generated picture, as a data URL, into a project file. Returns the path, checkpoint id and whether the file is new.
pub(crate) fn write_project_image(
    workspace: &str,
    target: &str,
    data_url: &str,
    chat: Option<&str>,
) -> Result<(PathBuf, i64, bool), String> {
    let s = services()?;
    s.ops
        .write(workspace, target, data_url, chat)
        .map(|written| (written.path, written.checkpoint_id, written.created))
        .map_err(|error| error.to_string())
}

/// Whether a project path is relative and never climbs out of its folder.
fn stays_in_project(target: &str) -> bool {
    Path::new(target)
        .components()
        .all(|part| matches!(part, Component::Normal(_) | Component::CurDir))
}

#[cfg(test)]
mod project_path_tests {
    use super::stays_in_project;

    #[test]
    fn project_paths_stay_inside_the_folder() {
        assert!(stays_in_project("art/cat.png"));
        assert!(stays_in_project("./cat.png"));
        assert!(!stays_in_project("../cat.png"));
        assert!(!stays_in_project("art/../../cat.png"));
        assert!(!stays_in_project("/etc/cat.png"));
    }
}

#[cfg(test)]
mod open_tests {
    use super::*;

    /// Draggy's data folder, a project and a folder elsewhere, side by side, with the guard the app builds.
    struct Disk {
        _tmp: tempfile::TempDir,
        data: PathBuf,
        project: PathBuf,
        elsewhere: PathBuf,
        guard: Guard,
    }

    impl Disk {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let base = linked_base(tmp.path());
            let [data, project, elsewhere] =
                ["Draggy", "project", "elsewhere"].map(|name| base.join(name));
            for dir in [&data, &project, &elsewhere] {
                fs::create_dir_all(dir).unwrap();
            }
            let guard = Guard::new([data.clone()]);
            Self {
                _tmp: tmp,
                data,
                project,
                elsewhere,
                guard,
            }
        }

        fn open(&self, raw: impl AsRef<Path>) -> Result<Opening, Refused> {
            let roots = std::slice::from_ref(&self.project);
            opening(
                &self.data,
                roots,
                &self.guard,
                &raw.as_ref().to_string_lossy(),
            )
        }

        fn open_without_project(&self, raw: impl AsRef<Path>) -> Result<Opening, Refused> {
            opening(
                &self.data,
                &[],
                &self.guard,
                &raw.as_ref().to_string_lossy(),
            )
        }
    }

    /// On Unix the folders sit behind a link, as macOS's `/var` is, so paths as written differ from real ones.
    #[cfg(unix)]
    fn linked_base(tmp: &Path) -> PathBuf {
        fs::create_dir(tmp.join("real")).unwrap();
        std::os::unix::fs::symlink(tmp.join("real"), tmp.join("link")).unwrap();
        tmp.join("link")
    }

    #[cfg(not(unix))]
    fn linked_base(tmp: &Path) -> PathBuf {
        tmp.to_path_buf()
    }

    fn write(path: &Path) -> PathBuf {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, "echo hi").unwrap();
        fs::canonicalize(path).unwrap()
    }

    #[test]
    fn a_project_file_opens_at_its_real_path() {
        let disk = Disk::new();
        let real = write(&disk.project.join("notes.txt"));
        assert_eq!(
            disk.open(disk.project.join("notes.txt")),
            Ok(Opening::Open(real.clone()))
        );
        assert_eq!(disk.open("notes.txt"), Ok(Opening::Open(real.clone())));
        assert_eq!(disk.open(&real), Ok(Opening::Open(real)));
    }

    #[test]
    fn a_path_out_of_the_project_is_refused() {
        let disk = Disk::new();
        let secret = write(&disk.elsewhere.join("secret.txt"));
        write(&disk.project.join("notes.txt"));
        assert_eq!(disk.open(&secret), Err(Refused::Outside));
        assert_eq!(disk.open("../elsewhere/secret.txt"), Err(Refused::Outside));
        assert_eq!(
            disk.open(disk.project.join("../elsewhere/secret.txt")),
            Err(Refused::Outside)
        );
        assert_eq!(
            disk.open_without_project(disk.project.join("notes.txt")),
            Err(Refused::Outside)
        );
        assert_eq!(disk.open(""), Err(Refused::Outside));
    }

    #[test]
    fn credentials_and_draggy_storage_in_the_project_are_refused() {
        let disk = Disk::new();
        write(&disk.project.join(".env"));
        write(&disk.project.join(".ssh/id_ed25519"));
        assert_eq!(disk.open(".env"), Err(Refused::Outside));
        assert_eq!(disk.open(".ssh/id_ed25519"), Err(Refused::Outside));
    }

    #[test]
    fn scripts_installers_and_launchers_are_revealed_wherever_they_are() {
        let disk = Disk::new();
        for name in [
            "run.sh",
            "run.bat",
            "RUN.CMD",
            "setup.exe",
            "setup.msi",
            "a.lnk",
            "a.url",
            "a.scf",
            "a.library-ms",
            "a.settingcontent-ms",
            "a.desktop",
            "a.command",
            "a.terminal",
            "a.AppImage",
            "a.deb",
            "a.py",
        ] {
            let in_project = write(&disk.project.join(name));
            assert_eq!(disk.open(name), Ok(Opening::Reveal(in_project)), "{name}");
            let made = write(&created_dir(&disk.data).join(name));
            assert_eq!(
                disk.open_without_project(&made),
                Ok(Opening::Reveal(made.clone())),
                "{name}"
            );
        }
    }

    #[test]
    fn folders_and_app_bundles_are_revealed_not_opened() {
        let disk = Disk::new();
        let bundle = disk.project.join("Thing.app");
        write(&bundle.join("Contents/MacOS/Thing"));
        assert_eq!(
            disk.open("Thing.app"),
            Ok(Opening::Reveal(fs::canonicalize(&bundle).unwrap()))
        );
        let folder = disk.project.join("docs");
        fs::create_dir_all(&folder).unwrap();
        assert_eq!(
            disk.open("docs"),
            Ok(Opening::Reveal(fs::canonicalize(&folder).unwrap()))
        );
    }

    #[test]
    fn files_draggy_made_open_as_before() {
        let disk = Disk::new();
        let made = write(&created_dir(&disk.data).join("report.docx"));
        assert_eq!(
            disk.open_without_project(&made),
            Ok(Opening::Open(made.clone()))
        );
        assert_eq!(disk.open(&made), Ok(Opening::Open(made)));
        let in_chat = write(&disk.data.join("chats/abc123/table.csv"));
        assert_eq!(
            disk.open_without_project(&in_chat),
            Ok(Opening::Open(in_chat))
        );
        let other = write(&disk.data.join("settings.json"));
        assert_eq!(disk.open_without_project(&other), Err(Refused::Outside));
        assert_eq!(disk.open(&other), Err(Refused::Outside));
    }

    #[test]
    fn credentials_in_draggys_folders_are_refused() {
        let disk = Disk::new();
        let env = write(&disk.data.join("chats/other/.env"));
        assert_eq!(disk.open(&env), Err(Refused::Outside));
        let key = write(&created_dir(&disk.data).join(".ssh/notes.txt"));
        assert_eq!(disk.open_without_project(&key), Err(Refused::Outside));
    }

    #[test]
    fn a_file_that_is_gone_says_so() {
        let disk = Disk::new();
        assert_eq!(disk.open("gone.txt"), Err(Refused::Missing));
        let gone = created_dir(&disk.data).join("gone.txt");
        assert_eq!(disk.open_without_project(gone), Err(Refused::Missing));
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_project_or_output_folder_are_refused() {
        use std::os::unix::fs::symlink;
        let disk = Disk::new();
        let secret = write(&disk.elsewhere.join("secret.txt"));
        symlink(&secret, disk.project.join("link.txt")).unwrap();
        symlink(&disk.elsewhere, disk.project.join("dir-link")).unwrap();
        symlink("/dev/null", disk.project.join("null.txt")).unwrap();
        fs::create_dir_all(created_dir(&disk.data)).unwrap();
        symlink(&secret, created_dir(&disk.data).join("made.txt")).unwrap();
        assert_eq!(disk.open("link.txt"), Err(Refused::Outside));
        assert_eq!(disk.open("dir-link/secret.txt"), Err(Refused::Outside));
        assert_eq!(disk.open("null.txt"), Err(Refused::Outside));
        let made = created_dir(&disk.data).join("made.txt");
        assert_eq!(disk.open_without_project(made), Err(Refused::Outside));
        let inside = write(&disk.project.join("real.txt"));
        symlink(&inside, disk.project.join("alias.txt")).unwrap();
        assert_eq!(disk.open("alias.txt"), Ok(Opening::Open(inside)));
    }

    #[cfg(unix)]
    #[test]
    fn a_file_marked_executable_or_a_special_file_is_never_opened() {
        use std::os::unix::fs::PermissionsExt;
        let disk = Disk::new();
        let tool = write(&disk.project.join("tool"));
        fs::set_permissions(&tool, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(disk.open("tool"), Ok(Opening::Reveal(tool)));
        let _socket =
            std::os::unix::net::UnixListener::bind(disk.project.join("pipe.txt")).unwrap();
        assert_eq!(disk.open("pipe.txt"), Err(Refused::NotFile));
    }

    #[cfg(unix)]
    #[test]
    fn a_document_marked_executable_opens_by_its_type() {
        use std::os::unix::fs::PermissionsExt;
        let disk = Disk::new();
        let report = write(&disk.project.join("report.pdf"));
        fs::set_permissions(&report, fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(disk.open("report.pdf"), Ok(Opening::Open(report)));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_through_proc_is_refused() {
        let disk = Disk::new();
        let real = write(&disk.project.join("notes.txt"));
        let through_proc = format!("/proc/self/root{}", real.display());
        assert_eq!(disk.open(through_proc), Err(Refused::Outside));
    }

    #[cfg(windows)]
    #[test]
    fn windows_path_tricks_never_launch() {
        let disk = Disk::new();
        let notes = write(&disk.project.join("notes.txt"));
        let script = write(&disk.project.join("run.bat"));
        write(&disk.elsewhere.join("secret.txt"));
        assert_eq!(
            disk.open(r"\\server\share\notes.txt"),
            Err(Refused::Outside)
        );
        assert_eq!(disk.open(r"C:notes.txt"), Err(Refused::Outside));
        let verbatim = format!(r"\\?\{}\..\elsewhere\secret.txt", disk.project.display());
        assert_eq!(disk.open(verbatim), Err(Refused::Outside));
        assert_eq!(disk.open("NOTES.TXT"), Ok(Opening::Open(notes.clone())));
        assert_eq!(disk.open("notes.txt. "), Ok(Opening::Open(notes)));
        assert_eq!(disk.open("run.bat."), Ok(Opening::Reveal(script.clone())));
        assert_eq!(disk.open("RUN.BAT"), Ok(Opening::Reveal(script)));
        fs::write(disk.project.join("notes.txt:hidden.bat"), "echo hi").unwrap();
        assert!(!matches!(
            disk.open("notes.txt:hidden.bat"),
            Ok(Opening::Open(_))
        ));
    }

    /// `X~1.BAT` can name `x.batfoo`; the long name is what opens, so the short one's type never decides.
    #[cfg(windows)]
    #[test]
    fn a_short_name_opens_as_its_long_name() {
        use std::os::windows::ffi::{OsStrExt, OsStringExt};
        use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
        let disk = Disk::new();
        let long = write(&disk.project.join("x.batfoo"));
        let wide: Vec<u16> = disk
            .project
            .join("x.batfoo")
            .as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect();
        let mut short = vec![0u16; 1024];
        // SAFETY: both buffers live for the call and `short` holds 1024 units.
        let len = unsafe { GetShortPathNameW(wide.as_ptr(), short.as_mut_ptr(), 1024) } as usize;
        let short = PathBuf::from(std::ffi::OsString::from_wide(&short[..len]));
        let Some(short_name) = short
            .file_name()
            .filter(|name| Some(*name) != long.file_name())
        else {
            eprintln!("8.3 names are off on this volume; nothing to check");
            return;
        };
        assert_eq!(
            disk.open(disk.project.join(short_name)),
            Ok(Opening::Open(long))
        );
        // Short folder names do not name the project as written, so the whole short path is refused.
        assert_eq!(disk.open(&short), Err(Refused::Outside));
    }
}

#[cfg(test)]
mod tool_files_tests {
    use draggy_agent::agent_loop::{IdSource, ToolContext};
    use draggy_agent::task_manager::CancelSignal;
    use draggy_agent_tools::files::FilesGroup;
    use draggy_agent_tools::workspace::strip_verbatim;
    use draggy_agent_tools::{FileChannels, TextLookup, ToolGroup, WorkspaceContext};

    use super::*;

    struct Ids(usize);

    impl IdSource for Ids {
        fn next_id(&mut self) -> String {
            self.0 += 1;
            format!("id-{}", self.0)
        }
    }

    struct Keys;

    impl TextLookup for Keys {
        fn text(&self, key: &str) -> String {
            key.to_owned()
        }
    }

    const KEPT: [&str; 12] = [
        "type",
        "content",
        "isComplete",
        "filename",
        "filepath",
        "lines",
        "fileContent",
        "change",
        "checkpointId",
        "before",
        "after",
        "reason",
    ];

    /// What `file` in a case puts at `path` before the call.
    fn place(path: &Path, file: &Value) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        if let Some(text) = file.as_str() {
            fs::write(path, text).unwrap();
        } else if let Some(encoded) = file["base64"].as_str() {
            fs::write(path, STANDARD.decode(encoded).unwrap()).unwrap();
        } else if file["folder"] == true {
            fs::create_dir_all(path).unwrap();
        } else if let Some(piece) = file["repeat"].as_str() {
            let times = file["times"].as_u64().unwrap() as usize;
            fs::write(path, piece.repeat(times)).unwrap();
        }
    }

    /// A data folder with chat c1's folder in it, and `file` at `path` there. Returns the data folder and the chat's.
    fn chat_folder(path: &str, file: &Value) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = chat_dir(&dir.path().join("chats"), "c1").unwrap();
        fs::create_dir_all(&root).unwrap();
        let root = strip_verbatim(fs::canonicalize(&root).unwrap());
        if !path.is_empty() {
            place(&root.join(path), file);
        }
        (dir, root)
    }

    /// `shared/fixtures/tools/file-steps.json` end to end: the file on disk, the main process's answer to the tool,
    /// the file after it, and the step and text the tool makes of that answer.
    #[test]
    fn the_file_tools_answer_and_show_as_under_the_web_loop() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/file-steps.json"
        ))
        .unwrap();
        let runtime = tauri::async_runtime::handle().inner().clone();
        let mut wanted = Vec::new();
        let mut got = Vec::new();
        for case in fixture["cases"].as_array().unwrap() {
            let input = &case["input"];
            // A reply the main process never gives, or one that needs a language server, is for the runtimes alone.
            if input["fromApp"] == false || !input["diagnostics"].is_null() {
                continue;
            }
            let args = &input["args"];
            let request = &case["expected"]["request"];
            let path = request["path"].as_str().unwrap();
            let text = |key: &str| request[key].as_str().unwrap_or_default().to_owned();
            let tool = input["tool"].as_str().unwrap();
            let (asked, asked_root) = chat_folder(path, &input["file"]);
            let files = ChatFiles::at(asked.path(), "chat:c1", "c1", Box::new(Quiet));
            let reply = match tool {
                "read_file" if request.get("start").is_some() => files.read_lines(
                    path,
                    request["start"].as_u64().unwrap(),
                    request["count"].as_u64(),
                ),
                "read_file" => files.read(path),
                "write_file" => files.write(path, &text("contents")),
                _ => files.edit(
                    path,
                    &text("find"),
                    &text("replace"),
                    request["expected"].as_f64().unwrap(),
                ),
            };
            let reply = rooted(&reply, &[asked_root]);
            // The same call through the tool, on a fresh copy of the folder.
            let (dir, root) = chat_folder(path, &input["file"]);
            let mut group = FilesGroup::new(WorkspaceContext::new(root.clone(), runtime.clone()))
                .with_channels(Box::new(ChatFiles::at(
                    dir.path(),
                    "chat:c1",
                    "c1",
                    Box::new(Quiet),
                )));
            let mut steps = Vec::new();
            let mut ids = Ids(0);
            let cancel = CancelSignal::new();
            let mut ctx = ToolContext {
                steps: &mut steps,
                ids: &mut ids,
                cancel: &cancel,
                plan: None,
                images: Vec::new(),
                show: None,
            };
            let said = group.run_outcome(tool, args, &mut ctx, &Keys).text;
            let disk = (tool != "read_file")
                .then(|| fs::read(root.join(path)).ok())
                .flatten()
                .map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
            let shown: Vec<Value> = steps
                .iter()
                .map(|step| {
                    let all = serde_json::to_value(step).unwrap();
                    Value::Object(
                        KEPT.iter()
                            .filter_map(|key| Some(((*key).to_owned(), all.get(*key)?.clone())))
                            .collect(),
                    )
                })
                .collect();
            got.push(json!({
                "reply": reply,
                "disk": disk,
                "steps": rooted(&json!(shown), std::slice::from_ref(&root)),
                "text": rooted(&json!(said), &[root]),
            }));
            wanted.push(json!({
                "reply": input["reply"],
                "disk": input["disk"],
                "steps": case["expected"]["steps"],
                "text": case["expected"]["text"],
            }));
        }
        assert!(
            got == wanted,
            "the fixture's cases came out as {}",
            serde_json::to_string(&got).unwrap()
        );
    }
}
