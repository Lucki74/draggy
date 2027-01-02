//! The step and result each file tool gives for the main process's answer, as
//! `shared/fixtures/tools/file-steps.json` pins them for both runtimes.

use std::path::PathBuf;
use std::sync::Mutex;

use draggy_agent::agent_loop::{IdSource, ToolContext};
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::{
    Diagnostics, EnglishText, FileChannels, Found, TextLookup, ToolGroup, WorkspaceContext,
};
use serde_json::{Map, Value, json};

const ROOT: &str = "/project";

/// The language servers' report a case gives for every changed file.
struct Fixed(String);

impl Diagnostics for Fixed {
    fn check(&self, _paths: &[PathBuf], _timeout: std::time::Duration) -> Found {
        Found {
            report: Some(self.0.clone()),
            covered: true,
            answered: true,
        }
    }
}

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

/// Answers every call with the case's reply, and keeps what it was asked.
struct Replying {
    reply: Value,
    asked: Mutex<Value>,
}

impl Replying {
    fn answer(&self, request: Value) -> Value {
        *self.asked.lock().expect("asked") = request;
        self.reply.clone()
    }
}

impl FileChannels for Replying {
    fn workspace(&self) -> &str {
        "w1"
    }

    fn read(&self, target: &str) -> Value {
        self.answer(json!({"path": target}))
    }

    fn read_lines(&self, target: &str, start: u64, count: Option<u64>) -> Value {
        let mut request = json!({"path": target, "start": start});
        if let Some(count) = count {
            request["count"] = json!(count);
        }
        self.answer(request)
    }

    fn write(&self, target: &str, contents: &str) -> Value {
        self.answer(json!({"path": target, "contents": contents}))
    }

    fn edit(&self, target: &str, find: &str, replace: &str, expected: f64) -> Value {
        // A whole count reads as the integer JavaScript sends.
        let expected = if expected.fract() == 0.0 {
            json!(expected as i64)
        } else {
            json!(expected)
        };
        self.answer(json!({"path": target, "find": find, "replace": replace, "expected": expected}))
    }
}

/// The channel the case's reply answers from, shared with the test that reads what it was asked.
struct Shared(std::sync::Arc<Replying>);

impl FileChannels for Shared {
    fn workspace(&self) -> &str {
        self.0.workspace()
    }

    fn read(&self, target: &str) -> Value {
        self.0.read(target)
    }

    fn read_lines(&self, target: &str, start: u64, count: Option<u64>) -> Value {
        self.0.read_lines(target, start, count)
    }

    fn write(&self, target: &str, contents: &str) -> Value {
        self.0.write(target, contents)
    }

    fn edit(&self, target: &str, find: &str, replace: &str, expected: f64) -> Value {
        self.0.edit(target, find, replace, expected)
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
        let channel = std::sync::Arc::new(Replying {
            reply: with(&input["reply"], "{root}", ROOT),
            asked: Mutex::new(Value::Null),
        });
        let mut group = FilesGroup::new(WorkspaceContext::new(
            PathBuf::from(ROOT),
            runtime.handle().clone(),
        ))
        .with_channels(Box::new(Shared(std::sync::Arc::clone(&channel))));
        if let Some(report) = input["diagnostics"].as_str() {
            group = group.with_diagnostics(std::sync::Arc::new(Fixed(report.to_owned())));
        }
        let mut steps = Vec::new();
        let mut ids = Ids(0);
        let cancel = CancelSignal::new();
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: None,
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
        let request = channel.asked.lock().expect("asked").clone();
        assert_eq!(
            with(
                &json!({ "request": request, "steps": shown, "text": text }),
                ROOT,
                "{root}"
            ),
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

/// `files.ts` pushes its row and syncs it, then patches it once the main process answers and syncs again, so the window
/// sees the row running and then done, and the row's time ends at the answer, not when the call returns.
#[test]
fn each_file_tool_shows_its_row_running_and_then_done() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let dir = tempfile::tempdir().expect("a folder");
    for (tool, args) in [
        ("read_file", json!({"path": "notes.txt"})),
        ("write_file", json!({"path": "notes.txt", "content": "hi"})),
        (
            "edit_file",
            json!({"path": "notes.txt", "find": "a", "replace": "b"}),
        ),
    ] {
        let channel = Replying {
            reply: json!({"success": true, "path": "notes.txt", "text": "a", "created": true}),
            asked: Mutex::new(Value::Null),
        };
        let mut group = FilesGroup::new(WorkspaceContext::new(
            dir.path().to_path_buf(),
            runtime.handle().clone(),
        ))
        .with_channels(Box::new(channel));
        let mut shown: Vec<Option<bool>> = Vec::new();
        let mut show = |steps: &mut Vec<_>| {
            let steps: &mut Vec<draggy_agent::resume::SearchStep> = steps;
            shown.push(steps.last().and_then(|step| step.is_complete));
        };
        let (mut steps, mut ids, cancel) = (Vec::new(), Ids(0), CancelSignal::new());
        let mut ctx = ToolContext {
            steps: &mut steps,
            ids: &mut ids,
            cancel: &cancel,
            plan: None,
            images: Vec::new(),
            show: Some(&mut show),
        };
        group.run_outcome(tool, &args, &mut ctx, &Keys);
        assert_eq!(shown, [Some(false), Some(true)], "{tool}");
    }
}

/// The question about a write or an edit carries what it would change, and the workspace to read the file in.
#[test]
fn a_write_and_an_edit_say_what_they_would_change() {
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    let dir = tempfile::tempdir().expect("a folder");
    let group = || {
        FilesGroup::new(WorkspaceContext::new(
            dir.path().to_path_buf(),
            runtime.handle().clone(),
        ))
    };
    let asking = group().with_channels(Box::new(Replying {
        reply: Value::Null,
        asked: Mutex::new(Value::Null),
    }));
    let write = json!({"path": "notes.txt", "content": "hi"});
    assert_eq!(
        asking.file_change("write_file", &write),
        Some(json!({"workspaceId": "w1", "text": "hi"}))
    );
    let edit = json!({"path": "notes.txt", "find": "a", "replace": "b", "expected": 2});
    assert_eq!(
        asking.file_change("edit_file", &edit),
        Some(json!({"workspaceId": "w1", "find": "a", "text": "b", "times": 2.0}))
    );
    assert_eq!(asking.file_change("read_file", &write), None);
    assert_eq!(group().file_change("write_file", &write), None);
}
