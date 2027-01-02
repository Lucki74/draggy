//! Sessions kept for `session/load`, in `<data>/acp-sessions`: the app's chat format, in a database of their own so they
//! never mix with the app's chats.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use draggy_agent::compaction::CompactionState;
use draggy_agent::permissions::PermissionMode;
use draggy_agent::task_manager::Message;
use draggy_storage::{Chat, Storage};
use serde_json::{Value, json};

use crate::{mode_id, mode_of};

pub const FOLDER: &str = "acp-sessions";
/// Characters of the first prompt that title a saved session.
const TITLE: usize = 80;

/// One session as it is saved.
pub struct Saved {
    pub id: String,
    pub cwd: PathBuf,
    pub provider: String,
    pub model: String,
    pub mode: PermissionMode,
    pub history: Vec<Message>,
    pub compaction: Option<CompactionState>,
}

/// The database, opened on the first save or load that finds it, and shared by every session of this process.
pub struct Store {
    folder: Option<PathBuf>,
    open: Mutex<Option<Storage>>,
}

impl Store {
    /// The store under the app's data folder, if there is one. Nothing is read or made yet.
    pub fn new(data: Option<&Path>) -> Self {
        Self {
            folder: data.map(|data| data.join(FOLDER)),
            open: Mutex::new(None),
        }
    }

    pub fn save_with(&self, snapshot: impl FnOnce() -> Option<Saved>) -> Result<(), String> {
        self.with(true, |storage| {
            let Some(saved) = snapshot() else {
                return Ok(());
            };
            let chat = chat_from_saved(&saved)?;
            storage
                .save_chat(&chat)
                .map_err(|error| error.to_string())?;
            Ok(())
        })
        .map(drop)
    }

    /// The saved session, or None when it was never saved here.
    pub fn load(&self, id: &str) -> Result<Option<Saved>, String> {
        let Some(chat) = self
            .with(false, |storage| {
                storage.load_chat(id).map_err(|error| error.to_string())
            })?
            .flatten()
        else {
            return Ok(None);
        };
        let generation = chat.generation.unwrap_or(Value::Null);
        let text = |key: &str| generation[key].as_str().unwrap_or_default().to_owned();
        let history = serde_json::to_value(chat.messages.unwrap_or_default())
            .and_then(serde_json::from_value)
            .map_err(|error| error.to_string())?;
        Ok(Some(Saved {
            id: id.to_owned(),
            cwd: PathBuf::from(text("cwd")),
            provider: text("provider"),
            model: text("model"),
            mode: mode_of(&text("mode")).unwrap_or(PermissionMode::Ask),
            history,
            // Notes that cannot be read are written again when they are next needed.
            compaction: chat
                .compaction
                .and_then(|notes| serde_json::from_value(notes).ok()),
        }))
    }

    /// Runs `action` on the database. Without `create`, a store that does not exist yet is left unmade: `Ok(None)`.
    fn with<T>(
        &self,
        create: bool,
        action: impl FnOnce(&Storage) -> Result<T, String>,
    ) -> Result<Option<T>, String> {
        let Some(folder) = &self.folder else {
            return Err("The app's data folder was not found.".to_owned());
        };
        let mut open = self.open.lock().unwrap_or_else(PoisonError::into_inner);
        if open.is_none() {
            if !create && !folder.join("draggy.db").is_file() {
                return Ok(None);
            }
            *open = Some(Storage::open(folder).map_err(|error| error.to_string())?);
        }
        let storage = open.as_ref().ok_or("The session store did not open.")?;
        action(storage).map(Some)
    }
}

fn chat_from_saved(saved: &Saved) -> Result<Chat, String> {
    let title: String = saved
        .history
        .first()
        .map(|first| first.content.lines().next().unwrap_or_default())
        .unwrap_or_default()
        .chars()
        .take(TITLE)
        .collect();
    serde_json::from_value(json!({
        "id": saved.id,
        "title": title,
        "generation": {
            "provider": saved.provider,
            "model": saved.model,
            "mode": mode_id(saved.mode),
            "cwd": saved.cwd.to_string_lossy(),
        },
        "messages": saved.history,
        "compaction": saved.compaction,
    }))
    .map_err(|error| error.to_string())
}
