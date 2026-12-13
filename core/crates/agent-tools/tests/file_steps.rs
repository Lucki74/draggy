//! The step and result each file tool gives for the main process's answer, as
//! `shared/fixtures/tools/file-steps.json` pins them for both runtimes.

use std::path::PathBuf;

use draggy_agent::agent_loop::{IdSource, ToolContext};
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::{EnglishText, FileChannels, TextLookup, ToolGroup, WorkspaceContext};
use serde_json::{Map, Value, json};

const ROOT: &str = "/project";

struct Ids(usize);

impl IdSource for Ids {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }
}

struct Keys;

impl TextLookup for Keys {
    fn text(&self, key: &str) -> String {
        key.to_owned()
    }
}

/// Answers every call with the case's reply.
struct Replying(Value);

impl FileChannels for Replying {
    fn read(&self, _: &str) -> Value {
        self.0.clone()
    }

    fn write(&self, _: &str, _: &str) -> Value {
        self.0.clone()
    }

    fn edit(&self, _: &str, _: &str, _: &str, _: i64) -> Value {
        self.0.clone()
    }
}

const KEPT: [&str; 12] = [
    "type",
    "content",
    "isComplete",
    "filename",
    "filepath",
    "lines",
    "fileContent",
    "change",
    "checkpointId",
    "before",
    "after",
    "reason",
];

fn with(value: &Value, from: &str, to: &str) -> Value {
    serde_json::from_str(&value.to_string().replace(from, to)).expect("json")
}

#[test]
fn file_steps_read_as_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../shared/fixtures/tools/file-steps.json"
    ))
    .expect("the fixture");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    for case in fixture["cases"].as_array().expect("cases") {
        let input = &case["input"];
        let reply = with(&input["reply"], "{root}", ROOT);
        let mut group = FilesGroup::new(WorkspaceContext::new(
            PathBuf::from(ROOT),
            runtime.handle().clone(),
        ))
        .with_channels(Box::new(Replying(reply)));
        let mut steps = Vec::new();
        let mut ids = Ids(0);
        let cancel = CancelSignal::new();
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
        };
        let tool = input["tool"].as_str().expect("a tool");
        let text = group
            .run_outcome(tool, &input["args"], &mut ctx, &Keys)
            .text;
        let shown: Vec<Value> = steps
            .iter()
            .map(|step| {
                let all = serde_json::to_value(step).expect("a step");
                let kept: Map<String, Value> = KEPT
                    .iter()
                    .filter_map(|key| Some(((*key).to_owned(), all.get(*key)?.clone())))
                    .collect();
                Value::Object(kept)
            })
            .collect();
        assert_eq!(
            with(&json!({ "steps": shown, "text": text }), ROOT, "{root}"),
            case["expected"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn file_steps_read_in_the_app_s_english_without_the_app() {
    let translations = include_str!("../../../../app/src/translations.ts");
    for key in [
        "readingFile",
        "readFile",
        "savingFile",
        "wroteFile",
        "createdFile",
    ] {
        let english = translations
            .lines()
            .find_map(|line| {
                line.trim()
                    .strip_prefix(&format!("{key}: \""))?
                    .strip_suffix("\",")
            })
            .unwrap_or_else(|| panic!("no English for {key}"));
        assert_eq!(EnglishText.text(key), english, "{key}");
    }
}
