//! Definitions and references in one source file. Rust, TypeScript, JavaScript, Python and Go go through their
//! tree-sitter grammar and the tags query it ships; every other language Draggy highlights falls back to a few regexes
//! that find definitions only, so the binary carries five grammars instead of thirty.

use std::collections::HashMap;
use std::sync::OnceLock;

use regex::Regex;
use streaming_iterator::StreamingIterator;
use tree_sitter::{Language, Parser, Query, QueryCursor};

/// One name in a file: where it is defined, or a use of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub name: String,
    /// `function`, `class`, `method`, `type`, ... for a definition; `ref` for a use.
    pub kind: String,
    /// 1-based.
    pub line: u32,
    pub definition: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Grammar {
    Rust,
    TypeScript,
    Tsx,
    JavaScript,
    Python,
    Go,
}

/// The extensions with a grammar, and the ones the regex fallback reads.
pub fn grammar_of(path: &str) -> Option<&'static str> {
    let extension = path.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match extension.as_str() {
        "rs" => "rust",
        "ts" | "mts" | "cts" => "typescript",
        "tsx" => "tsx",
        "js" | "jsx" | "mjs" | "cjs" => "javascript",
        "py" | "pyw" => "python",
        "go" => "go",
        "java" | "kt" | "kts" | "scala" | "cs" | "c" | "h" | "cpp" | "cc" | "cxx" | "hpp"
        | "rb" | "php" | "swift" | "dart" | "lua" | "ex" | "exs" | "zig" => "fallback",
        _ => return None,
    })
}

fn grammar(name: &str) -> Option<Grammar> {
    Some(match name {
        "rust" => Grammar::Rust,
        "typescript" => Grammar::TypeScript,
        "tsx" => Grammar::Tsx,
        "javascript" => Grammar::JavaScript,
        "python" => Grammar::Python,
        "go" => Grammar::Go,
        _ => return None,
    })
}

fn language(grammar: Grammar) -> Language {
    match grammar {
        Grammar::Rust => tree_sitter_rust::LANGUAGE.into(),
        Grammar::TypeScript => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        Grammar::Tsx => tree_sitter_typescript::LANGUAGE_TSX.into(),
        Grammar::JavaScript => tree_sitter_javascript::LANGUAGE.into(),
        Grammar::Python => tree_sitter_python::LANGUAGE.into(),
        Grammar::Go => tree_sitter_go::LANGUAGE.into(),
    }
}

/// TypeScript's tags query only adds what JavaScript's lacks, so the two are read together, as the grammar's own
/// `tree-sitter.json` does.
fn sources(grammar: Grammar) -> Vec<String> {
    match grammar {
        Grammar::Rust => vec![tree_sitter_rust::TAGS_QUERY.to_owned()],
        Grammar::TypeScript | Grammar::Tsx => vec![
            format!(
                "{}\n{}",
                tree_sitter_javascript::TAGS_QUERY,
                tree_sitter_typescript::TAGS_QUERY
            ),
            tree_sitter_typescript::TAGS_QUERY.to_owned(),
        ],
        Grammar::JavaScript => vec![tree_sitter_javascript::TAGS_QUERY.to_owned()],
        Grammar::Python => vec![tree_sitter_python::TAGS_QUERY.to_owned()],
        Grammar::Go => vec![tree_sitter_go::TAGS_QUERY.to_owned()],
    }
}

/// The compiled tags query of a grammar, built once. The first source that compiles wins.
fn query(grammar: Grammar) -> Option<&'static Query> {
    static QUERIES: OnceLock<HashMap<Grammar, Option<Query>>> = OnceLock::new();
    let all = QUERIES.get_or_init(|| {
        [
            Grammar::Rust,
            Grammar::TypeScript,
            Grammar::Tsx,
            Grammar::JavaScript,
            Grammar::Python,
            Grammar::Go,
        ]
        .into_iter()
        .map(|grammar| {
            let language = language(grammar);
            let compiled = sources(grammar).into_iter().find_map(|source| {
                match Query::new(&language, &source) {
                    Ok(query) => Some(query),
                    Err(error) => {
                        tracing::debug!(?grammar, %error, "tags query did not compile");
                        None
                    }
                }
            });
            (grammar, compiled)
        })
        .collect()
    });
    all.get(&grammar).and_then(Option::as_ref)
}

/// Every definition and use in `source`, by the language its path names. Unknown extensions give nothing.
pub fn extract(path: &str, source: &str) -> Vec<Tag> {
    match grammar_of(path) {
        Some("fallback") => fallback(source),
        Some(name) => grammar(name)
            .map(|grammar| parse(grammar, source))
            .unwrap_or_default(),
        None => Vec::new(),
    }
}

fn parse(grammar: Grammar, source: &str) -> Vec<Tag> {
    let Some(query) = query(grammar) else {
        return fallback(source);
    };
    let mut parser = Parser::new();
    if parser.set_language(&language(grammar)).is_err() {
        return fallback(source);
    }
    let Some(tree) = parser.parse(source, None) else {
        return fallback(source);
    };
    let names = query.capture_names();
    let mut cursor = QueryCursor::new();
    let mut matches = cursor.matches(query, tree.root_node(), source.as_bytes());
    let mut tags = Vec::new();
    while let Some(found) = matches.next() {
        let mut name = None;
        let mut role = None;
        for capture in found.captures {
            let label = names[capture.index as usize];
            if label == "name" {
                name = Some(capture.node);
            } else if let Some(kind) = label.strip_prefix("definition.") {
                role = Some((true, kind));
            } else if label.starts_with("reference.") {
                role = Some((false, "ref"));
            }
        }
        let (Some(node), Some((definition, kind))) = (name, role) else {
            continue;
        };
        let Ok(text) = node.utf8_text(source.as_bytes()) else {
            continue;
        };
        let text = text.trim();
        if text.is_empty() || text.len() > 120 {
            continue;
        }
        tags.push(Tag {
            name: text.to_owned(),
            kind: kind.to_owned(),
            line: node.start_position().row as u32 + 1,
            definition,
        });
    }
    tags
}

/// Definitions in the languages without a grammar: classes, functions and types at the start of a line.
fn fallback(source: &str) -> Vec<Tag> {
    static PATTERNS: OnceLock<Vec<(Regex, &'static str)>> = OnceLock::new();
    let patterns = PATTERNS.get_or_init(|| {
        [
            (r"^\s*(?:export\s+)?(?:public\s+|private\s+|protected\s+|internal\s+|abstract\s+|final\s+|sealed\s+|static\s+|data\s+|open\s+)*(?:class|interface|struct|enum|record|trait|object|protocol|module)\s+([A-Za-z_][A-Za-z0-9_]*)", "class"),
            (r"^\s*(?:export\s+)?(?:pub\s+)?(?:async\s+)?(?:def|fn|fun|func|function|defp|sub)\s+([A-Za-z_][A-Za-z0-9_!?]*)", "function"),
            (r"^\s*(?:public|private|protected|internal|static|override|virtual|async|\s)+[A-Za-z_<>\[\],.? ]+\s+([A-Za-z_][A-Za-z0-9_]*)\s*\([^;]*$", "method"),
            (r"^\s*(?:typedef\s+.*\s|type\s+|typealias\s+)([A-Za-z_][A-Za-z0-9_]*)", "type"),
        ]
        .into_iter()
        .filter_map(|(pattern, kind)| Regex::new(pattern).ok().map(|regex| (regex, kind)))
        .collect()
    });
    let mut tags = Vec::new();
    for (index, line) in source.lines().enumerate() {
        if line.len() > 400 {
            continue;
        }
        if let Some((name, kind)) = patterns.iter().find_map(|(regex, kind)| {
            regex
                .captures(line)
                .and_then(|found| found.get(1))
                .map(|name| (name, *kind))
        }) {
            tags.push(Tag {
                name: name.as_str().to_owned(),
                kind: kind.to_owned(),
                line: index as u32 + 1,
                definition: true,
            });
        }
    }
    tags
}

#[cfg(test)]
mod tests {
    use super::*;

    fn defs(path: &str, source: &str) -> Vec<(String, String)> {
        extract(path, source)
            .into_iter()
            .filter(|tag| tag.definition)
            .map(|tag| (tag.name, tag.kind))
            .collect()
    }

    fn refs(path: &str, source: &str) -> Vec<String> {
        extract(path, source)
            .into_iter()
            .filter(|tag| !tag.definition)
            .map(|tag| tag.name)
            .collect()
    }

    #[test]
    fn rust_definitions_and_calls() {
        let source = "pub struct Session;\nimpl Session { fn open() {} }\npub fn start() { helper(); }\nfn helper() {}\n";
        let found = defs("src/lib.rs", source);
        assert!(
            found.contains(&("Session".into(), "class".into())),
            "{found:?}"
        );
        assert!(found.iter().any(|(name, _)| name == "start"), "{found:?}");
        assert!(found.iter().any(|(name, _)| name == "open"), "{found:?}");
        assert!(refs("src/lib.rs", source).contains(&"helper".to_owned()));
    }

    #[test]
    fn typescript_and_tsx() {
        let source = "export function useSession() { return load(); }\nexport class Store {}\ninterface Props { a: number }\n";
        let found = defs("src/a.ts", source);
        assert!(
            found.iter().any(|(name, _)| name == "useSession"),
            "{found:?}"
        );
        assert!(found.iter().any(|(name, _)| name == "Store"), "{found:?}");
        assert!(found.iter().any(|(name, _)| name == "Props"), "{found:?}");
        assert!(refs("src/a.ts", source).contains(&"load".to_owned()));
        let tsx = "export function App() { return <div>{render()}</div>; }\n";
        assert!(
            defs("src/App.tsx", tsx)
                .iter()
                .any(|(name, _)| name == "App")
        );
    }

    #[test]
    fn javascript_python_go() {
        assert!(
            defs("a.js", "function go() {}\nclass A {}\n")
                .iter()
                .any(|(name, _)| name == "go")
        );
        let python = "class Model:\n    def fit(self):\n        prepare()\n";
        let found = defs("m.py", python);
        assert!(
            found.iter().any(|(name, _)| name == "Model")
                && found.iter().any(|(name, _)| name == "fit"),
            "{found:?}"
        );
        assert!(refs("m.py", python).contains(&"prepare".to_owned()));
        let go = "package main\nfunc Run() { setup() }\ntype Server struct{}\n";
        let found = defs("main.go", go);
        assert!(
            found.iter().any(|(name, _)| name == "Run")
                && found.iter().any(|(name, _)| name == "Server"),
            "{found:?}"
        );
    }

    #[test]
    fn other_languages_fall_back_to_regex() {
        let java = "public class Billing {\n  public void charge(int cents) {\n  }\n}\n";
        let found = defs("Billing.java", java);
        assert!(
            found.contains(&("Billing".into(), "class".into())),
            "{found:?}"
        );
        assert!(found.iter().any(|(name, _)| name == "charge"), "{found:?}");
        assert!(
            defs("x.rb", "def total\nend\n")
                .iter()
                .any(|(name, _)| name == "total")
        );
        assert!(extract("notes.txt", "fn nope() {}").is_empty());
    }
}
