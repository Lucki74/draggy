//! A gateway failure as the reader sees it: a port of `engineFailure(failureOf(error), { markdown: true })` in
//! `app/src/ai/engineErrors.ts` and `llamaStream.ts`. Both read the table in `shared/errors/engine.json`.

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::Value;

use crate::js::{CaseFold, Flags, JsRegex, trim_js};

const TABLE: &str = include_str!("../../../../shared/errors/engine.json");

const IGNORE_CASE: Flags = Flags {
    case: CaseFold::AsciiOnly,
    dot_all: false,
};

#[derive(Deserialize)]
struct Article {
    slug: String,
    key: String,
}

#[derive(Deserialize)]
struct TextEntry {
    pattern: String,
    slug: String,
    key: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Table {
    by_text: Vec<TextEntry>,
    by_kind: HashMap<String, Article>,
}

struct Known {
    by_text: Vec<(JsRegex, Article)>,
    by_kind: HashMap<String, Article>,
}

fn known() -> &'static Known {
    static KNOWN: OnceLock<Known> = OnceLock::new();
    KNOWN.get_or_init(|| {
        let table: Table = serde_json::from_str(TABLE).expect("shared/errors/engine.json parses");
        let by_text = table
            .by_text
            .into_iter()
            .map(|entry| {
                let regex = JsRegex::new(&entry.pattern, IGNORE_CASE)
                    .expect("shared/errors/engine.json patterns compile");
                let article = Article {
                    slug: entry.slug,
                    key: entry.key,
                };
                (regex, article)
            })
            .collect();
        Known {
            by_text,
            by_kind: table.by_kind,
        }
    })
}

/// `String(value)` for the JSON values a gateway error carries.
fn js_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => match number.as_f64() {
            Some(float) if float.fract() == 0.0 && float.abs() < 1e21 => format!("{float:.0}"),
            _ => number.to_string(),
        },
        other => other.to_string(),
    }
}

/// `say`: the user's string for `key`, with each `{name}` slot filled, or emptied when nothing names it.
fn say(text: &dyn Fn(&str) -> String, key: &str, params: &HashMap<&str, String>) -> String {
    let template = text(key);
    let mut out = String::with_capacity(template.len());
    let mut rest = template.as_str();
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let name_len = after
            .find(|letter: char| !(letter.is_ascii_alphanumeric() || letter == '_'))
            .unwrap_or(after.len());
        if name_len > 0 && after[name_len..].starts_with('}') {
            out.push_str(params.get(&after[..name_len]).map_or("", String::as_str));
            rest = &after[name_len + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The failure a gateway's in-stream `error` names, a string or `{ kind, message, providerMessage, ... }`, told in the
/// user's words with a link to `page`, the docs' error page in their language. `None` when there is no error.
pub fn gateway_failure(error: &Value, text: &dyn Fn(&str) -> String, page: &str) -> Option<String> {
    let (words, kind) = match error {
        Value::Null => return None,
        Value::String(message) => (message.clone(), None),
        _ => {
            let words = ["providerMessage", "message"]
                .iter()
                .find_map(|key| error[*key].as_str().filter(|said| !said.is_empty()))
                .unwrap_or_default()
                .to_owned();
            (words, error["kind"].as_str())
        }
    };
    let words = trim_js(&words).to_owned();
    let mut params: HashMap<&str, String> = ["status", "retryAfter", "resetsAt", "provider"]
        .into_iter()
        .filter_map(|name| error.get(name).map(|value| (name, js_string(value))))
        .collect();
    let link = |message: String, slug: &str| {
        let label = say(text, "engineErrorLink", &HashMap::new());
        format!("{message} [{label}]({page}#{slug})")
    };
    let table = known();

    if let Some(article) = kind.and_then(|kind| table.by_kind.get(kind)) {
        // Its reset needs the reader's clock, which only the window has, so the plan's message goes without it.
        let provider = params
            .get("provider")
            .filter(|name| !name.is_empty())
            .cloned()
            .unwrap_or_else(|| say(text, "providerFallbackName", &HashMap::new()));
        params.insert("provider", provider);
        params.insert("detail", String::new());
        params.insert("text", words);
        params.insert("time", String::new());
        return Some(link(say(text, &article.key, &params), &article.slug));
    }
    if words.is_empty() {
        let message = say(text, "engineWouldNotStart", &HashMap::new());
        return Some(link(message, "engine-would-not-start"));
    }
    if let Some((_, article)) = table
        .by_text
        .iter()
        .find(|(regex, _)| regex.is_match(&words))
    {
        return Some(link(
            say(text, &article.key, &HashMap::new()),
            &article.slug,
        ));
    }
    // Unrecognised: the engine's own words stay, since hiding them leaves nothing to search for.
    let unknown = HashMap::from([("text", words)]);
    Some(link(
        say(text, "engineUnknownProblem", &unknown),
        "unknown-engine-error",
    ))
}
