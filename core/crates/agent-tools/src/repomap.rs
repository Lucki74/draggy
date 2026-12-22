//! `repo_map` and `code_search`: the project's symbol index from `draggy-repomap`, for the Rust loop, the web loop
//! (through the `repomap:tool` channel, which calls `run` here) and `draggy acp`.

use std::sync::Arc;

use draggy_agent::agent_loop::ToolContext;
use draggy_repomap::{Embedder, Focus, RepoIndex};
use serde_json::Value;

use crate::registry::{TextLookup, ToolGroup};
use crate::spec::{ToolSpec, parse_specs};

/// Rows `repo_map` lists for a query, as the regex map before it did.
pub const MAX_ROWS: usize = 120;
pub const DEFAULT_TOKENS: usize = 1024;
const MAX_TOKENS: usize = 8192;
pub const DEFAULT_RESULTS: usize = 20;
const MAX_RESULTS: usize = 50;

pub fn specs() -> Vec<ToolSpec> {
    parse_specs(include_str!("../../../../shared/tools/repomap.json"))
}

/// The two tools over one project folder's index.
pub struct RepoMapGroup {
    specs: Vec<ToolSpec>,
    index: Arc<RepoIndex>,
    embedder: Option<Arc<dyn Embedder>>,
}

impl RepoMapGroup {
    pub fn new(index: Arc<RepoIndex>) -> Self {
        Self {
            specs: specs(),
            index,
            embedder: None,
        }
    }

    /// Ranks `code_search` candidates by meaning as well, with the library's embedding model.
    pub fn with_embedder(mut self, embedder: Arc<dyn Embedder>) -> Self {
        self.embedder = Some(embedder);
        self
    }
}

impl ToolGroup for RepoMapGroup {
    fn group(&self) -> &'static str {
        "files"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> String {
        run(&self.index, self.embedder.as_deref(), name, args)
    }
}

/// Runs `repo_map` or `code_search` and gives the tool's text.
pub fn run(index: &RepoIndex, embedder: Option<&dyn Embedder>, name: &str, args: &Value) -> String {
    let result = match name {
        "repo_map" => repo_map(index, args),
        "code_search" => code_search(index, embedder, args),
        _ => return format!("TOOL ERROR ({name}): unknown tool."),
    };
    match result {
        Ok(text) => format!("TOOL RESULT ({name}):\n{text}"),
        Err(error) => format!("TOOL ERROR ({name}): {error}"),
    }
}

fn number(args: &Value, key: &str, default: usize, max: usize) -> usize {
    args.get(key)
        .and_then(Value::as_f64)
        .filter(|value| *value >= 1.0)
        .map_or(default, |value| value as usize)
        .min(max)
}

fn repo_map(index: &RepoIndex, args: &Value) -> Result<String, String> {
    index.ensure_fresh().map_err(|error| error.to_string())?;
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if query.is_empty() {
        let tokens = number(args, "tokens", DEFAULT_TOKENS, MAX_TOKENS);
        let map = index
            .map(&Focus::default(), tokens)
            .map_err(|error| error.to_string())?;
        return Ok(if map.is_empty() {
            "No functions, classes or types found in this folder.".to_owned()
        } else {
            map
        });
    }
    let symbols = index
        .find(query, MAX_ROWS)
        .map_err(|error| error.to_string())?;
    let mut rows: Vec<String> = symbols
        .iter()
        .map(|symbol| {
            format!(
                "{}:{} {} {}",
                symbol.path, symbol.line, symbol.kind, symbol.name
            )
        })
        .collect();
    if rows.len() < MAX_ROWS {
        let files = index
            .find_files(query, MAX_ROWS - rows.len())
            .map_err(|error| error.to_string())?;
        rows.extend(files.into_iter().map(|path| format!("{path} file")));
    }
    if rows.is_empty() {
        return Ok(format!("Nothing in the map matches \"{query}\"."));
    }
    Ok(rows.join("\n"))
}

fn code_search(
    index: &RepoIndex,
    embedder: Option<&dyn Embedder>,
    args: &Value,
) -> Result<String, String> {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .trim();
    if query.is_empty() {
        return Err("query is empty.".to_owned());
    }
    let limit = number(args, "limit", DEFAULT_RESULTS, MAX_RESULTS);
    let hits = index
        .search(query, limit, embedder)
        .map_err(|error| error.to_string())?;
    if hits.is_empty() {
        return Ok(format!("No code matches \"{query}\"."));
    }
    Ok(hits
        .iter()
        .map(|hit| {
            if hit.kind.is_empty() {
                format!("{}:{}  {}", hit.path, hit.line, hit.text)
            } else {
                format!("{}:{} {}  {}", hit.path, hit.line, hit.kind, hit.text)
            }
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_tools_answer_over_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("lib.rs"),
            "pub fn parse_header() {}\nfn main() { parse_header(); }\n",
        )
        .unwrap();
        let index = RepoIndex::in_memory(dir.path()).unwrap();
        let map = run(&index, None, "repo_map", &json!({}));
        assert!(
            map.starts_with("TOOL RESULT (repo_map):\nlib.rs:\n"),
            "{map}"
        );
        let found = run(&index, None, "repo_map", &json!({ "query": "header" }));
        assert_eq!(
            found,
            "TOOL RESULT (repo_map):\nlib.rs:1 function parse_header"
        );
        let files = run(&index, None, "repo_map", &json!({ "query": "lib" }));
        assert_eq!(files, "TOOL RESULT (repo_map):\nlib.rs file");
        let none = run(&index, None, "repo_map", &json!({ "query": "zzz" }));
        assert_eq!(
            none,
            "TOOL RESULT (repo_map):\nNothing in the map matches \"zzz\"."
        );
        let hits = run(
            &index,
            None,
            "code_search",
            &json!({ "query": "parse header" }),
        );
        assert!(
            hits.starts_with(
                "TOOL RESULT (code_search):\nlib.rs:1 function  pub fn parse_header() {}"
            ),
            "{hits}"
        );
        let empty = run(&index, None, "code_search", &json!({ "query": " " }));
        assert_eq!(empty, "TOOL ERROR (code_search): query is empty.");
    }
}
