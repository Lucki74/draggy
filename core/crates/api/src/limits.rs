//! The limits a client sets on a reply. The agent takes none of them, so agent mode applies them here.

use serde_json::Value;

/// Why a reply ended, in the words of a chat completion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Finish {
    /// The model was done, or reached a stop sequence.
    #[default]
    Stop,
    /// The reply was cut off.
    Length,
}

impl Finish {
    pub fn as_str(self) -> &'static str {
        match self {
            Finish::Stop => "stop",
            Finish::Length => "length",
        }
    }
}

/// Characters counted as one token where the model's tokenizer is not asked.
const CHARS_PER_TOKEN: usize = 4;

/// A rough token count of `chars` characters.
pub(crate) fn estimate_tokens(chars: usize) -> u64 {
    chars.div_ceil(CHARS_PER_TOKEN) as u64
}

/// Cuts a reply at the first stop sequence, or once it is as long as the client allows.
#[derive(Debug, Clone, Default)]
pub(crate) struct Limits {
    stop: Vec<String>,
    /// Characters that may still go out.
    left: Option<usize>,
    /// Text that could still turn into a stop sequence.
    held: String,
    cut: Option<Finish>,
}

impl Limits {
    /// The limits a chat completion body asks for.
    pub(crate) fn of(body: &Value) -> Self {
        let stop = match body.get("stop") {
            Some(Value::String(one)) => vec![one.clone()],
            Some(Value::Array(many)) => many
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect(),
            _ => Vec::new(),
        };
        let tokens = ["max_completion_tokens", "max_tokens"]
            .iter()
            .find_map(|key| body.get(key).and_then(Value::as_u64))
            .filter(|tokens| *tokens > 0);
        Self {
            stop: stop.into_iter().filter(|text| !text.is_empty()).collect(),
            left: tokens.map(|tokens| {
                usize::try_from(tokens)
                    .unwrap_or(usize::MAX)
                    .saturating_mul(CHARS_PER_TOKEN)
            }),
            ..Self::default()
        }
    }

    /// Takes the next piece of a reply and returns what may go out now.
    pub(crate) fn push(&mut self, text: &str) -> String {
        if self.cut.is_some() {
            return String::new();
        }
        self.held.push_str(text);
        if let Some((at, _)) = find_stop(&self.held, &self.stop) {
            self.held.truncate(at);
            self.cut = Some(Finish::Stop);
            return self.rest();
        }
        let ready = settled(&self.held, &self.stop);
        let ready = self.held.drain(..ready).collect();
        self.within(ready)
    }

    /// What was held back, once no more text comes.
    pub(crate) fn rest(&mut self) -> String {
        let held = std::mem::take(&mut self.held);
        self.within(held)
    }

    /// Why the reply was cut, once it was.
    pub(crate) fn cut(&self) -> Option<Finish> {
        self.cut
    }

    fn within(&mut self, mut text: String) -> String {
        let Some(left) = self.left else {
            return text;
        };
        let count = text.chars().count();
        if count > left {
            let end = text
                .char_indices()
                .nth(left)
                .map_or(text.len(), |(at, _)| at);
            text.truncate(end);
            self.held.clear();
            self.cut = Some(Finish::Length);
        }
        self.left = Some(left.saturating_sub(count));
        text
    }
}

/// The first stop sequence found in `text`: where it starts and which one it is.
pub(crate) fn find_stop<'a>(text: &str, stop: &'a [String]) -> Option<(usize, &'a str)> {
    stop.iter()
        .filter_map(|seq| text.find(seq.as_str()).map(|at| (at, seq.as_str())))
        .min_by_key(|(at, _)| *at)
}

/// How many bytes of `text` can no longer be part of a stop sequence.
pub(crate) fn settled(text: &str, stop: &[String]) -> usize {
    text.char_indices()
        .map(|(at, _)| at)
        .find(|&at| stop.iter().any(|seq| seq.starts_with(&text[at..])))
        .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cut(body: Value, pieces: &[&str]) -> (String, Option<Finish>) {
        let mut limits = Limits::of(&body);
        let mut out: String = pieces.iter().map(|piece| limits.push(piece)).collect();
        out.push_str(&limits.rest());
        (out, limits.cut())
    }

    #[test]
    fn a_stop_sequence_split_across_pieces_ends_the_text_before_it() {
        let body = json!({"stop": ["END", ""]});
        assert_eq!(
            cut(body.clone(), &["one E", "ND two"]),
            ("one ".to_owned(), Some(Finish::Stop))
        );
        assert_eq!(cut(body, &["one E", "N"]), ("one EN".to_owned(), None));
    }

    #[test]
    fn the_token_limit_counts_characters_and_never_splits_one() {
        let body = json!({"max_tokens": 1});
        assert_eq!(cut(body.clone(), &["éé", "éé"]), ("éééé".to_owned(), None));
        assert_eq!(
            cut(body, &["éé", "ééé"]),
            ("éééé".to_owned(), Some(Finish::Length))
        );
    }

    #[test]
    fn a_stop_sequence_past_the_token_limit_still_reads_as_cut_off() {
        let body = json!({"max_completion_tokens": 1, "max_tokens": 9, "stop": "END"});
        assert_eq!(
            cut(body, &["12345END"]),
            ("1234".to_owned(), Some(Finish::Length))
        );
    }

    #[test]
    fn no_limits_change_nothing() {
        let body = json!({"stop": null, "max_tokens": null, "max_completion_tokens": 0});
        assert_eq!(cut(body, &["a", "b"]), ("ab".to_owned(), None));
    }
}
