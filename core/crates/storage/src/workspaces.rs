use std::path::Path;

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::{Map, Value, json};

use crate::columns::{number_in, text_in};
use crate::js::{
    de_items, de_number, de_optional_text, de_text, js_trim, now_millis, parse_json, ser_number,
};
use crate::kv::open_to_read;
use crate::research_deletes::Doomed;
use crate::{Storage, StorageError};

/// The workspace chats belong to until moved. A real row, so no code has to special-case "no workspace".
pub const DEFAULT_WORKSPACE_ID: &str = "default";

const COLUMNS: &str =
    "id, name, kind, root_path, permission_mode, settings, grants, created_at, updated_at";

const UPSERT: &str = "INSERT INTO workspaces (id, name, kind, root_path, permission_mode, settings, grants, created_at, updated_at)
     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
     ON CONFLICT(id) DO UPDATE SET
       name = excluded.name,
       kind = excluded.kind,
       root_path = excluded.root_path,
       permission_mode = excluded.permission_mode,
       settings = excluded.settings,
       grants = excluded.grants,
       updated_at = excluded.updated_at";

/// Only `project` is a project; any other value, or none, saves and reads as a chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceKind {
    Project,
    #[default]
    Chat,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    #[serde(default, deserialize_with = "de_text")]
    pub id: String,
    #[serde(default, deserialize_with = "de_text")]
    pub name: String,
    #[serde(default, deserialize_with = "de_kind")]
    pub kind: WorkspaceKind,
    #[serde(default, deserialize_with = "de_optional_text")]
    pub root_path: Option<String>,
    #[serde(default, deserialize_with = "de_text")]
    pub permission_mode: String,
    #[serde(default = "empty_object")]
    pub settings: Value,
    #[serde(default, deserialize_with = "de_items")]
    pub grants: Vec<Value>,
    #[serde(default, deserialize_with = "de_number", serialize_with = "ser_number")]
    pub created_at: f64,
    #[serde(default, deserialize_with = "de_number", serialize_with = "ser_number")]
    pub updated_at: f64,
}

fn empty_object() -> Value {
    Value::Object(Map::new())
}

/// A workspace as the reader returns one with nothing saved: empty settings, as an unreadable column reads.
impl Default for Workspace {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            kind: WorkspaceKind::default(),
            root_path: None,
            permission_mode: String::new(),
            settings: empty_object(),
            grants: Vec::new(),
            created_at: 0.0,
            updated_at: 0.0,
        }
    }
}

/// The id and folder of each project saved in the app, for a program that only reads its database.
pub fn read_projects(user_data: &Path) -> Result<Vec<(String, String)>, StorageError> {
    let Some(conn) = open_to_read(user_data, "workspaces")? else {
        return Ok(Vec::new());
    };
    let mut statement = conn.prepare(
        "SELECT id, root_path FROM workspaces WHERE kind = 'project' AND root_path <> ''",
    )?;
    let projects = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
        .collect::<Result<_, _>>()?;
    Ok(projects)
}

impl Storage {
    pub fn list_workspaces(&self) -> Result<Vec<Workspace>, StorageError> {
        let conn = self.lock()?;
        let mut statement = conn.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM workspaces ORDER BY created_at ASC"
        ))?;
        let rows = statement
            .query_map([], workspace_from_row)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    }

    pub fn get_workspace(&self, id: &str) -> Result<Option<Workspace>, StorageError> {
        let conn = self.lock()?;
        conn.query_row(
            &format!("SELECT {COLUMNS} FROM workspaces WHERE id = ?1"),
            [id],
            workspace_from_row,
        )
        .optional()
        .map_err(StorageError::from)
    }

    /// Creates or edits a workspace. Its creation time is kept on edit; its update time is always now.
    pub fn save_workspace(&self, workspace: &Workspace) -> Result<Workspace, StorageError> {
        self.ensure_open()?;
        let id = js_trim(&workspace.id);
        if id.is_empty() {
            return Err(StorageError::WorkspaceIdMissing);
        }

        let now = now_millis() as f64;
        let kind = match workspace.kind {
            WorkspaceKind::Project => "project",
            WorkspaceKind::Chat => "chat",
        };
        let root = workspace
            .root_path
            .as_deref()
            .filter(|path| !path.is_empty());
        // Settings are stored when the reference's Object.keys would list something, so a list or text is kept too.
        let settings = match &workspace.settings {
            Value::Object(map) if !map.is_empty() => {
                Some(serde_json::to_string(&workspace.settings)?)
            }
            Value::Array(items) if !items.is_empty() => {
                Some(serde_json::to_string(&workspace.settings)?)
            }
            Value::String(text) if !text.is_empty() => {
                Some(serde_json::to_string(&workspace.settings)?)
            }
            _ => None,
        };
        let grants = if workspace.grants.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&workspace.grants)?)
        };
        let permission = if workspace.permission_mode.is_empty() {
            "ask"
        } else {
            workspace.permission_mode.as_str()
        };
        let created_at = if workspace.created_at.is_nan() || workspace.created_at == 0.0 {
            now
        } else {
            workspace.created_at
        };

        self.write("saveWorkspace", |conn| {
            conn.prepare_cached(UPSERT)?.execute(params![
                id,
                workspace.name,
                kind,
                root,
                permission,
                settings,
                grants,
                created_at,
                now
            ])?;
            let saved = conn.query_row(
                &format!("SELECT {COLUMNS} FROM workspaces WHERE id = ?1"),
                [id],
                workspace_from_row,
            )?;
            Ok(saved)
        })
    }

    /// Hands `keep` the settings and permissions that are damaged, as JSON, and then clears them. A row reads as having
    /// none, so the next save would write over them. Nothing is cleared when `keep` fails.
    pub fn clear_damaged_workspaces(
        &self,
        keep: impl FnOnce(&str) -> Result<(), StorageError>,
    ) -> Result<(), StorageError> {
        self.write("clearDamagedWorkspaces", |conn| {
            let changes = conn.transaction()?;
            let damaged = {
                let mut statement =
                    changes.prepare("SELECT id, name, settings, grants FROM workspaces")?;
                let rows = statement.query_map([], |row| {
                    let text = |at| text_in(row, at);
                    let settings = text(2)?.filter(|text| is_damaged(text, |_| true));
                    let grants = text(3)?.filter(|text| is_damaged(text, Value::is_array));
                    Ok((text(0)?, text(1)?, settings, grants))
                })?;
                rows.filter(|row| !matches!(row, Ok((_, _, None, None))))
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            if damaged.is_empty() {
                return Ok(());
            }
            let kept: Vec<Value> = damaged
                .iter()
                .map(|(id, name, settings, grants)| {
                    json!({ "id": id, "name": name, "settings": settings, "grants": grants })
                })
                .collect();
            keep(&serde_json::to_string_pretty(&kept)?)?;
            for (id, _, settings, grants) in &damaged {
                for (column, text) in [("settings", settings), ("grants", grants)] {
                    if text.is_some() {
                        let clear = format!("UPDATE workspaces SET {column} = NULL WHERE id = ?1");
                        changes.execute(&clear, [id])?;
                    }
                }
            }
            changes.commit()?;
            Ok(())
        })
    }

    /// Removes a project and every chat in it. The folder on disk is never touched. Returns how many chats went.
    pub fn delete_workspace(&self, id: &str) -> Result<usize, StorageError> {
        self.ensure_open()?;
        if id == DEFAULT_WORKSPACE_ID {
            return Err(StorageError::DefaultWorkspace);
        }

        self.write("deleteWorkspace", |conn| {
            // TS quirk: the reference deletes one chat at a time, so a failure part-way leaves some of the project's
            // chats removed. This mirrors that order, each chat together with its research.
            let chat_ids: Vec<Option<String>> = {
                let mut statement = conn.prepare("SELECT id FROM chats WHERE workspace_id = ?1")?;
                statement
                    .query_map([id], |row| row.get(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?
            };
            let chats: Vec<&str> = chat_ids.iter().flatten().map(String::as_str).collect();
            let research = Doomed::find(conn, &self.gone_chats, &chats, Some(id))?;
            for chat_id in &chat_ids {
                let tx = conn.transaction()?;
                tx.execute("DELETE FROM chats WHERE id = ?1", [chat_id])?;
                crate::search_index::drop_chat(&tx, chat_id.as_deref())?;
                if let Some(chat_id) = chat_id {
                    crate::queues::delete_rows(&tx, chat_id)?;
                    crate::draft_files::delete_rows(&tx, chat_id)?;
                }
                research.drop_orphans(&tx, &self.gone_chats)?;
                tx.commit()?;
            }
            let tx = conn.transaction()?;
            research.drop_orphans(&tx, &self.gone_chats)?;
            tx.execute("DELETE FROM workspaces WHERE id = ?1", [id])?;
            tx.commit()?;
            if !chat_ids.is_empty() {
                crate::blobs::collect_garbage(conn, &self.blob_dir)?;
            }
            Ok(chat_ids.len())
        })
    }
}

/// Whether a saved column holds something that is not read. An empty one holds nothing.
fn is_damaged(text: &str, fits: impl Fn(&Value) -> bool) -> bool {
    !text.is_empty() && !parse_json(Some(text)).is_some_and(|value| fits(&value))
}

/// The kind the way the reference reads it: strictly `project`, and anything else is a chat.
fn de_kind<'de, D: Deserializer<'de>>(deserializer: D) -> Result<WorkspaceKind, D::Error> {
    Value::deserialize(deserializer).map(|value| {
        if value.as_str() == Some("project") {
            WorkspaceKind::Project
        } else {
            WorkspaceKind::Chat
        }
    })
}

/// Makes sure the default workspace exists and adopts chats that never had one. Runs on every open,
/// since it is what lets a 1.x database show its conversations.
pub(crate) fn ensure_default(conn: &Connection) -> Result<(), StorageError> {
    let now = now_millis();
    conn.execute(
        "INSERT INTO workspaces (id, name, kind, root_path, permission_mode, settings, grants, created_at, updated_at)
         VALUES (?1, '', 'chat', NULL, 'turbo', NULL, NULL, ?2, ?2)
         ON CONFLICT(id) DO NOTHING",
        params![DEFAULT_WORKSPACE_ID, now],
    )?;
    // Only a project may run above turbo. Older builds let chats and the default workspace run YOLO
    // (auto) or other modes Chat has no control to leave, so every non-project row is brought down. A row with a folder
    // and a damaged kind is still a project, and turbo could be looser than what was chosen for it.
    let capped = conn.execute(
        "UPDATE workspaces SET permission_mode = 'turbo'
         WHERE kind <> 'project' AND permission_mode <> 'turbo'
           AND (CAST(kind AS TEXT) = 'chat' OR root_path IS NULL OR root_path = '')",
        [],
    )?;
    if capped > 0 {
        tracing::info!(target: "storage.workspaces", rows = capped, "capped non-project workspaces to turbo");
    }
    let adopted = conn.execute(
        "UPDATE chats SET workspace_id = ?1 WHERE workspace_id IS NULL",
        [DEFAULT_WORKSPACE_ID],
    )?;
    if adopted > 0 {
        tracing::info!(target: "storage.workspaces", chats = adopted, "moved chats into the default workspace");
    }
    Ok(())
}

/// Reads a row the way Electron-era builds did: unreadable JSON falls back to nothing, not to an error.
fn workspace_from_row(row: &Row<'_>) -> rusqlite::Result<Workspace> {
    let text = |at| text_in(row, at);
    let settings = parse_json(text(5)?.as_deref()).unwrap_or_else(|| Value::Object(Map::new()));
    let grants = match parse_json(text(6)?.as_deref()) {
        Some(Value::Array(items)) => items,
        _ => Vec::new(),
    };

    let kind = text(2)?;
    let root_path = text(3)?.filter(|path| !path.is_empty());
    Ok(Workspace {
        id: text(0)?.unwrap_or_default(),
        name: text(1)?.unwrap_or_default(),
        // A row with a folder is a project, even when its kind is damaged.
        kind: if kind.as_deref() == Some("project")
            || (kind.as_deref() != Some("chat") && root_path.is_some())
        {
            WorkspaceKind::Project
        } else {
            WorkspaceKind::Chat
        },
        root_path,
        // A damaged mode reads as the strictest one the app starts with.
        permission_mode: text(4)?
            .filter(|mode| !mode.is_empty() && !mode.contains('\u{FFFD}'))
            .unwrap_or_else(|| "ask".to_string()),
        settings,
        grants,
        created_at: number_in(row, 7)?,
        updated_at: number_in(row, 8)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_workspace_built_in_code_has_empty_settings_like_a_read_one() {
        assert_eq!(Workspace::default().settings, json!({}));
    }

    #[test]
    fn damaged_settings_and_permissions_are_handed_over_before_they_are_cleared() {
        let dir = tempfile::tempdir().expect("tempdir");
        let storage = Storage::open(dir.path()).expect("open");
        let whole = Workspace {
            id: "whole".to_owned(),
            settings: json!({ "webMode": "off" }),
            grants: vec![json!({ "tool": "read_file" })],
            ..Workspace::default()
        };
        storage.save_workspace(&whole).expect("saved");
        let damaged = r#"[{"tool":"run_command","target":"npm test"},{"to"#;
        storage
            .lock()
            .expect("lock")
            .execute(
                "INSERT INTO workspaces VALUES ('app', 'App', 'project', '/app', 'ask', '{\"webMode\":\"on\"}', ?1, 1, 1)",
                [damaged],
            )
            .expect("damaged");
        let columns = || -> (Option<String>, Option<String>) {
            let conn = storage.lock().expect("lock");
            let read = "SELECT settings, grants FROM workspaces WHERE id = 'app'";
            conn.query_row(read, [], |row| Ok((row.get(0)?, row.get(1)?)))
                .expect("row")
        };

        let refused = storage.clear_damaged_workspaces(|_| Err(StorageError::Closed));
        assert!(refused.is_err());
        assert_eq!(columns().1.as_deref(), Some(damaged));

        let mut kept = String::new();
        storage
            .clear_damaged_workspaces(|text| {
                kept = text.to_owned();
                Ok(())
            })
            .expect("cleared");
        let kept: Value = serde_json::from_str(&kept).expect("JSON");
        let expected = json!([{ "id": "app", "name": "App", "settings": null, "grants": damaged }]);
        assert_eq!(kept, expected);
        assert_eq!(columns(), (Some(r#"{"webMode":"on"}"#.to_owned()), None));
        let read = storage.get_workspace("whole").expect("read").expect("row");
        assert_eq!((read.settings, read.grants), (whole.settings, whole.grants));

        storage
            .clear_damaged_workspaces(|_| panic!("nothing is damaged now"))
            .expect("nothing to do");
    }

    #[test]
    fn non_project_workspaces_are_capped_to_turbo_but_projects_keep_their_mode() {
        let conn = Connection::open_in_memory().expect("memory db");
        conn.execute_batch(
            "CREATE TABLE workspaces (id TEXT PRIMARY KEY, name TEXT, kind TEXT, root_path TEXT,
               permission_mode TEXT, settings TEXT, grants TEXT, created_at INTEGER, updated_at INTEGER);
             CREATE TABLE chats (id TEXT PRIMARY KEY, workspace_id TEXT);
             INSERT INTO workspaces VALUES ('default', '', 'chat', NULL, 'auto', NULL, NULL, 0, 0);
             INSERT INTO workspaces VALUES ('chat-2', '', 'chat', NULL, 'auto', NULL, NULL, 0, 0);
             INSERT INTO workspaces VALUES ('proj', 'p', 'project', '/p', 'auto', NULL, NULL, 0, 0);
             INSERT INTO workspaces VALUES ('damaged', 'p', x'70ff', '/p', 'ask', NULL, NULL, 0, 0);",
        )
        .expect("schema");

        ensure_default(&conn).expect("ensure default");

        let mode = |id: &str| -> String {
            conn.query_row(
                "SELECT permission_mode FROM workspaces WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .expect("row")
        };
        assert_eq!(mode("default"), "turbo");
        assert_eq!(mode("chat-2"), "turbo");
        assert_eq!(mode("proj"), "auto");
        assert_eq!(mode("damaged"), "ask");
    }
}
