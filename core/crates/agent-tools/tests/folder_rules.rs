//! The file tools hand over a deeper folder's `AGENTS.md` or `DRAGGY.md` the first time the turn touches that folder,
//! as `folderRules` in `app/src/tools/files.ts` does. The root file is already in the prompt and never repeated.

use std::path::Path;

use draggy_agent::agent_loop::{IdSource, ToolContext, ToolRuntime};
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::ToolRegistry;
use draggy_agent_tools::files::FilesGroup;
use draggy_agent_tools::workspace::{WorkspaceContext, strip_verbatim};
use serde_json::{Value, json};

struct Ids(usize);

impl IdSource for Ids {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }
}

fn call(registry: &mut ToolRegistry, name: &str, args: Value) -> String {
    let mut steps: Vec<SearchStep> = Vec::new();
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
    registry.run(name, &args, &mut ctx)
}

/// One turn's file tools over `root`.
fn turn(root: &Path, runtime: &tokio::runtime::Runtime) -> ToolRegistry {
    let root = strip_verbatim(std::fs::canonicalize(root).expect("a real folder"));
    ToolRegistry::new().with_group(FilesGroup::new(WorkspaceContext::new(
        root,
        runtime.handle().clone(),
    )))
}

const PKG_RULES: &str = "\n\nRULES FOR THIS FOLDER (pkg/AGENTS.md):\npkg rules";

#[test]
fn a_folders_rules_come_once_per_turn_and_the_root_file_never() {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let dir = tempfile::tempdir().expect("temp dir");
    let write = |path: &str, text: &str| {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folder");
        std::fs::write(path, text).expect("write");
    };
    write("AGENTS.md", "root rules");
    write("a.txt", "top");
    write("pkg/AGENTS.md", "  pkg rules\n");
    write("pkg/one.txt", "one");
    write("pkg/two.txt", "two");
    write("lib/x.txt", "x");
    write("lib/deep/DRAGGY.md", "deep rules");
    write("lib/deep/y.txt", "y");

    let mut registry = turn(dir.path(), &runtime);
    let top = call(&mut registry, "read_file", json!({ "path": "a.txt" }));
    assert!(top.ends_with(":\ntop"), "{top}");
    let lib = call(&mut registry, "read_file", json!({ "path": "lib/x.txt" }));
    assert!(
        lib.ends_with(":\nx"),
        "only the root file covers lib: {lib}"
    );

    let one = call(&mut registry, "read_file", json!({ "path": "pkg/one.txt" }));
    assert!(one.ends_with(&format!(":\none{PKG_RULES}")), "{one}");
    let two = call(&mut registry, "read_file", json!({ "path": "pkg/two.txt" }));
    assert!(two.ends_with(":\ntwo"), "given once per folder: {two}");
    let edited = call(
        &mut registry,
        "edit_file",
        json!({ "path": "pkg/one.txt", "find": "one", "replace": "uno" }),
    );
    assert!(
        edited.replace('\\', "/").ends_with("pkg/one.txt."),
        "{edited}"
    );

    let deep = call(
        &mut registry,
        "write_file",
        json!({ "path": "lib/deep/z.txt", "content": "z" }),
    );
    assert!(
        deep.ends_with(".\n\nRULES FOR THIS FOLDER (lib/deep/DRAGGY.md):\ndeep rules"),
        "{deep}"
    );

    let mut next = turn(dir.path(), &runtime);
    let again = call(&mut next, "read_file", json!({ "path": "pkg/two.txt" }));
    assert!(
        again.ends_with(&format!(":\ntwo{PKG_RULES}")),
        "a new turn hears them again: {again}"
    );
}
