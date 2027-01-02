//! What language servers say about the files the agent changed, as `lspCheck` in `app/src/tools/files.ts` asks it.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use draggy_lsp::{Check, MAX_REPORTED, Manager};
use tokio::runtime::Handle;

/// What the servers found in some files: a report, whether this computer has a server for them, and whether it
/// answered for every one.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    pub report: Option<String>,
    pub covered: bool,
    pub answered: bool,
}

/// Checks files after an edit and for `lsp_diagnostics`.
pub trait Diagnostics: Send + Sync {
    fn check(&self, paths: &[PathBuf], timeout: Duration) -> Found;
}

/// The app's language servers for one project folder.
pub struct LspDiagnostics {
    pub manager: Arc<Manager>,
    pub root: PathBuf,
    pub runtime: Handle,
    /// The sandbox is on, so servers that run the project's own code stay off this computer.
    pub sandboxed: bool,
    /// Warnings are reported as well as errors.
    pub warnings: bool,
}

impl Diagnostics for LspDiagnostics {
    fn check(&self, paths: &[PathBuf], timeout: Duration) -> Found {
        check(
            &self.manager,
            &self.root,
            &self.runtime,
            paths,
            Check {
                sandboxed: self.sandboxed,
                timeout,
            },
            self.warnings,
        )
    }
}

/// Reads each file and asks its server, as the `lsp:check` channel does for the web loop.
pub fn check(
    manager: &Manager,
    root: &Path,
    runtime: &Handle,
    paths: &[PathBuf],
    check: Check,
    warnings: bool,
) -> Found {
    crate::web::block_on(runtime, found(manager, root, paths, check, warnings))
}

/// `check` for a caller already on the runtime.
pub async fn found(
    manager: &Manager,
    root: &Path,
    paths: &[PathBuf],
    check: Check,
    warnings: bool,
) -> Found {
    let mut files = Vec::new();
    for path in paths {
        if !manager.covers(path, check.sandboxed) {
            continue;
        }
        if let Ok(text) = tokio::fs::read_to_string(path).await {
            files.push((path.clone(), text));
        }
    }
    if files.is_empty() {
        return Found::default();
    }
    let found = manager.check(root, &files, check).await;
    Found {
        report: draggy_lsp::report(&found.diagnostics, root, warnings, MAX_REPORTED),
        covered: true,
        answered: found.unanswered.is_empty(),
    }
}

/// What an edit's result gains: the heading and the report, a note that nothing was checked, or nothing.
pub fn edit_suffix(found: &Found) -> String {
    match &found.report {
        Some(report) => format!("\n\n{}\n{report}", draggy_lsp::EDIT_HEADING),
        None if found.covered && !found.answered => {
            format!("\n\n{}", draggy_lsp::EDIT_NOT_CHECKED)
        }
        None => String::new(),
    }
}

/// `lsp_diagnostics`'s answer for one file.
pub fn tool_text(path: &Path, found: &Found) -> String {
    let path = path.display();
    match (&found.report, found.covered) {
        (Some(report), _) => format!("TOOL RESULT (lsp_diagnostics):\n{report}"),
        (None, true) if !found.answered => format!(
            "TOOL RESULT (lsp_diagnostics): Not checked. The language server did not answer for {path}, so it may still have problems."
        ),
        (None, true) => format!("TOOL RESULT (lsp_diagnostics): No problems reported in {path}."),
        (None, false) => format!(
            "TOOL RESULT (lsp_diagnostics): No language server checks {path} on this computer."
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn answers_read_as_the_shared_fixture_says() {
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../shared/fixtures/tools/lsp-diagnostics.json"
        ))
        .expect("the fixture");
        for case in fixture["cases"].as_array().expect("cases") {
            let input = &case["input"]["found"];
            let found = Found {
                report: input["report"].as_str().map(str::to_owned),
                covered: input["covered"] == true,
                answered: input["answered"] == true,
            };
            let path = Path::new(case["input"]["path"].as_str().expect("a path"));
            assert_eq!(
                json!({ "tool": tool_text(path, &found), "edit": edit_suffix(&found) }),
                case["expected"],
                "{}",
                case["name"]
            );
        }
    }
}
