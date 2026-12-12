//! `search_chats` from `app/src/tools/memory.ts`: full-text recall over the user's earlier chats.
//! `save_memory` comes with the memory store in a later change.

use std::collections::HashSet;
use std::sync::Arc;

use draggy_agent::agent_loop::ToolContext;
use draggy_storage::{SearchHit, Storage};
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

pub struct MemoryGroup {
    specs: Vec<ToolSpec>,
    search: Box<dyn ChatSearch>,
    /// The chat this turn belongs to, which a search leaves out.
    chat_id: Option<String>,
}

impl MemoryGroup {
    pub fn new(search: Box<dyn ChatSearch>, chat_id: Option<String>) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/memory.json")),
            search,
            chat_id,
        }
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
            let length = js::units(&line);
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
        _name: &str,
        args: &Value,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> String {
        self.search_chats(args)
    }
}
