//! A git worktree per task: one branch and one folder under `.draggy/worktrees/<id>`, so several Code sessions and
//! subagents edit one repository without touching each other's files. A lock file keeps two sessions out of the
//! same worktree, and a finished task merges back into the branch it started from.

use std::fs::{self, OpenOptions};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::git::{Git, GitRun, GitRunner, LIST_CONFIG_HOOKS, RepoState, SAFE_FLAGS, hooks_off};

/// Where task worktrees live, relative to the repository's top folder.
pub const WORKTREES_DIR: &str = ".draggy/worktrees";
/// The branch prefix of every task worktree.
pub const BRANCH_PREFIX: &str = "draggy/";

/// One task worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskWorktree {
    pub id: String,
    pub path: PathBuf,
    pub branch: String,
    /// The branch the task started from and merges back into.
    pub base_branch: String,
    /// The commit the task started from.
    pub base_commit: String,
    /// The command that restores ignored dependencies such as `node_modules`, when the project has one.
    #[serde(default)]
    pub install: Option<String>,
}

impl TaskWorktree {
    /// The repository's top folder, three levels above the worktree.
    pub fn top(&self) -> PathBuf {
        self.path
            .ancestors()
            .nth(3)
            .map_or_else(PathBuf::new, Path::to_path_buf)
    }
}

/// A task id from a label: its words in lowercase joined by dashes, then `salt` in hex so two tasks never clash.
pub fn task_id(label: &str, salt: u32) -> String {
    let mut slug = String::new();
    for ch in label.chars().flat_map(char::to_lowercase) {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
        if slug.len() >= 36 {
            break;
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "task" } else { slug };
    format!("{slug}-{:04x}", salt & 0xffff)
}

/// How a finished task lands on its base branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeMode {
    FastForward,
    Squash,
}

/// What a merge back did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "camelCase")]
pub enum MergeOutcome {
    /// The base branch now holds the task's work.
    Merged { commit: String },
    /// The task changed nothing, so there was nothing to merge.
    Nothing,
    /// The squash stopped on conflicts, left in the repository's working tree for the diff view.
    Conflicts { files: Vec<String> },
}

/// What a task holds that is nowhere else, so removing it would lose that work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct PendingWork {
    /// Changed or new files no commit holds.
    pub uncommitted: bool,
    /// Commits the base branch does not have.
    pub unmerged: bool,
}

/// A worktree call that failed, with git's own words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeError(pub String);

impl std::fmt::Display for WorktreeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for WorktreeError {}

type Result<T> = std::result::Result<T, WorktreeError>;

/// A task id names a folder and a branch, so only lowercase letters, digits and dashes, at most 48 of them.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 48
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// The install command a fresh worktree needs, from the lock file the project keeps.
pub fn install_command(root: &Path) -> Option<String> {
    let has = |name: &str| root.join(name).is_file();
    let command = if has("pnpm-lock.yaml") {
        "pnpm install"
    } else if has("yarn.lock") {
        "yarn install"
    } else if has("bun.lockb") || has("bun.lock") {
        "bun install"
    } else if has("package-lock.json") || has("package.json") {
        "npm install"
    } else if has("uv.lock") {
        "uv sync"
    } else if has("poetry.lock") {
        "poetry install"
    } else {
        return None;
    };
    Some(command.to_string())
}

/// Paths of a `-z` listing.
fn listed_paths(listing: &str) -> impl Iterator<Item = &str> {
    listing.split('\0').filter(|path| !path.is_empty())
}

/// Whether two paths cannot both change apart: the same file, or one a folder of the other.
fn overlaps(one: &str, other: &str) -> bool {
    let inside = |path: &str, folder: &str| {
        path.strip_prefix(folder)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    };
    inside(one, other) || inside(other, one)
}

/// A path as a disk that ignores case sees it. Through upper case first, as letters such as ς and ſ only meet there.
fn without_case(path: &str) -> String {
    path.chars()
        .flat_map(char::to_uppercase)
        .flat_map(char::to_lowercase)
        .collect()
}

/// `merge.autoStash` would put staged changes back unstaged.
const NO_AUTOSTASH: [&str; 2] = ["-c", "merge.autoStash=false"];

/// Runs git commands for task worktrees.
pub struct Worktrees<R: GitRunner> {
    runner: R,
}

impl<R: GitRunner + Sync> Worktrees<R> {
    pub fn new(runner: R) -> Self {
        Self { runner }
    }

    async fn git(&self, cwd: &Path, args: &[&str]) -> GitRun {
        let args = SAFE_FLAGS.iter().chain(args).map(|arg| (*arg).to_string());
        self.runner.run(&args.collect::<Vec<_>>(), cwd).await
    }

    /// Runs a call that writes, with the hooks the repository's config defines switched off first.
    async fn git_without_hooks(&self, cwd: &Path, args: &[&str]) -> GitRun {
        let listed = self.git(cwd, &LIST_CONFIG_HOOKS).await;
        match hooks_off(listed) {
            Ok(off) => {
                let off = off.iter().map(String::as_str);
                self.git(cwd, &off.chain(args.iter().copied()).collect::<Vec<_>>())
                    .await
            }
            Err(failed) => failed,
        }
    }

    /// Runs git and returns its trimmed output, or its error as the failure.
    async fn ok(&self, cwd: &Path, args: &[&str]) -> Result<String> {
        Self::output(self.git(cwd, args).await, args)
    }

    /// `ok` for a call that writes.
    async fn write(&self, cwd: &Path, args: &[&str]) -> Result<String> {
        Self::output(self.git_without_hooks(cwd, args).await, args)
    }

    fn output(run: GitRun, args: &[&str]) -> Result<String> {
        if run.missing {
            return Err(WorktreeError("Git is not installed.".into()));
        }
        if run.code != 0 {
            let said = if run.stderr.trim().is_empty() {
                &run.stdout
            } else {
                &run.stderr
            };
            // The command comes after any `-c` pairs.
            let command = args.chunks(2).find(|pair| pair[0] != "-c");
            return Err(WorktreeError(format!(
                "git {} failed: {}",
                command.map_or("", |pair| pair[0]),
                said.trim()
            )));
        }
        Ok(run.stdout.trim().to_string())
    }

    /// The repository's top folder, as git spells it.
    pub async fn top(&self, folder: &Path) -> Result<PathBuf> {
        self.ok(folder, &["rev-parse", "--show-toplevel"])
            .await
            .map(PathBuf::from)
    }

    /// Starts a task: a new branch off the current one, checked out in its own folder.
    pub async fn create(&self, repo: &Path, id: &str) -> Result<TaskWorktree> {
        if !valid_id(id) {
            return Err(WorktreeError(format!("\"{id}\" is not a task id.")));
        }
        let top = self.top(repo).await?;
        let base_branch = self
            .ok(&top, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await?;
        if base_branch == "HEAD" {
            return Err(WorktreeError(
                "The repository is on a detached HEAD. Check out a branch first.".into(),
            ));
        }
        let base_commit = self.ok(&top, &["rev-parse", "HEAD"]).await?;
        self.exclude(&top).await?;
        let path = top.join(WORKTREES_DIR).join(id);
        let branch = format!("{BRANCH_PREFIX}{id}");
        let target = path.to_string_lossy().into_owned();
        self.write(
            &top,
            &["worktree", "add", "-b", &branch, &target, &base_commit],
        )
        .await?;
        Ok(TaskWorktree {
            id: id.to_string(),
            install: install_command(&path),
            path,
            branch,
            base_branch,
            base_commit,
        })
    }

    /// Keeps the worktrees folder out of the parent's status, without touching its `.gitignore`.
    async fn exclude(&self, top: &Path) -> Result<()> {
        let common = self.ok(top, &["rev-parse", "--git-common-dir"]).await?;
        let common = top.join(common);
        let file = common.join("info").join("exclude");
        let line = format!("/{WORKTREES_DIR}/");
        // The file may hold patterns in any encoding, so its bytes are read and only a line is added.
        let current = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == ErrorKind::NotFound => Vec::new(),
            Err(error) => {
                return Err(WorktreeError(format!(
                    "Could not read {}: {error}",
                    file.display()
                )));
            }
        };
        let mut lines = current.split(|byte| *byte == b'\n');
        if lines.any(|existing| existing.trim_ascii() == line.as_bytes()) {
            return Ok(());
        }
        let start = if current.is_empty() || current.ends_with(b"\n") {
            ""
        } else {
            "\n"
        };
        fs::create_dir_all(common.join("info"))
            .and_then(|()| OpenOptions::new().append(true).create(true).open(&file))
            .and_then(|mut file| file.write_all(format!("{start}{line}\n").as_bytes()))
            .map_err(|error| WorktreeError(format!("Could not write {}: {error}", file.display())))
    }

    /// The task worktrees git knows of, by id.
    pub async fn list(&self, repo: &Path) -> Result<Vec<(String, PathBuf, String)>> {
        let top = self.top(repo).await?;
        let out = self.ok(&top, &["worktree", "list", "--porcelain"]).await?;
        Ok(parse_list(&out))
    }

    /// The task's whole change against where it started, new files included, as a unified diff.
    pub async fn diff(&self, task: &TaskWorktree) -> Result<String> {
        self.write(&task.path, &["add", "--all", "--intent-to-add"])
            .await?;
        let run = self
            .git(
                &task.path,
                &["diff", "--no-color", "--no-ext-diff", &task.base_commit],
            )
            .await;
        if run.code != 0 {
            return Err(WorktreeError(run.stderr.trim().to_string()));
        }
        Ok(run.stdout)
    }

    /// Whether removing the task would lose work. An error means nobody knows, which is not the same as no.
    pub async fn pending(&self, repo: &Path, task: &TaskWorktree) -> Result<PendingWork> {
        let top = self.top(repo).await?;
        let not_base = format!("^{}", task.base_branch);
        let mut tips = vec!["rev-list", "--max-count=1", &task.branch, &not_base];
        let here = task.path.exists();
        let uncommitted = if here {
            // The task may have moved off its own branch, and its commits then hang on HEAD alone.
            tips.push("HEAD");
            match Git::with_runner(&self.runner).status(&task.path).await {
                Ok(RepoState::Repo { status, .. }) => !status.files.is_empty(),
                Ok(_) => {
                    return Err(WorktreeError(
                        "The task's folder is not a repository.".into(),
                    ));
                }
                Err(error) => return Err(WorktreeError(error.to_string())),
            }
        } else {
            false
        };
        let ahead = self.ok(if here { &task.path } else { &top }, &tips).await?;
        Ok(PendingWork {
            uncommitted,
            unmerged: !ahead.is_empty(),
        })
    }

    /// Refuses when the project holds changes to a file the task changed too, before anything is touched.
    async fn refuse_overlap(&self, top: &Path, task: &TaskWorktree) -> Result<()> {
        const CHANGED: [&str; 4] = ["diff", "--name-only", "--no-renames", "-z"];
        const NEW: [&str; 4] = ["ls-files", "--others", "--exclude-standard", "-z"];
        let changed = |rest: &'static str| [CHANGED.as_slice(), &[rest]].concat();
        let start = self.ok(top, &["merge-base", "HEAD", &task.branch]).await?;
        let theirs = [
            self.ok(&task.path, &[CHANGED.as_slice(), &[&start]].concat())
                .await?,
            self.ok(&task.path, &NEW).await?,
        ]
        .join("\0");
        // A file staged and then put back differs from HEAD only in the index.
        let mine = [
            self.ok(top, &changed("HEAD")).await?,
            self.ok(top, &changed("--cached")).await?,
            self.ok(top, &NEW).await?,
        ]
        .join("\0");
        // Git sets this where the disk ignores case, and then lets one name through as the other.
        let ignores_case = self
            .git(top, &["config", "--type=bool", "core.ignoreCase"])
            .await;
        let ignores_case = ignores_case.stdout.trim() == "true";
        let seen = |path: &str| {
            if ignores_case {
                without_case(path)
            } else {
                path.to_string()
            }
        };
        let theirs: Vec<String> = listed_paths(&theirs).map(seen).collect();
        let mut both: Vec<&str> = listed_paths(&mine)
            .filter(|path| {
                let path = seen(path);
                theirs.iter().any(|other| overlaps(&path, other))
            })
            .collect();
        both.sort_unstable();
        both.dedup();
        if both.is_empty() {
            return Ok(());
        }
        Err(WorktreeError(format!(
            "The project has uncommitted changes to files this task changed too: {}. Commit or stash them, then merge again.",
            both.join(", ")
        )))
    }

    /// `head` with the task's work merged in, as a tree made without touching the project's files or index. None when
    /// that conflicts, or when git is older than 2.38 and has no `merge-tree --write-tree`.
    async fn merged_tree(
        &self,
        top: &Path,
        head: &str,
        task: &TaskWorktree,
    ) -> Result<Option<String>> {
        let contained = self
            .git(top, &["merge-base", "--is-ancestor", head, &task.branch])
            .await;
        if contained.code == 0 {
            let tree = format!("{}^{{tree}}", task.branch);
            return self.ok(top, &["rev-parse", &tree]).await.map(Some);
        }
        let merged = self
            .git(top, &["merge-tree", "--write-tree", head, &task.branch])
            .await;
        Ok((merged.code == 0).then(|| merged.stdout.trim().to_string()))
    }

    /// Commits what the task left uncommitted, then lands its branch on the base branch: a fast-forward when the
    /// base has not moved, else a squash. What the project has staged or changed stays as it is and out of the
    /// commit. Conflicts stay in the repository's working tree.
    pub async fn merge_back(
        &self,
        repo: &Path,
        task: &TaskWorktree,
        mode: MergeMode,
        message: &str,
    ) -> Result<MergeOutcome> {
        let top = self.top(repo).await?;
        let current = self
            .ok(&top, &["rev-parse", "--abbrev-ref", "HEAD"])
            .await?;
        if current != task.base_branch {
            return Err(WorktreeError(format!(
                "The repository is on {current}, not {}. Check out {} to merge the task back.",
                task.base_branch, task.base_branch
            )));
        }
        self.refuse_overlap(&top, task).await?;
        self.write(&task.path, &["add", "--all"]).await?;
        let staged = self.git(&task.path, &["diff", "--cached", "--quiet"]).await;
        if staged.code == 1 {
            self.commit(&task.path, message).await?;
        }
        let ahead = self
            .ok(
                &top,
                &[
                    "rev-list",
                    "--count",
                    &format!("{}..{}", task.base_branch, task.branch),
                ],
            )
            .await?;
        if ahead == "0" {
            return Ok(MergeOutcome::Nothing);
        }
        let head = self.ok(&top, &["rev-parse", "HEAD"]).await?;
        let moved = head != task.base_commit;
        if mode == MergeMode::FastForward && !moved {
            return self.forward(&top, &task.branch).await;
        }
        if let Some(tree) = self.merged_tree(&top, &head, task).await? {
            let before = self
                .ok(&top, &["rev-parse", &format!("{head}^{{tree}}")])
                .await?;
            if tree == before {
                return Ok(MergeOutcome::Nothing);
            }
            let commit = self.commit_tree(&top, &tree, &head, message).await?;
            return self.forward(&top, &commit).await;
        }
        // What is left goes through the project's index, where staged changes would end up in the merge.
        let index = self.git(&top, &["diff", "--cached", "--quiet"]).await;
        if index.code != 0 {
            return Err(WorktreeError(
                "This merge needs a project with nothing staged. Commit or unstage the staged changes, then merge again."
                    .into(),
            ));
        }
        let squash = self
            .git_without_hooks(
                &top,
                &[
                    NO_AUTOSTASH.as_slice(),
                    &["merge", "--squash", &task.branch],
                ]
                .concat(),
            )
            .await;
        let conflicted = self
            .ok(&top, &["diff", "--name-only", "--diff-filter=U"])
            .await?;
        if !conflicted.is_empty() {
            return Ok(MergeOutcome::Conflicts {
                files: conflicted.lines().map(str::to_string).collect(),
            });
        }
        if squash.code != 0 {
            return Err(WorktreeError(squash.stderr.trim().to_string()));
        }
        self.commit(&top, message).await?;
        let commit = self.ok(&top, &["rev-parse", "HEAD"]).await?;
        Ok(MergeOutcome::Merged { commit })
    }

    /// Moves the project's branch forward to `target`, which leaves staged and unstaged changes to other files alone.
    async fn forward(&self, top: &Path, target: &str) -> Result<MergeOutcome> {
        self.write(
            top,
            &[NO_AUTOSTASH.as_slice(), &["merge", "--ff-only", target]].concat(),
        )
        .await?;
        let commit = self.ok(top, &["rev-parse", "HEAD"]).await?;
        Ok(MergeOutcome::Merged { commit })
    }

    /// Commits the index, as the configured author, or as Draggy when the repository names none.
    async fn commit(&self, cwd: &Path, message: &str) -> Result<()> {
        let args = ["commit", "--no-verify", "-m", titled(message)];
        self.write(cwd, &[self.author(cwd).await, &args].concat())
            .await?;
        Ok(())
    }

    /// Commits `tree` on top of `parent` and returns the commit, leaving the index and the branch alone.
    async fn commit_tree(
        &self,
        cwd: &Path,
        tree: &str,
        parent: &str,
        message: &str,
    ) -> Result<String> {
        // Unlike `commit`, `commit-tree` does not read this setting itself.
        let signs = self
            .git(cwd, &["config", "--type=bool", "commit.gpgSign"])
            .await;
        let sign: &[&str] = if signs.stdout.trim() == "true" {
            &["-S"]
        } else {
            &[]
        };
        let args = [tree, "-p", parent, "-m", titled(message)];
        self.ok(
            cwd,
            &[self.author(cwd).await, &["commit-tree"], sign, &args].concat(),
        )
        .await
    }

    /// The overrides that name Draggy as the author when the repository names none.
    async fn author(&self, cwd: &Path) -> &'static [&'static str] {
        let named = self.git(cwd, &["config", "user.email"]).await;
        if named.code == 0 && !named.stdout.trim().is_empty() {
            &[]
        } else {
            &[
                "-c",
                "user.name=Draggy",
                "-c",
                "user.email=draggy@localhost",
            ]
        }
    }

    /// Removes the task's folder, branch and lock, and prunes git's record of it.
    pub async fn prune(&self, repo: &Path, task: &TaskWorktree) -> Result<()> {
        let top = self.top(repo).await?;
        let target = task.path.to_string_lossy().into_owned();
        if task.path.exists() {
            self.write(&top, &["worktree", "remove", "--force", &target])
                .await?;
        }
        self.ok(&top, &["worktree", "prune"]).await?;
        let _ = self
            .git_without_hooks(&top, &["branch", "-D", &task.branch])
            .await;
        release_all(&top, &task.id);
        Ok(())
    }
}

/// A commit needs a message, so an empty one gets a plain title.
fn titled(message: &str) -> &str {
    if message.trim().is_empty() {
        "Task work"
    } else {
        message
    }
}

/// Reads `git worktree list --porcelain`: the task worktrees, as (id, folder, branch).
pub fn parse_list(porcelain: &str) -> Vec<(String, PathBuf, String)> {
    let mut found = Vec::new();
    for block in porcelain.split("\n\n") {
        let mut path = None;
        let mut branch = None;
        for line in block.lines() {
            if let Some(rest) = line.strip_prefix("worktree ") {
                path = Some(PathBuf::from(rest));
            } else if let Some(rest) = line.strip_prefix("branch refs/heads/") {
                branch = Some(rest.to_string());
            }
        }
        if let (Some(path), Some(branch)) = (path, branch)
            && let Some(id) = branch.strip_prefix(BRANCH_PREFIX)
        {
            found.push((id.to_string(), path, branch.clone()));
        }
    }
    found
}

/// The lock file of a task worktree. It sits beside the worktree, so it never shows in the task's own diff.
pub fn lock_path(top: &Path, id: &str) -> PathBuf {
    top.join(WORKTREES_DIR).join(format!("{id}.lock"))
}

/// The owner a session locks with: its process id first, so a lock left by a closed app reads as stale.
pub fn lock_owner(session: &str) -> String {
    format!("{}:{session}", crate::spawn::current_pid())
}

/// A holder whose process has ended no longer holds the worktree.
fn stale(holder: &str) -> bool {
    holder
        .split_once(':')
        .and_then(|(pid, _)| pid.parse::<u32>().ok())
        .is_some_and(|pid| !crate::spawn::pid_alive(pid))
}

/// Takes the task's lock for `owner`. Another live owner's lock refuses, naming who holds it.
pub fn acquire(top: &Path, id: &str, owner: &str) -> Result<()> {
    let file = lock_path(top, id);
    match fs::read_to_string(&file) {
        Ok(holder) if holder.trim() == owner => return Ok(()),
        Ok(holder) if !holder.trim().is_empty() && !stale(holder.trim()) => {
            return Err(WorktreeError(format!(
                "Another session ({}) is working in this worktree.",
                holder.trim()
            )));
        }
        _ => {}
    }
    let _ = fs::create_dir_all(top.join(WORKTREES_DIR));
    fs::write(&file, owner)
        .map_err(|error| WorktreeError(format!("Could not lock the worktree: {error}")))
}

/// Gives the lock back when `owner` holds it.
pub fn release(top: &Path, id: &str, owner: &str) {
    let file = lock_path(top, id);
    if fs::read_to_string(&file).is_ok_and(|holder| holder.trim() == owner) {
        let _ = fs::remove_file(file);
    }
}

fn release_all(top: &Path, id: &str) {
    let _ = fs::remove_file(lock_path(top, id));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_ids_name_a_folder_and_a_branch() {
        assert!(valid_id("fix-login-2"));
        assert!(!valid_id(""));
        assert!(!valid_id("-x"));
        assert!(!valid_id("Fix"));
        assert!(!valid_id("a/b"));
        assert!(!valid_id("a..b"));
        assert!(!valid_id(&"a".repeat(49)));
    }

    #[test]
    fn the_list_keeps_task_worktrees_only() {
        let porcelain = "worktree /r\nHEAD 1\nbranch refs/heads/main\n\nworktree /r/.draggy/worktrees/t1\nHEAD 2\nbranch refs/heads/draggy/t1\n\nworktree /x\nHEAD 3\ndetached\n";
        assert_eq!(
            parse_list(porcelain),
            vec![(
                "t1".to_string(),
                PathBuf::from("/r/.draggy/worktrees/t1"),
                "draggy/t1".to_string()
            )]
        );
    }

    #[test]
    fn a_lock_keeps_a_second_session_out() {
        let dir = tempfile::tempdir().unwrap();
        acquire(dir.path(), "t1", "session-a").unwrap();
        acquire(dir.path(), "t1", "session-a").unwrap();
        let refused = acquire(dir.path(), "t1", "session-b").unwrap_err();
        assert!(refused.0.contains("session-a"));
        release(dir.path(), "t1", "session-b");
        assert!(acquire(dir.path(), "t1", "session-b").is_err());
        release(dir.path(), "t1", "session-a");
        acquire(dir.path(), "t1", "session-b").unwrap();
    }

    #[test]
    fn a_task_id_reads_as_its_label() {
        assert_eq!(
            task_id("Fix the login bug!", 0xbeef),
            "fix-the-login-bug-beef"
        );
        assert_eq!(task_id("   ", 1), "task-0001");
        assert!(valid_id(&task_id(&"long words ".repeat(20), 0x12345)));
        let task = TaskWorktree {
            id: "t".into(),
            path: PathBuf::from("/repo/.draggy/worktrees/t"),
            branch: "draggy/t".into(),
            base_branch: "main".into(),
            base_commit: "abc".into(),
            install: None,
        };
        assert_eq!(task.top(), PathBuf::from("/repo"));
    }

    #[test]
    fn a_lock_left_by_an_ended_process_is_taken_over() {
        let dir = tempfile::tempdir().unwrap();
        acquire(dir.path(), "t1", "4294967294:gone").unwrap();
        acquire(dir.path(), "t1", &lock_owner("here")).unwrap();
        assert!(acquire(dir.path(), "t1", "other").is_err());
    }

    #[test]
    fn the_install_command_follows_the_lock_file() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(install_command(dir.path()), None);
        fs::write(dir.path().join("package.json"), "{}").unwrap();
        assert_eq!(install_command(dir.path()).as_deref(), Some("npm install"));
        fs::write(dir.path().join("pnpm-lock.yaml"), "").unwrap();
        assert_eq!(install_command(dir.path()).as_deref(), Some("pnpm install"));
    }
}
