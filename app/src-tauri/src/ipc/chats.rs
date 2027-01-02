//! Field-level chat writes: the fields the user sets, a new or forked chat, one message, and the queues of
//! messages waiting behind a turn, and the files of messages not sent yet. None of them rewrites a whole chat, so they cannot undo a turn's save.

use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent::task_manager::ChatSession;
use draggy_agent::turn_history::fork_at;
use draggy_storage::{
    Chat, ChatMetaPatch, DraftFile, Message, Storage, StorageError, StoredQueueItem,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::AppHandle;

use super::agent_tasks::{chat_owner, core_chats, unless_held};
use super::storage::{blocking, closed, js_string, refused, with_storage};
use super::{IpcError, Registry};

pub fn register_all(registry: &mut Registry) {
    register!(registry, "chats:patch-meta" => chats_patch_meta);
    register!(registry, "chats:create" => chats_create);
    register!(registry, "chats:fork" => chats_fork);
    register!(registry, "chats:append-message" => chats_append_message);
    register!(registry, "chats:dismiss-notice" => chats_dismiss_notice);
    register!(registry, "chats:queues-load" => chats_queues_load);
    register!(registry, "chats:queues-import" => chats_queues_import);
    register!(registry, "chats:draft-files-load" => chats_draft_files_load);
    register!(registry, "chats:draft-files-save" => chats_draft_files_save);
}

/// Reads one argument as `T`, or answers the refusal the renderer sees.
fn parse<T: for<'de> Deserialize<'de>>(args: &[Value], index: usize) -> Result<T, Value> {
    serde_json::from_value(args.get(index).cloned().unwrap_or(Value::Null))
        .map_err(|error| refused(&error.to_string()))
}

fn now_millis() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |elapsed| elapsed.as_millis() as f64)
}

async fn chats_patch_meta(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let id = js_string(args.first());
    let patch: ChatMetaPatch = match parse(&args, 1) {
        Ok(patch) => patch,
        Err(answer) => return Ok(answer),
    };
    // Under the "core" runtime Rust holds the chat, so its copy changes with the stored one.
    let core = chat_owner(&app);
    with_storage(&app, "chats", closed(), move |storage| {
        let updated = match core {
            Some(turns) => turns.patch_meta(&id, &patch)?,
            None => storage.patch_chat_meta(&id, &patch)?,
        };
        Ok(json!({ "success": true, "updated": updated }))
    })
    .await
}

async fn chats_create(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let chat: Chat = match parse(&args, 0) {
        Ok(chat) => chat,
        Err(answer) => return Ok(answer),
    };
    let owner = chat_owner(&app);
    with_storage(&app, "chats", closed(), move |storage| {
        let id = chat.id.clone().unwrap_or_default();
        unless_held(owner.as_deref(), &id, || {
            let created = storage.create_chat_if_missing(&chat)?;
            Ok(json!({ "success": true, "created": created }))
        })
    })
    .await
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ForkRequest {
    chat_id: String,
    #[serde(default)]
    index: Option<usize>,
    #[serde(default)]
    message_id: Option<String>,
    new_id: String,
    title: String,
}

async fn chats_fork(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request: ForkRequest = match parse(&args, 0) {
        Ok(request) => request,
        Err(answer) => return Ok(answer),
    };
    let owner = chat_owner(&app);
    with_storage(&app, "chats", closed(), move |storage| {
        let new_id = request.new_id.clone();
        unless_held(owner.as_deref(), &new_id, || fork_stored(storage, &request))
    })
    .await
}

/// Forks the stored chat into a new one, refused when there is nothing to fork or the new id is taken.
fn fork_stored(storage: &Storage, request: &ForkRequest) -> Result<Value, StorageError> {
    let Some(source) = storage.load_chat(&request.chat_id)? else {
        return Ok(refused("That chat is not stored."));
    };
    let mut next_id = super::api_server::new_id;
    let forked = match fork_chat(&source, request, now_millis(), &mut next_id) {
        Ok(Some(forked)) => forked,
        Ok(None) => return Ok(refused("Nothing would be left to fork at that message.")),
        Err(error) => return Ok(refused(&error.to_string())),
    };
    let (chat, draft) = forked;
    if !storage.create_chat_if_missing(&chat)? {
        return Ok(refused("A chat with that id already exists."));
    }
    Ok(json!({ "success": true, "chat": chat, "draft": draft }))
}

/// The stored chat forked the way the window's `forkAt` forks it, read back as a chat to store.
fn fork_chat(
    source: &Chat,
    request: &ForkRequest,
    now: f64,
    new_id: &mut dyn FnMut() -> String,
) -> Result<Option<(Chat, Option<String>)>, serde_json::Error> {
    let session: ChatSession = serde_json::from_value(serde_json::to_value(source)?)?;
    let index = match (&request.message_id, request.index) {
        (Some(message_id), _) => match session
            .messages
            .iter()
            .position(|message| message.id == *message_id)
        {
            Some(found) => found,
            None => return Ok(None),
        },
        (None, Some(index)) => index,
        (None, None) => return Ok(None),
    };
    let Some(fork) = fork_at(
        &session,
        index,
        &request.new_id,
        &request.title,
        now,
        new_id,
    ) else {
        return Ok(None);
    };
    let chat: Chat = serde_json::from_value(serde_json::to_value(fork.session)?)?;
    Ok(Some((chat, fork.draft)))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppendRequest {
    chat_id: String,
    /// Given when the chat may not be stored yet: it is created in this workspace first.
    #[serde(default)]
    workspace_id: Option<String>,
    #[serde(default)]
    title: Option<String>,
    message: Message,
}

async fn chats_append_message(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request: AppendRequest = match parse(&args, 0) {
        Ok(request) => request,
        Err(answer) => return Ok(answer),
    };
    let owner = chat_owner(&app);
    with_storage(&app, "chats", closed(), move |storage| {
        let chat_id = request.chat_id.clone();
        unless_held(owner.as_deref(), &chat_id, || {
            append_stored(storage, request)
        })
    })
    .await
}

fn append_stored(storage: &Storage, request: AppendRequest) -> Result<Value, StorageError> {
    let now = now_millis();
    if let Some(workspace_id) = request.workspace_id {
        let chat = Chat {
            id: Some(request.chat_id.clone()),
            title: request.title.unwrap_or_default(),
            updated_at: now,
            workspace_id,
            messages: Some(Vec::new()),
            ..Chat::default()
        };
        storage.create_chat_if_missing(&chat)?;
    }
    let appended = storage.append_message(&request.chat_id, &request.message, now)?;
    Ok(json!({ "success": true, "appended": appended }))
}

async fn chats_dismiss_notice(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let chat_id = js_string(args.first());
    let message_id = js_string(args.get(1));
    let owner = chat_owner(&app);
    with_storage(&app, "chats", closed(), move |storage| {
        unless_held(owner.as_deref(), &chat_id, || {
            let removed = storage.delete_notice_message(&chat_id, &message_id)?;
            Ok(json!({ "success": true, "removed": removed }))
        })
    })
    .await
}

async fn chats_queues_load(app: AppHandle, _args: Vec<Value>) -> Result<Value, IpcError> {
    let empty = json!({ "success": true, "queues": {} });
    with_storage(&app, "chats", empty, |storage| {
        Ok(json!({ "success": true, "queues": storage.load_queues()? }))
    })
    .await
}

async fn chats_draft_files_load(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let draft = js_string(args.first());
    with_storage(&app, "chats", closed(), move |storage| {
        let kept = storage.load_draft_files(&draft)?;
        Ok(json!({ "success": true, "files": kept.files, "gone": kept.gone }))
    })
    .await
}

/// Answers the hash of each file, or `unknown` when one came without its content and that is not stored any more.
async fn chats_draft_files_save(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let draft = js_string(args.first());
    let files: Vec<DraftFile> = match parse(&args, 1) {
        Ok(files) => files,
        Err(answer) => return Ok(answer),
    };
    with_storage(&app, "chats", closed(), move |storage| {
        Ok(match storage.save_draft_files(&draft, &files)? {
            Some(hashes) => json!({ "success": true, "hashes": hashes }),
            None => json!({ "success": false, "unknown": true }),
        })
    })
    .await
}

async fn chats_queues_import(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let queues: BTreeMap<String, Vec<StoredQueueItem>> = match parse(&args, 0) {
        Ok(queues) => queues,
        Err(answer) => return Ok(answer),
    };
    // Only the core runtime imports queues, so starting the owner here keeps "web" without it. The import goes
    // through the owner, which then holds what it took whenever it lands.
    let imported = blocking(move || core_chats(&app).turns.import_queues(&queues)).await?;
    Ok(match imported {
        Ok(imported) => json!({ "success": true, "imported": imported }),
        Err(StorageError::Closed) => closed(),
        Err(error) => refused(&error.to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(index: usize) -> ForkRequest {
        ForkRequest {
            chat_id: "c".into(),
            index: Some(index),
            message_id: None,
            new_id: "fork".into(),
            title: "Fork".into(),
        }
    }

    fn source() -> Chat {
        serde_json::from_value(json!({
            "id": "c",
            "title": "Source",
            "workspaceId": "w",
            "pinned": true,
            "generation": {"model": "m"},
            "messages": [
                {"id": "m1", "role": "user", "content": "first"},
                {"id": "m2", "role": "assistant", "content": "reply", "provider_state": {"thread": "t"}},
                {"id": "m3", "role": "user", "content": "second"},
            ],
        }))
        .expect("chat")
    }

    #[test]
    fn a_fork_from_a_user_message_ends_before_it_and_hands_back_its_wording() {
        let mut count = 0;
        let mut next_id = || {
            count += 1;
            format!("copy-{count}")
        };
        let (chat, draft) = fork_chat(&source(), &request(2), 5.0, &mut next_id)
            .expect("forks")
            .expect("something is left");
        assert_eq!(draft.as_deref(), Some("second"));
        assert_eq!(chat.id.as_deref(), Some("fork"));
        assert_eq!(chat.title, "Fork");
        assert_eq!(chat.workspace_id, "w");
        assert_eq!(chat.generation, Some(json!({"model": "m"})));
        assert!(!chat.pinned);
        let messages = chat.messages.unwrap_or_default();
        let ids: Vec<&str> = messages.iter().map(|message| message.id.as_str()).collect();
        assert_eq!(ids, ["copy-1", "copy-2"]);
        assert!(!messages[1].fields.contains_key("provider_state"));
    }

    #[test]
    fn a_fork_with_nothing_left_is_refused() {
        let mut next_id = String::new;
        assert!(
            fork_chat(&source(), &request(0), 5.0, &mut next_id)
                .expect("reads")
                .is_none()
        );
        assert!(
            fork_chat(&source(), &request(9), 5.0, &mut next_id)
                .expect("reads")
                .is_none()
        );
    }

    #[test]
    fn a_fork_by_message_id_finds_its_position_in_the_stored_chat() {
        let mut count = 0;
        let mut next_id = || {
            count += 1;
            format!("copy-{count}")
        };
        let by_id = ForkRequest {
            chat_id: "c".into(),
            index: Some(0),
            message_id: Some("m3".into()),
            new_id: "fork-id".into(),
            title: "Fork by id".into(),
        };
        let (chat, draft) = fork_chat(&source(), &by_id, 5.0, &mut next_id)
            .expect("forks")
            .expect("found m3");
        assert_eq!(draft.as_deref(), Some("second"));
        assert_eq!(chat.messages.unwrap_or_default().len(), 2);

        let missing = ForkRequest {
            message_id: Some("missing".into()),
            ..by_id
        };
        assert!(
            fork_chat(&source(), &missing, 5.0, &mut next_id)
                .expect("reads")
                .is_none()
        );
    }
}
