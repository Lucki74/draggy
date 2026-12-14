//! The Memory tab's writes. They go through the serializer `save_memory` uses, so an edit in the tab and a save by a
//! running turn never lose each other.

use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent::auto_memory::{MemoryScope, USER_MEMORY_DB_KEY, project_memory_db_key};
use draggy_agent_tools::memory::{MemoryWrite, MemoryWritten, StorageMemoryStore, write_memories};
use serde::Deserialize;
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::agent::{payload, refused};
use super::storage::blocking;
use super::{IpcError, Registry};
use crate::AppState;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "memory:change" => change);
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChangePayload {
    scope: MemoryScope,
    workspace_id: Option<String>,
    write: MemoryWrite,
}

/// Changes one scope, or carries build 19's notes into a scope with none. Answers with the list the scope now holds.
async fn change(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request: ChangePayload = match payload(args) {
        Ok(request) => request,
        Err(error) => return Ok(refused(error)),
    };
    let key = match (request.scope, request.workspace_id.as_deref()) {
        (MemoryScope::User, _) => USER_MEMORY_DB_KEY.to_owned(),
        (MemoryScope::Project, Some(workspace)) if !workspace.is_empty() => {
            project_memory_db_key(workspace)
        }
        (MemoryScope::Project, _) => {
            return Ok(refused("Project memories need a project.".to_owned()));
        }
    };
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return Ok(refused("The memory store is not open.".to_owned()));
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        });
    let store = StorageMemoryStore(storage);
    let written =
        blocking(move || write_memories(&store, &key, request.scope, &request.write, now)).await?;
    Ok(answer(written))
}

fn answer(written: MemoryWritten) -> Value {
    match written {
        MemoryWritten::Saved(memories) | MemoryWritten::Unchanged(memories) => {
            json!({ "success": true, "memories": memories })
        }
        MemoryWritten::Refused(refusal, memories) => {
            json!({ "success": false, "refusal": refusal, "memories": memories })
        }
        MemoryWritten::Failed => {
            json!({ "success": false, "error": "The memories could not be read or saved." })
        }
    }
}
