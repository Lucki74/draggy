//! What a model's own answers have taught about it, kept per address and model. A listing seldom says any of it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The kv key the facts of every model are stored under.
pub const KEY: &str = "providerModelFacts";
/// A server can be restarted with other flags, so what it refused is tried again after a day.
const REFUSAL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lesson {
    /// Reasoning came with its answer.
    Thinks,
    /// Reasoning came though nothing was said about thinking, as on Auto.
    ThinksUnasked,
    /// It answered a request with tools only once it was told not to think.
    ToolsStopThinking,
    /// The levels it named when it refused one.
    TakesLevels(Vec<String>),
    /// It answered only once this wish about thinking was left out. Another level may still be taken.
    RefusesThinking(String),
    /// It answered only once the tools were left out.
    RefusesTools,
}

/// A lesson and the model it is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Learned {
    pub base_url: String,
    pub model: String,
    pub lesson: Lesson,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ModelFacts {
    /// Whether it has been seen reasoning. This stays true, since a model does not lose it.
    pub thinks: bool,
    /// Whether it has been seen reasoning without being asked to.
    pub thinks_unasked: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    tools_stop_thinking_at: Option<u64>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    levels: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    levels_at: Option<u64>,
    /// When each wish about thinking was refused.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    refused_thinking: BTreeMap<String, u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    refused_tools_at: Option<u64>,
}

impl ModelFacts {
    pub fn refuses_thinking(&self, wish: &str, now: u64) -> bool {
        is_recent(self.refused_thinking.get(wish).copied(), now)
    }

    /// Whether tools and thinking do not go together for it.
    pub fn tools_stop_thinking(&self, now: u64) -> bool {
        is_recent(self.tools_stop_thinking_at, now)
    }

    /// When it last refused tools, if that was lately.
    pub fn refused_tools_at(&self, now: u64) -> Option<u64> {
        self.refused_tools_at.filter(|at| is_recent(Some(*at), now))
    }

    /// The levels it named, or none when it named none lately.
    pub fn levels(&self, now: u64) -> Option<Vec<String>> {
        is_recent(self.levels_at, now).then(|| self.levels.clone())
    }

    fn learn(&mut self, lesson: Lesson, now: u64) {
        match lesson {
            Lesson::Thinks => self.thinks = true,
            Lesson::ThinksUnasked => {
                self.thinks = true;
                self.thinks_unasked = true;
            }
            Lesson::RefusesTools => self.refused_tools_at = Some(now),
            Lesson::ToolsStopThinking => self.tools_stop_thinking_at = Some(now),
            Lesson::TakesLevels(levels) => {
                self.levels = levels;
                self.levels_at = Some(now);
            }
            Lesson::RefusesThinking(wish) => {
                self.refused_thinking.insert(wish, now);
            }
        }
    }
}

fn is_recent(at: Option<u64>, now: u64) -> bool {
    at.is_some_and(|at| now.saturating_sub(at) < REFUSAL_MS)
}

/// Every model's facts, as stored: by address, then by model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct FactBook(BTreeMap<String, BTreeMap<String, ModelFacts>>);

impl FactBook {
    /// A value that cannot be read is an empty book: everything in it can be learned again.
    pub fn read(text: Option<&str>) -> Self {
        text.and_then(|text| serde_json::from_str(text).ok())
            .unwrap_or_default()
    }

    pub fn of(&self, base_url: &str, model: &str) -> ModelFacts {
        self.0
            .get(base_url)
            .and_then(|models| models.get(model))
            .cloned()
            .unwrap_or_default()
    }

    /// Drops what is known of these models: a changed listing entry can mean another model under the same name.
    pub fn forget(&mut self, base_url: &str, models: &[String]) {
        if let Some(known) = self.0.get_mut(base_url) {
            known.retain(|model, _| !models.contains(model));
        }
    }

    /// Lets a wish about thinking be tried again, though it was refused not long ago.
    pub fn allow(&mut self, base_url: &str, model: &str, wish: &str) -> bool {
        self.0
            .get_mut(base_url)
            .and_then(|models| models.get_mut(model))
            .is_some_and(|facts| facts.refused_thinking.remove(wish).is_some())
    }

    pub fn learn(&mut self, learned: Learned, now: u64) {
        self.0
            .entry(learned.base_url)
            .or_default()
            .entry(learned.model)
            .or_default()
            .learn(learned.lesson, now);
    }
}

const LEVELS: [&str; 7] = ["none", "minimal", "low", "medium", "high", "xhigh", "max"];

/// The levels a refusal says the server takes instead of `asked`, or none when it does not list them. vLLM, llama.cpp
/// and the engines like them each name the list in their own words, after the level they refused.
pub fn levels_named(refusal: &str, asked: &str) -> Vec<String> {
    let mut named: Vec<String> = Vec::new();
    // `max_tokens` and `max-model-len` are names of their own, not the level "max".
    for word in refusal
        .to_lowercase()
        .split(|c: char| !c.is_ascii_alphanumeric() && c != '_' && c != '-')
    {
        if LEVELS.contains(&word) && word != asked && !named.iter().any(|level| level == word) {
            named.push(word.to_owned());
        }
    }
    // One level alone may be any sentence with "high" in it.
    if named.len() < 2 { Vec::new() } else { named }
}

/// Whether a refusal is about thinking: it names a field for it, or quotes the level that was sent.
pub fn blames_thinking(refusal: &str, sent: Option<&str>) -> bool {
    let words = refusal.to_lowercase();
    ["think", "reasoning", "effort", "chat_template"]
        .iter()
        .any(|field| words.contains(field))
        || sent.is_some_and(|level| {
            ['\'', '"', '`']
                .iter()
                .any(|quote| words.contains(&format!("{quote}{level}{quote}")))
        })
}
