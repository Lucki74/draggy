//! `save_memory` and `search_chats` from `app/src/tools/memory.ts`: auto memory pages kept across chats, and
//! full-text recall over the user's earlier chats.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::auto_memory::{
    Memory, MemoryChange, MemoryRefusal, MemoryScope, USER_MEMORY_DB_KEY, apply_change,
    parse_stored, project_memory_db_key, render_memory_list,
};
use draggy_agent::resume::SearchStep;
use draggy_storage::{SearchHit, Storage};
use serde::Deserialize;
use serde_json::Value;

use crate::js;
use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};

pub const DEFAULT_LIMIT: usize = 5;
pub const MAX_LIMIT: usize = 20;
/// The most result text one call returns, so a broad query cannot fill the context.
pub const MAX_RESULT_CHARS: usize = 6000;
pub const SNIPPET_CHARS: usize = 240;

/// Finds messages by words, best match first.
pub trait ChatSearch {
    fn search(&self, query: &str) -> Vec<SearchHit>;
}

/// The chat database's full-text index.
pub struct StorageChatSearch(pub Arc<Storage>);

impl ChatSearch for StorageChatSearch {
    fn search(&self, query: &str) -> Vec<SearchHit> {
        self.0.search_chats(query)
    }
}

/// One scope's memory list, under the database key `auto_memory` names for it.
pub trait MemoryStore: Send + Sync {
    /// The stored list, `Ok(None)` when the row does not exist. Err when the database could not be read.
    fn load(&self, key: &str) -> Result<Option<Vec<Memory>>, String>;
    /// Writes the whole list; false when it was not saved.
    fn save(&self, key: &str, memories: &[Memory]) -> bool;
}

/// The app database's key-value table, holding each list as the JSON the app's Memory tab reads.
pub struct StorageMemoryStore(pub Arc<Storage>);

impl MemoryStore for StorageMemoryStore {
    fn load(&self, key: &str) -> Result<Option<Vec<Memory>>, String> {
        let raw = self.0.get_value(key).map_err(|error| {
            tracing::warn!(target: "agent-tools", %error, "memory read failed");
            error.to_string()
        })?;
        Ok(parse_stored(raw.as_deref()))
    }

    fn save(&self, key: &str, memories: &[Memory]) -> bool {
        let written = serde_json::to_string(memories)
            .map_err(|error| error.to_string())
            .and_then(|json| {
                self.0
                    .set_value(key, &json)
                    .map_err(|error| error.to_string())
            });
        written
            .inspect_err(
                |error| tracing::warn!(target: "agent-tools", %error, "memory save failed"),
            )
            .is_ok()
    }
}

/// What `save_memory` needs. A group without it does not offer the tool.
pub struct SaveMemory {
    pub store: Box<dyn MemoryStore>,
    /// The open folder's workspace; project memories need it and a project root.
    pub workspace_id: Option<String>,
    pub project_root: Option<PathBuf>,
    /// Plan mode saves nothing; the model is told to say what it would save.
    pub plan_mode: bool,
}

/// A write to one scope's list.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemoryWrite {
    Change(MemoryChange),
    /// Build 19's notes carried over: written only when the scope has no row yet.
    Seed(Vec<Memory>),
}

/// How a write ended, with the list the scope now holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryWritten {
    Saved(Vec<Memory>),
    /// Nothing was written: a seed for a scope that already has its row.
    Unchanged(Vec<Memory>),
    Refused(MemoryRefusal, Vec<Memory>),
    /// The database could not be read or written. A failed read is never taken as an empty list; a row that is not a
    /// JSON list still reads as empty, as before, and a change then writes over it.
    Failed,
}

/// Reads, changes and writes one scope's list under the scope's lock. Every writer of memories goes through here:
/// `save_memory` and the app's Memory tab.
pub fn write_memories(
    store: &dyn MemoryStore,
    key: &str,
    scope: MemoryScope,
    write: &MemoryWrite,
    now: i64,
) -> MemoryWritten {
    serialized(key, || {
        let Ok(stored) = store.load(key) else {
            return MemoryWritten::Failed;
        };
        let next = match (write, stored) {
            (MemoryWrite::Seed(_), Some(current)) => return MemoryWritten::Unchanged(current),
            (MemoryWrite::Seed(seed), None) => seed.clone(),
            (MemoryWrite::Change(change), stored) => {
                let current = stored.unwrap_or_default();
                match apply_change(&current, change, scope, now) {
                    Ok(next) => next,
                    Err(refusal) => return MemoryWritten::Refused(refusal, current),
                }
            }
        };
        if store.save(key, &next) {
            MemoryWritten::Saved(next)
        } else {
            MemoryWritten::Failed
        }
    })
}

/// Runs `job` alone among the jobs for `key` in this process, so two writers of one scope cannot lose each other's
/// edit.
fn serialized<T>(key: &str, job: impl FnOnce() -> T) -> T {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let lock = {
        let mut locks = LOCKS
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        Arc::clone(locks.entry(key.to_owned()).or_default())
    };
    let _held = lock.lock().unwrap_or_else(PoisonError::into_inner);
    job()
}

fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

/// `String(value)` for an argument the call may leave out.
fn optional(args: &Value, field: &str) -> Option<String> {
    match args.get(field) {
        None | Some(Value::Null) => None,
        value => Some(js::string(value)),
    }
}

fn parse_change(args: &Value) -> Option<MemoryChange> {
    let id = js::string_or_empty(args.get("id")).trim().to_owned();
    match js::string_or_empty(args.get("action")).as_str() {
        "add" => Some(MemoryChange::Add {
            title: optional(args, "title").unwrap_or_default(),
            body: optional(args, "text").unwrap_or_default(),
            topic: optional(args, "topic"),
        }),
        "replace" if !id.is_empty() => Some(MemoryChange::Replace {
            id,
            title: optional(args, "title"),
            body: optional(args, "text"),
            topic: optional(args, "topic"),
        }),
        "remove" if !id.is_empty() => Some(MemoryChange::Remove { id }),
        _ => None,
    }
}

/// What the timeline names: the id for a removal, otherwise the title, or the id when a replace keeps it.
fn step_label(change: &MemoryChange) -> &str {
    match change {
        MemoryChange::Remove { id } => id,
        MemoryChange::Add { title, .. } => title,
        MemoryChange::Replace { id, title, .. } => title
            .as_deref()
            .filter(|title| !title.is_empty())
            .unwrap_or(id),
    }
}

impl SaveMemory {
    /// The database key for `scope`, or None for a project scope without an open folder.
    fn key(&self, scope: MemoryScope) -> Option<String> {
        match scope {
            MemoryScope::User => Some(USER_MEMORY_DB_KEY.to_owned()),
            MemoryScope::Project => {
                let workspace = self.workspace_id.as_deref().filter(|id| !id.is_empty())?;
                self.project_root
                    .as_ref()
                    .filter(|root| !root.as_os_str().is_empty())?;
                Some(project_memory_db_key(workspace))
            }
        }
    }

    fn run(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        if self.plan_mode {
            return "TOOL RESULT (save_memory): Plan mode does not save memories. Say what to save instead."
                .to_owned();
        }
        let scope = match js::string_or_empty(args.get("scope")).as_str() {
            "user" => MemoryScope::User,
            "project" => MemoryScope::Project,
            _ => {
                return "TOOL RESULT (save_memory): Scope must be \"user\" or \"project\"."
                    .to_owned();
            }
        };
        let Some(key) = self.key(scope) else {
            return "TOOL RESULT (save_memory): Project memories need an open folder. Save a user memory instead."
                .to_owned();
        };
        let scope_name = scope.as_str();

        if js::string_or_empty(args.get("action")) == "list" {
            let memories = self.store.load(&key).ok().flatten().unwrap_or_default();
            return if memories.is_empty() {
                format!("TOOL RESULT (save_memory): No {scope_name} memories yet.")
            } else {
                format!(
                    "TOOL RESULT (save_memory): All {scope_name} memories, including any the prompt did not show:\n\n{}",
                    render_memory_list(&memories)
                )
            };
        }

        let Some(change) = parse_change(args) else {
            return "TOOL RESULT (save_memory): Use action add with a title and text, or replace and remove with an id."
                .to_owned();
        };

        let id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(id),
            kind: "memory".to_owned(),
            content: Some(format!(
                "{} **{scope_name}**: {}",
                text.text("savingMemory"),
                step_label(&change)
            )),
            is_complete: Some(true),
            ..SearchStep::default()
        });

        let write = MemoryWrite::Change(change);
        match write_memories(self.store.as_ref(), &key, scope, &write, now_millis()) {
            MemoryWritten::Refused(refusal, _) => {
                format!("TOOL RESULT (save_memory): {}", refusal.message())
            }
            MemoryWritten::Failed | MemoryWritten::Unchanged(_) => {
                "TOOL RESULT (save_memory): The memory could not be saved. Tell the user."
                    .to_owned()
            }
            MemoryWritten::Saved(_) => format!(
                "TOOL RESULT (save_memory): Saved to {scope_name} memories. The user can see and edit them in Settings, Memory."
            ),
        }
    }
}

pub struct MemoryGroup {
    specs: Vec<ToolSpec>,
    search: Box<dyn ChatSearch>,
    /// The chat this turn belongs to, which a search leaves out.
    chat_id: Option<String>,
    save: Option<SaveMemory>,
}

/// The group's specs: `save_memory` only when memory is on and there is a store to save to.
fn memory_specs(with_save: bool) -> Vec<ToolSpec> {
    parse_specs(include_str!("../../../../shared/tools/memory.json"))
        .into_iter()
        .filter(|spec| with_save || spec.name() != "save_memory")
        .collect()
}

impl MemoryGroup {
    /// Offers `search_chats` only, until `with_save_memory` adds `save_memory`.
    pub fn new(search: Box<dyn ChatSearch>, chat_id: Option<String>) -> Self {
        Self {
            specs: memory_specs(false),
            search,
            chat_id,
            save: None,
        }
    }

    /// Offers `save_memory`, writing through `save.store`. Leave it out when the user turned memory off.
    pub fn with_save_memory(mut self, save: SaveMemory) -> Self {
        self.specs = memory_specs(true);
        self.save = Some(save);
        self
    }

    fn search_chats(&self, args: &Value) -> String {
        let query = js::string_or_empty(args.get("query"));
        let query = query.trim();
        if query.is_empty() {
            return "TOOL RESULT (search_chats): Give some words to search for.".to_owned();
        }
        let asked = js::number(args.get("limit")).floor();
        let limit = if asked.is_finite() && asked > 0.0 {
            (asked as usize).min(MAX_LIMIT)
        } else {
            DEFAULT_LIMIT
        };

        let mut seen: HashSet<String> = HashSet::new();
        let mut lines: Vec<String> = Vec::new();
        let mut size = 0;
        for hit in self.search.search(query) {
            if self.chat_id.as_deref() == Some(hit.chat_id.as_str()) || seen.contains(&hit.chat_id)
            {
                continue;
            }
            seen.insert(hit.chat_id.clone());
            let collapsed = hit.excerpt.split_whitespace().collect::<Vec<_>>().join(" ");
            let snippet = js::take_units(&collapsed, SNIPPET_CHARS);
            let line = format!("- \"{}\" (chat {}): {snippet}", hit.title, hit.chat_id);
            let length = draggy_js::utf16_len(&line);
            if size + length > MAX_RESULT_CHARS {
                break;
            }
            size += length;
            lines.push(line);
            if lines.len() >= limit {
                break;
            }
        }
        if lines.is_empty() {
            return format!("TOOL RESULT (search_chats): No other chat matches \"{query}\".");
        }
        format!(
            "TOOL RESULT (search_chats): {} chat(s) match \"{query}\":\n{}",
            lines.len(),
            lines.join("\n")
        )
    }
}

impl ToolGroup for MemoryGroup {
    fn group(&self) -> &'static str {
        "memory"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        match (name, &self.save) {
            ("save_memory", Some(save)) => save.run(args, ctx, text),
            _ => self.search_chats(args),
        }
    }
}
