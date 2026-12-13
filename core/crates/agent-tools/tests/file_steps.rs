//! The step each file tool shows, as `shared/fixtures/tools/file-steps.json` pins it for both runtimes. The files go
//! through an editor on disk that keeps checkpoint 7, as the app's does.

use std::path::Path;

use draggy_agent::agent_loop::{IdSource, ToolContext};
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::workspace::strip_verbatim;
use draggy_agent_tools::{EditorFiles, TextLookup, ToolGroup, WorkspaceContext};
use serde_json::{Map, Value, json};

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

struct Disk;

impl EditorFiles for Disk {
    fn can_read(&self) -> bool {
        true
    }

    fn can_write(&self) -> bool {
        true
    }

    fn read(&self, path: &Path) -> Result<String, String> {
        std::fs::read_to_string(path).map_err(|error| error.to_string())
    }

    fn write(&self, path: &Path, text: &str) -> Result<Option<i64>, String> {
        std::fs::write(path, text).map_err(|error| error.to_string())?;
        Ok(Some(7))
    }
}

const KEPT: [&str; 11] = [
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
];

#[test]
fn file_steps_read_as_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../shared/fixtures/tools/file-steps.json"
    ))
    .expect("the fixture");
    let runtime = tokio::runtime::Runtime::new().expect("a runtime");
    for case in fixture["cases"].as_array().expect("cases") {
        let input = &case["input"];
        let dir = tempfile::tempdir().expect("temp dir");
        let root = strip_verbatim(dir.path().canonicalize().expect("a real folder"));
        let path = input["args"]["path"].as_str().expect("a path");
        if let Some(file) = input["file"].as_str() {
            let at = root.join(path);
            std::fs::create_dir_all(at.parent().expect("a folder")).expect("folders");
            std::fs::write(at, file).expect("the file");
        }
        let mut group = FilesGroup::new(WorkspaceContext::new(
            root.clone(),
            runtime.handle().clone(),
        ))
        .with_editor(Some(Box::new(Disk)));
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
        group.run_outcome(tool, &input["args"], &mut ctx, &Keys);

        let root = root.display().to_string();
        let shown: Vec<Value> = steps
            .iter()
            .map(|step| {
                let all = serde_json::to_value(step).expect("a step");
                let mut kept: Map<String, Value> = KEPT
                    .iter()
                    .filter_map(|key| Some(((*key).to_owned(), all.get(*key)?.clone())))
                    .collect();
                if let Some(Value::String(path)) = kept.get_mut("filepath") {
                    *path = path.replacen(&root, "{root}", 1).replace('\\', "/");
                }
                if all.get("reason").is_some_and(|reason| reason != "") {
                    kept.insert("reason".to_owned(), json!(true));
                }
                Value::Object(kept)
            })
            .collect();
        assert_eq!(
            json!({ "steps": shown }),
            case["expected"],
            "{}",
            case["name"]
        );
    }
}
