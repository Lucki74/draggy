//! Token counts from the built-in engine's own tokenizer: a port of `src/agent/tokenCount.ts`. A provider's model, or
//! an engine not running this model, gets the ratio its last real count gave instead.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::agent_loop::{Engine, is_remote};
use crate::context_fit::LearnedRatios;
use crate::js::utf16_len;
use crate::task_manager::CancelSignal;

/// Counts kept, keyed by model and whole text, so an edit or another model never reuses one.
pub const MAX_COUNTED: usize = 2000;
pub const MAX_COUNTED_CHARS: usize = 4_000_000;

/// More than this in one call is a tokenizer reply of megabytes, so the ratio is used instead.
pub const MAX_TOKENIZE_CHARS: usize = 2_000_000;

/// The counts already made, oldest first out once either limit is passed.
#[derive(Debug, Clone, Default)]
pub struct TokenCache {
    counts: HashMap<String, (usize, u64)>,
    order: BTreeMap<u64, String>,
    chars: usize,
    next: u64,
}

impl TokenCache {
    fn key(model: &str, text: &str) -> String {
        format!("{model}\u{0}{text}")
    }

    fn get(&self, key: &str) -> Option<usize> {
        self.counts.get(key).map(|(tokens, _)| *tokens)
    }

    /// Moves a count to the newest end, so the system prompt and tool definitions used each pass stay kept.
    fn remember(&mut self, key: String, tokens: usize) {
        if let Some((_, stamp)) = self.counts.remove(&key) {
            self.order.remove(&stamp);
            self.chars -= utf16_len(&key);
        }
        self.chars += utf16_len(&key);
        self.order.insert(self.next, key.clone());
        self.counts.insert(key, (tokens, self.next));
        self.next += 1;
        while self.counts.len() > MAX_COUNTED || self.chars > MAX_COUNTED_CHARS {
            let Some((_, oldest)) = self.order.pop_first() else {
                break;
            };
            self.counts.remove(&oldest);
            self.chars -= utf16_len(&oldest);
        }
    }

    pub fn len(&self) -> usize {
        self.counts.len()
    }

    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }
}

/// The engine's token count of each text, or `None` when it cannot give them all. Never waits on an engine that is
/// not running this model.
pub fn count_tokens(
    cache: &mut TokenCache,
    engine: &mut dyn Engine,
    model: &str,
    texts: &[String],
    cancel: &CancelSignal,
) -> Option<Vec<usize>> {
    if is_remote(model) || cancel.is_aborted() {
        return None;
    }
    let mut found: HashMap<&str, usize> = HashMap::from([("", 0)]);
    let mut missing: Vec<&str> = Vec::new();
    let mut seen = HashSet::new();
    for text in texts
        .iter()
        .map(String::as_str)
        .filter(|text| seen.insert(*text))
    {
        let key = TokenCache::key(model, text);
        if let Some(known) = cache.get(&key) {
            found.insert(text, known);
            cache.remember(key, known);
        } else if !text.is_empty() {
            missing.push(text);
        }
    }
    if missing.iter().map(|text| utf16_len(text)).sum::<usize>() > MAX_TOKENIZE_CHARS {
        return None;
    }
    if !missing.is_empty() {
        if engine.is_loaded_at(model, 0, false) != Some(true) || cancel.is_aborted() {
            return None;
        }
        for text in missing {
            let tokens = engine.tokenize(model, text)?;
            found.insert(text, tokens);
            cache.remember(TokenCache::key(model, text), tokens);
        }
    }
    texts
        .iter()
        .map(|text| found.get(text.as_str()).copied())
        .collect()
}

/// Characters per token of these texts, counted by the engine when it can, else `model`'s learned ratio. Capped at
/// four because a repeated character packs far tighter than real text; no floor, since some scripts really do not.
pub fn chars_per_token_of(
    cache: &mut TokenCache,
    engine: &mut dyn Engine,
    ratios: &LearnedRatios,
    model: &str,
    texts: &[String],
    cancel: &CancelSignal,
) -> f64 {
    let tokens: usize =
        count_tokens(cache, engine, model, texts, cancel).map_or(0, |counts| counts.iter().sum());
    let chars: usize = texts.iter().map(|text| utf16_len(text)).sum();
    if tokens > 0 && chars > 0 {
        (chars as f64 / tokens as f64).min(4.0)
    } else {
        ratios.ratio_for(model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_loop::{ContextBase, FixedContext};

    /// Counts one token per `ratio` characters, and records each text it was asked about.
    struct Tokenizer {
        ratio: usize,
        running: Option<bool>,
        refuses: bool,
        asked: Vec<String>,
    }

    impl Tokenizer {
        fn new(ratio: usize) -> Self {
            Self {
                ratio,
                running: Some(true),
                refuses: false,
                asked: Vec::new(),
            }
        }
    }

    impl Engine for Tokenizer {
        fn context_size(
            &mut self,
            _: &str,
            _: i64,
            _: Option<i64>,
            _: Option<FixedContext>,
        ) -> i64 {
            4096
        }

        fn is_loaded_at(&mut self, _model: &str, _num_ctx: i64, _exact: bool) -> Option<bool> {
            self.running
        }

        fn start(&mut self, _model: &str, _num_ctx: i64, _exact: bool) -> Result<(), String> {
            Ok(())
        }

        fn gpu_percent(&mut self, _model: &str) -> Option<f64> {
            None
        }

        fn tokenize(&mut self, _model: &str, text: &str) -> Option<usize> {
            self.asked.push(text.to_string());
            (!self.refuses).then(|| utf16_len(text).div_ceil(self.ratio))
        }
    }

    fn texts(items: &[&str]) -> Vec<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    fn count(
        cache: &mut TokenCache,
        engine: &mut Tokenizer,
        model: &str,
        items: &[&str],
    ) -> Option<Vec<usize>> {
        count_tokens(cache, engine, model, &texts(items), &CancelSignal::new())
    }

    #[test]
    fn a_text_already_counted_is_not_asked_again_but_another_model_is() {
        let mut cache = TokenCache::default();
        let mut engine = Tokenizer::new(2);

        assert_eq!(
            count(&mut cache, &mut engine, "m", &["abcd", "", "abcd"]),
            Some(vec![2, 0, 2])
        );
        assert_eq!(
            count(&mut cache, &mut engine, "m", &["abcd"]),
            Some(vec![2])
        );
        assert_eq!(
            count(&mut cache, &mut engine, "other", &["abcd"]),
            Some(vec![2])
        );
        assert_eq!(engine.asked, texts(&["abcd", "abcd"]));
    }

    #[test]
    fn the_oldest_counts_go_first_and_a_count_used_again_stays() {
        let mut cache = TokenCache::default();
        let mut engine = Tokenizer::new(1);
        count(&mut cache, &mut engine, "m", &["kept"]);
        for at in 0..MAX_COUNTED {
            let text = format!("text {at}");
            count(&mut cache, &mut engine, "m", &[&text]);
            if at == MAX_COUNTED / 2 {
                count(&mut cache, &mut engine, "m", &["kept"]);
            }
        }
        engine.asked.clear();

        count(&mut cache, &mut engine, "m", &["kept", "text 0"]);
        assert_eq!(cache.len(), MAX_COUNTED);
        assert_eq!(engine.asked, texts(&["text 0"]));
    }

    #[test]
    fn nothing_is_counted_for_a_provider_an_engine_not_running_or_a_refusal() {
        let mut cache = TokenCache::default();
        let mut engine = Tokenizer::new(2);
        assert_eq!(
            count(&mut cache, &mut engine, "@openai/gpt-x", &["abcd"]),
            None
        );

        engine.running = Some(false);
        assert_eq!(count(&mut cache, &mut engine, "m", &["abcd"]), None);

        engine.running = Some(true);
        engine.refuses = true;
        assert_eq!(count(&mut cache, &mut engine, "m", &["abcd"]), None);
        assert!(cache.is_empty());
    }

    #[test]
    fn the_ratio_is_counted_capped_at_four_and_else_learned() {
        let cancel = CancelSignal::new();
        let mut ratios = LearnedRatios::default();
        let text = texts(&["a".repeat(100).as_str()]);

        let mut dense = Tokenizer::new(2);
        let ratio = chars_per_token_of(
            &mut TokenCache::default(),
            &mut dense,
            &ratios,
            "m",
            &text,
            &cancel,
        );
        assert_eq!(ratio, 2.0);

        let mut packed = Tokenizer::new(10);
        let ratio = chars_per_token_of(
            &mut TokenCache::default(),
            &mut packed,
            &ratios,
            "m",
            &text,
            &cancel,
        );
        assert_eq!(ratio, 4.0);

        let mut stopped = Tokenizer::new(2);
        stopped.running = None;
        let fallback = chars_per_token_of(
            &mut TokenCache::default(),
            &mut stopped,
            &ratios,
            "m",
            &text,
            &cancel,
        );
        assert_eq!(fallback, 3.0);
        ratios.learn(
            "m",
            ContextBase {
                tokens: 100.0,
                chars: 350,
            },
        );
        let learned = chars_per_token_of(
            &mut TokenCache::default(),
            &mut stopped,
            &ratios,
            "m",
            &text,
            &cancel,
        );
        assert_eq!(learned, 3.5);
    }
}
