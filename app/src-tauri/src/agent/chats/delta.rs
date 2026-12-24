//! What a running turn's snapshots add to the one the window has, so a long reply does not cross to it again for
//! every new word. `replyDelta.ts` puts them back together.

use serde::Serialize;
use serde_json::{Map, Value};

use super::super::events::EventBody;
use draggy_agent::resume::SearchStep;

/// A field shorter than this goes whole: naming what is kept would cost as much.
const SHORT_TEXT: usize = 64;

/// A text that keeps its first `keep` UTF-16 units, as JavaScript counts them, and goes on with `add`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct TextDelta {
    pub keep: usize,
    pub add: String,
}

/// The two texts of a reply, which change together.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
#[serde(rename_all = "camelCase")]
pub struct ReplyText {
    pub content: TextDelta,
    pub text_content: TextDelta,
}

/// The fields of one step that changed. A new step has all of its own in `set`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct StepDelta {
    pub index: usize,
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub set: Map<String, Value>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub grow: std::collections::BTreeMap<String, TextDelta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gone: Vec<String>,
}

/// The reply of one run as the window last heard it.
#[derive(Default)]
pub(super) struct Heard {
    /// How many deltas followed the last whole snapshot. None until one was sent.
    seq: Option<u64>,
    content: String,
    text_content: String,
    steps: Vec<SearchStep>,
}

impl Heard {
    /// The whole reply so far, for a window that missed a part. None before the first snapshot.
    pub(super) fn whole(&mut self) -> Option<EventBody> {
        self.seq = Some(self.seq.map(|_| 0)?);
        let steps = self.steps.clone();
        // A run heard only through its steps has no text here, and an empty one would wipe what the window shows.
        if self.content.is_empty() && self.text_content.is_empty() {
            return Some(EventBody::Steps { steps });
        }
        Some(EventBody::Patch {
            content: self.content.clone(),
            text_content: self.text_content.clone(),
            steps,
        })
    }

    /// What the window is sent for `body`: the first snapshot whole, then only what changed. Other events pass.
    pub(super) fn next(&mut self, body: &EventBody) -> EventBody {
        let (text, steps) = match body {
            EventBody::Patch {
                content,
                text_content,
                steps,
            } => (Some((content, text_content)), steps),
            EventBody::Steps { steps } => (None, steps),
            _ => return body.clone(),
        };
        let delta = self.seq.and_then(|seq| {
            Some(EventBody::Delta {
                seq: seq + 1,
                text: text.map(|(content, text_content)| ReplyText {
                    content: text_delta(&self.content, content),
                    text_content: text_delta(&self.text_content, text_content),
                }),
                step_count: steps.len(),
                steps: step_deltas(&self.steps, steps)?,
            })
        });
        self.seq = Some(if delta.is_some() {
            self.seq.unwrap_or_default() + 1
        } else {
            // The window starts over at a whole snapshot, so what it held before counts for nothing.
            self.content.clear();
            self.text_content.clear();
            0
        });
        if let Some((content, text_content)) = text {
            self.content.clone_from(content);
            self.text_content.clone_from(text_content);
        }
        self.steps.truncate(steps.len());
        for (index, step) in steps.iter().enumerate() {
            match self.steps.get_mut(index) {
                Some(held) if held == step => {}
                Some(held) => held.clone_from(step),
                None => self.steps.push(step.clone()),
            }
        }
        delta.unwrap_or_else(|| body.clone())
    }
}

fn text_delta(before: &str, after: &str) -> TextDelta {
    let mut kept = if after.starts_with(before) {
        before.len()
    } else {
        before
            .bytes()
            .zip(after.bytes())
            .take_while(|(old, new)| old == new)
            .count()
    };
    while !after.is_char_boundary(kept) {
        kept -= 1;
    }
    let (kept, add) = after.split_at(kept);
    TextDelta {
        keep: kept.encode_utf16().count(),
        add: add.to_owned(),
    }
}

/// None when a step cannot be written as an object, and the snapshot has to go whole.
fn step_deltas(before: &[SearchStep], after: &[SearchStep]) -> Option<Vec<StepDelta>> {
    after
        .iter()
        .enumerate()
        .filter(|(index, step)| before.get(*index) != Some(step))
        .map(|(index, step)| step_delta(index, before.get(index), step))
        .collect()
}

fn step_delta(index: usize, before: Option<&SearchStep>, after: &SearchStep) -> Option<StepDelta> {
    let mut held = match before {
        Some(step) => fields(step)?,
        None => Map::new(),
    };
    let mut delta = StepDelta {
        index,
        set: Map::new(),
        grow: std::collections::BTreeMap::new(),
        gone: Vec::new(),
    };
    for (name, value) in fields(after)? {
        let old = held.remove(&name);
        if old.as_ref() == Some(&value) {
            continue;
        }
        if let (Some(Value::String(old)), Value::String(new)) = (&old, &value)
            && new.len() >= SHORT_TEXT
        {
            let grown = text_delta(old, new);
            if grown.keep > 0 {
                delta.grow.insert(name, grown);
                continue;
            }
        }
        delta.set.insert(name, value);
    }
    delta.gone = held.into_iter().map(|(name, _)| name).collect();
    Some(delta)
}

fn fields(step: &SearchStep) -> Option<Map<String, Value>> {
    match serde_json::to_value(step) {
        Ok(Value::Object(fields)) => Some(fields),
        _ => None,
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// The window's half, so the tests of whole turns read what the window ends up with.
    #[derive(Default)]
    pub(in super::super) struct Window {
        seq: Option<u64>,
        content: String,
        text_content: String,
        steps: Vec<Map<String, Value>>,
    }

    fn joined(held: &str, delta: &TextDelta) -> String {
        let kept: Vec<u16> = held.encode_utf16().take(delta.keep).collect();
        String::from_utf16(&kept).expect("whole characters") + &delta.add
    }

    fn whole(steps: &[SearchStep]) -> Vec<Map<String, Value>> {
        let step_fields = steps.iter().map(|step| fields(step).expect("an object"));
        step_fields.collect()
    }

    impl Window {
        pub(in super::super) fn read(&mut self, body: &EventBody) -> EventBody {
            match body {
                EventBody::Patch {
                    content,
                    text_content,
                    steps,
                } => {
                    *self = Self {
                        seq: Some(0),
                        content: content.clone(),
                        text_content: text_content.clone(),
                        steps: whole(steps),
                    };
                    body.clone()
                }
                EventBody::Steps { steps } => {
                    *self = Self {
                        seq: Some(0),
                        steps: whole(steps),
                        ..Self::default()
                    };
                    body.clone()
                }
                EventBody::Delta {
                    seq,
                    text,
                    step_count,
                    steps,
                } => {
                    assert_eq!(Some(*seq), self.seq.map(|held| held + 1), "a missed delta");
                    self.seq = Some(*seq);
                    self.steps.resize(*step_count, Map::new());
                    for delta in steps {
                        let step = &mut self.steps[delta.index];
                        step.extend(delta.set.clone());
                        for (name, grown) in &delta.grow {
                            let text = joined(step[name].as_str().expect("a text"), grown);
                            step.insert(name.clone(), text.into());
                        }
                        step.retain(|name, _| !delta.gone.contains(name));
                    }
                    let steps = serde_json::from_value(json(&self.steps)).expect("steps");
                    let Some(text) = text else {
                        return EventBody::Steps { steps };
                    };
                    self.content = joined(&self.content, &text.content);
                    self.text_content = joined(&self.text_content, &text.text_content);
                    EventBody::Patch {
                        content: self.content.clone(),
                        text_content: self.text_content.clone(),
                        steps,
                    }
                }
                _ => body.clone(),
            }
        }
    }

    fn json(value: &impl Serialize) -> Value {
        serde_json::to_value(value).expect("json")
    }

    fn body_of(snapshot: &Value) -> EventBody {
        let steps = serde_json::from_value(snapshot["steps"].clone()).expect("steps");
        let text = |name: &str| snapshot[name].as_str().map(str::to_owned);
        match (text("content"), text("textContent")) {
            (Some(content), Some(text_content)) => EventBody::Patch {
                content,
                text_content,
                steps,
            },
            _ => EventBody::Steps { steps },
        }
    }

    /// `replyDelta.test.ts` reads the same file the other way: `sent` in, `snapshot` out.
    #[test]
    fn each_snapshot_is_sent_as_the_shared_fixture_says() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../shared/fixtures/agentevents/reply-deltas.json"
        ))
        .expect("the fixture");
        for case in fixture["cases"].as_array().expect("cases") {
            let mut heard = Heard::default();
            let mut window = Window::default();
            for event in case["events"].as_array().expect("events") {
                let body = body_of(&event["snapshot"]);
                let sent = if event["resend"] == true {
                    heard.whole().expect("a reply")
                } else {
                    heard.next(&body)
                };
                assert_eq!(json(&sent), event["sent"], "{}", case["name"]);
                assert_eq!(window.read(&sent), body, "{}", case["name"]);
            }
        }
    }

    #[test]
    fn a_long_reply_costs_the_window_only_its_new_words() {
        let mut heard = Heard::default();
        let mut content = "word ".repeat(20_000);
        let thought = SearchStep {
            kind: "thinking".to_owned(),
            content: Some("thought ".repeat(20_000)),
            ..SearchStep::default()
        };
        for round in 0..3 {
            content.push_str("more ");
            let sent = heard.next(&EventBody::Patch {
                content: content.clone(),
                text_content: content.clone(),
                steps: vec![thought.clone()],
            });
            let size = json(&sent).to_string().len();
            assert_eq!(size < 300, round > 0, "{size} bytes in round {round}");
        }
    }
}
