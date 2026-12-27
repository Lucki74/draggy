//! What a model's own answers have taught about it, kept per address and model. A listing seldom says any of it.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// The kv key the facts of every model are stored under.
pub const KEY: &str = "providerModelFacts";
/// A server can be restarted with other flags, so what it refused is tried again after a day.
const REFUSAL_MS: u64 = 24 * 60 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lesson {
    /// It answered only once this wish about thinking was left out. Another level may still be taken.
    RefusesThinking(String),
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
    /// When each wish about thinking was refused.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    refused_thinking: BTreeMap<String, u64>,
}

impl ModelFacts {
    pub fn refuses_thinking(&self, wish: &str, now: u64) -> bool {
        is_recent(self.refused_thinking.get(wish).copied(), now)
    }

    fn learn(&mut self, lesson: Lesson, now: u64) {
        match lesson {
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

    pub fn learn(&mut self, learned: Learned, now: u64) {
        self.0
            .entry(learned.base_url)
            .or_default()
            .entry(learned.model)
            .or_default()
            .learn(learned.lesson, now);
    }
}
