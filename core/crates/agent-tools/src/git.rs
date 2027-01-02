//! `git_status` and `git_diff` from `app/src/tools/git.ts`, read-only, over `draggy_tools::git::Git`.

use std::path::Path;

use draggy_agent::agent_loop::ToolContext;
use draggy_tools::git::{FileChange, Git, Kind, RepoState, Status, describe_changes};
use serde_json::Value;

use crate::registry::{ConcurrentGroup, TextLookup, ToolGroup, ToolOutcome};
use crate::spec::{ToolSpec, parse_specs};
use crate::web::block_on;
use crate::workspace::{WorkspaceContext, flag, text};

pub struct GitGroup {
    specs: Vec<ToolSpec>,
    workspace: WorkspaceContext,
    git: Git,
}

impl GitGroup {
    pub fn new(workspace: WorkspaceContext) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/git.json")),
            workspace,
            git: Git::default(),
        }
    }

    fn status(&self) -> Result<String, String> {
        let root = &self.workspace.root;
        match block_on(&self.workspace.runtime, self.git.status(root)) {
            Ok(RepoState::NoGit) => {
                Err("TOOL RESULT (git_status): Git is not installed on this computer.".to_owned())
            }
            Ok(RepoState::NotRepo) => Err(
                "TOOL RESULT (git_status): This project folder is not a git repository.".to_owned(),
            ),
            Ok(RepoState::Repo { status, .. }) => Ok(format!(
                "TOOL RESULT (git_status):\n{}",
                describe_status(&status)
            )),
            Err(error) => Err(format!(
                "TOOL RESULT (git_status): Git could not read the repository: {error}"
            )),
        }
    }

    /// The diff of a path or the whole project. `untracked` is not offered by the core diff, so it is ignored.
    fn diff(&self, args: &Value) -> Result<String, String> {
        let target = text(args, "path").trim();
        let staged = flag(args, "staged");
        let scope = self.workspace.guard.scope(&self.workspace.root);
        let allow = |path: &Path| scope.allows(path);
        let read = self.git.diff(&self.workspace.root, target, staged, allow);
        let diff = match block_on(&self.workspace.runtime, read) {
            Ok(diff) => diff,
            Err(error) => return Err(format!("TOOL RESULT (git_diff): {error}")),
        };
        let mut notes = Vec::new();
        if diff.truncated {
            notes.push(
                "The diff was too long and has been cut short; ask for one file at a time."
                    .to_owned(),
            );
            if !diff.changes.is_empty() {
                notes.push(describe_changes(&diff.changes));
            }
        }
        if diff.skipped > 0 {
            notes.push(format!(
                "{} changed file(s) were left out because they hold credentials. Do not try to read them another way.",
                diff.skipped
            ));
        }
        let notes = notes.join("\n");
        if diff.diff.is_empty() {
            let staged = if staged { "staged " } else { "" };
            let place = if target.is_empty() {
                String::new()
            } else {
                format!(" in {target}")
            };
            let notes = if notes.is_empty() {
                notes
            } else {
                format!("\n{notes}")
            };
            return Ok(format!(
                "TOOL RESULT (git_diff): No {staged}changes{place}.{notes}"
            ));
        }
        let notes = if notes.is_empty() {
            notes
        } else {
            format!("\n\n{notes}")
        };
        Ok(format!("TOOL RESULT (git_diff):\n{}{notes}", diff.diff))
    }
}

/// `describeStatus` in src/tools/git.ts: the branch, its upstream, and one line per changed file.
fn describe_status(status: &Status) -> String {
    let place = if status.detached {
        "Not on a branch (detached HEAD).".to_owned()
    } else {
        format!(
            "On branch {}.",
            status.branch.as_deref().unwrap_or("(unknown)")
        )
    };
    let tracking = match &status.upstream {
        Some(upstream) => format!(
            " Tracking {upstream}: {} ahead, {} behind.",
            status.ahead, status.behind
        ),
        None => " No upstream branch.".to_owned(),
    };
    if status.files.is_empty() {
        return format!("{place}{tracking}\nThe working tree is clean.");
    }
    let listed: Vec<String> = status.files.iter().map(describe_change).collect();
    let more = if status.truncated {
        "\n(More files changed than are listed here.)"
    } else {
        ""
    };
    format!(
        "{place}{tracking}\n{} changed:\n{}{more}",
        status.files.len(),
        listed.join("\n")
    )
}

/// One changed file: its letter, its path and how far it is staged.
fn describe_change(change: &FileChange) -> String {
    let letter = change.kind.letter();
    let kind = match change.kind {
        Kind::Modified => "modified",
        Kind::Added => "added",
        Kind::Deleted => "deleted",
        Kind::Renamed => "renamed",
        Kind::Untracked => "untracked",
        Kind::Conflicted => "conflicted",
    };
    let place = match &change.from {
        Some(from) => format!("{from} -> {}", change.path),
        None => change.path.clone(),
    };
    let state = if change.kind == Kind::Untracked {
        "untracked"
    } else if change.staged && change.unstaged {
        "staged, with more changes not staged"
    } else if change.staged {
        "staged"
    } else {
        "not staged"
    };
    format!("{letter} {place} ({kind}, {state})")
}

impl ToolGroup for GitGroup {
    fn group(&self) -> &'static str {
        "git"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.run_outcome(name, args, ctx, text).text
    }

    fn run_outcome(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        self.run_concurrent(name, args, ctx, text)
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        Some(self)
    }
}

impl ConcurrentGroup for GitGroup {
    fn is_concurrent(&self, _name: &str) -> bool {
        true
    }

    fn run_concurrent(
        &self,
        name: &str,
        args: &Value,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> ToolOutcome {
        match name {
            "git_status" => self.status(),
            _ => self.diff(args),
        }
        .into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_status_reads_like_the_app_writes_it() {
        let status = Status {
            branch: Some("main".to_owned()),
            upstream: Some("origin/main".to_owned()),
            ahead: 2,
            files: vec![FileChange {
                path: "src/a.rs".to_owned(),
                from: None,
                kind: Kind::Modified,
                staged: true,
                unstaged: true,
            }],
            ..Status::default()
        };
        assert_eq!(
            describe_status(&status),
            "On branch main. Tracking origin/main: 2 ahead, 0 behind.\n1 changed:\nM src/a.rs (modified, staged, with more changes not staged)"
        );
    }
}
