//! Git for the app, run through core's hidden runner. Reads never take locks; writes are stage, unstage,
//! commit and switching branch, and never fetch or push. Every call carries the safe flags and disarms the
//! repository's filter drivers, since repo config can run programs.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use draggy_diagnostics::{Diagnostics, Level, TimeOptions};
use draggy_tools::git::{
    self, ChangedFile, GitRun, GitRunner, Kind, MAX_DIFF_CHARS, MAX_DIFF_FILES, SAFE_FLAGS,
    SpawnRunner,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::OnceCell;

const SCOPE: &str = "files.git";
const MAX_UNTRACKED_DIFFS: usize = 20;
const MAX_LOG_ENTRIES: usize = 200;
const MAX_COMMIT_MESSAGE_UNITS: usize = 10_000;
const REFUSED: &str =
    "This repository's configuration could run programs, so Draggy will not read it.";
const NOT_INSTALLED: &str = "Git is not installed.";
const NO_NAMES: &str = "No files were named.";
const NOT_A_BRANCH: &str = "That is not a branch name.";

/// The git calls for one process. Remembers whether git exists, since that does not change while Draggy runs.
pub struct Git<R = SpawnRunner> {
    runner: R,
    available: OnceCell<bool>,
    /// The last status digest per project folder, so the poll logs only a change.
    last_status: Mutex<HashMap<String, String>>,
}

/// What a diff call asks for, as the renderer named it. `relative` is already a checked pathspec.
pub struct DiffOptions<'a> {
    pub relative: &'a str,
    pub staged: bool,
    pub untracked: bool,
    pub ignore_whitespace: bool,
}

#[derive(Default)]
struct Added {
    text: String,
    files: usize,
    more: bool,
    /// Every new file, also the ones without text.
    names: Vec<String>,
    /// How many new files the guard keeps back.
    skipped: usize,
}

impl Added {
    fn changes(&self) -> Vec<ChangedFile> {
        let new = |name: &String| ChangedFile::new(name, Kind::Untracked);
        self.names.iter().map(new).collect()
    }
}

fn fail(error: impl Into<String>) -> Value {
    json!({ "success": false, "error": error.into() })
}

/// Exits that answer the question: a failed `rev-parse` is a folder outside a repository, and exit 1
/// means no match for `config --get-regexp` and that the two sides differ for `diff --no-index`.
fn expected_exit(argv: &[String], run: &GitRun) -> bool {
    let has = |word: &str| argv.iter().any(|arg| arg == word);
    !run.missing
        && !run.unfinished
        && (run.code == 0
            || has("rev-parse")
            || (run.code == 1 && (has("--get-regexp") || has("--no-index"))))
}

fn words(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

impl<R: GitRunner> Git<R> {
    pub fn new(runner: R) -> Self {
        Self {
            runner,
            available: OnceCell::new(),
            last_status: Mutex::new(HashMap::new()),
        }
    }

    /// One git call with the safe flags first.
    async fn git(&self, diag: &Diagnostics, root: &Path, rest: Vec<String>) -> GitRun {
        let mut argv = words(&SAFE_FLAGS);
        argv.extend(rest);
        self.spawn_logged(diag, root, argv).await
    }

    /// Runs one process and writes the `proc.spawn` diagnostic lines. An expected exit is DEBUG, since git is polled;
    /// a timeout or a failed start is a WARN whatever the command.
    async fn spawn_logged(&self, diag: &Diagnostics, root: &Path, argv: Vec<String>) -> GitRun {
        let cwd = root.display().to_string();
        diag.debug(
            "proc.spawn",
            "spawned",
            Some(json!({ "bin": "git", "args": shown(&argv), "cwd": cwd })),
        );
        let started = Instant::now();
        let run = self.runner.run(&argv, root).await;
        let data = json!({ "bin": "git", "code": run.code, "durMs": started.elapsed().as_millis() as u64 });
        if expected_exit(&argv, &run) {
            diag.debug("proc.spawn", "git exited", Some(data));
        } else {
            diag.warn("proc.spawn", "git exited", Some(data));
        }
        run
    }

    async fn available(&self, diag: &Diagnostics) -> bool {
        *self
            .available
            .get_or_init(|| async {
                let run = self
                    .spawn_logged(diag, Path::new("."), words(&["--version"]))
                    .await;
                let ok = !run.missing && run.code == 0;
                diag.info(
                    SCOPE,
                    "availability checked",
                    Some(json!({ "available": ok })),
                );
                ok
            })
            .await
    }

    async fn prefix_of(&self, diag: &Diagnostics, root: &Path) -> Option<String> {
        let result = self
            .git(diag, root, words(&["rev-parse", "--show-prefix"]))
            .await;
        (result.code == 0).then(|| result.stdout.trim().to_owned())
    }

    /// Filter overrides for every driver the repository defines. None when a name cannot be overridden safely or git did
    /// not list them.
    async fn disarm(&self, diag: &Diagnostics, root: &Path) -> Option<Vec<String>> {
        let listed = self
            .git(
                diag,
                root,
                words(&[
                    "config",
                    "--name-only",
                    "--get-regexp",
                    r"^filter\..*\.(clean|smudge|process)$",
                ]),
            )
            .await;
        let flags = git::filter_overrides(git::listed_names(&listed)?);
        if flags.is_none() {
            let names = listed
                .stdout
                .lines()
                .filter(|line| !line.trim().is_empty())
                .count();
            diag.warn(
                SCOPE,
                "filter name refused",
                Some(json!({ "filters": names })),
            );
        }
        if let Some(overrides) = flags.as_ref().filter(|o| !o.is_empty()) {
            diag.debug(
                SCOPE,
                "filter disarmed",
                Some(json!({ "filters": overrides.len() })),
            );
        }
        flags
    }

    /// Runs a call that would set off hooks, with the ones the repository's config defines switched off first.
    async fn git_without_hooks(
        &self,
        diag: &Diagnostics,
        root: &Path,
        rest: Vec<String>,
    ) -> GitRun {
        let listed = self.git(diag, root, words(&git::LIST_CONFIG_HOOKS)).await;
        let mut argv = match git::hooks_off(listed) {
            Ok(argv) => argv,
            Err(failed) => return failed,
        };
        argv.extend(rest);
        self.git(diag, root, argv).await
    }

    pub async fn status(&self, diag: &Diagnostics, root: &Path) -> Value {
        if !self.available(diag).await {
            return json!({ "success": true, "available": false, "isRepo": false });
        }
        let Some(prefix) = self.prefix_of(diag, root).await else {
            return json!({ "success": true, "available": true, "isRepo": false });
        };
        let Some(disarmed) = self.disarm(diag, root).await else {
            return json!({ "success": false, "available": true, "isRepo": true, "error": REFUSED });
        };

        // DEBUG: the poll runs every 30 s, so its timing stays out of the INFO log.
        let mut timer = diag.time(
            SCOPE,
            "status",
            None,
            TimeOptions {
                level: Level::Debug,
                ..TimeOptions::default()
            },
        );
        let mut rest = disarmed;
        rest.extend(words(&[
            "status",
            "--porcelain=v2",
            "--branch",
            "-z",
            "--untracked-files=normal",
            "--ignore-submodules=all",
            "--",
            ".",
        ]));
        let result = self.git(diag, root, rest).await;
        if result.code != 0 {
            diag.error(
                SCOPE,
                "status failed",
                Some(json!({ "subcommand": "status", "code": result.code, "stderrTail": tail_lines(&result.stderr, 3) })),
            );
            return json!({ "success": false, "available": true, "isRepo": true, "error": first_line(&result.stderr) });
        }

        let parsed = git::parse_status(&result.stdout, &prefix);
        let counts = git::count_changes(&parsed.files);
        timer.end(Some(
            json!({ "files": parsed.files.len(), "truncated": parsed.truncated }),
        ));
        self.log_status_change(diag, root, &result.stdout, &parsed);

        let mut out = json!({ "success": true, "available": true, "isRepo": true });
        if let (Value::Object(base), Ok(Value::Object(fields))) =
            (&mut out, serde_json::to_value(&parsed))
        {
            base.extend(fields);
        }
        if let (Value::Object(base), Ok(counts)) = (&mut out, serde_json::to_value(&counts)) {
            base.insert("counts".to_owned(), counts);
        }
        out
    }

    /// Logs a status only when its output changed. The digest keeps file names out of the log.
    fn log_status_change(&self, diag: &Diagnostics, root: &Path, raw: &str, parsed: &git::Status) {
        let digest: String = Sha256::digest(raw.as_bytes())
            .iter()
            .take(8)
            .map(|b| format!("{b:02x}"))
            .collect();
        let key = root.display().to_string();
        let mut seen = self.last_status.lock().unwrap_or_else(|e| e.into_inner());
        if seen.get(&key) == Some(&digest) {
            return;
        }
        seen.insert(key, digest);
        diag.info(
            SCOPE,
            "status changed",
            Some(json!({
                "branch": parsed.branch,
                "detached": parsed.detached,
                "ahead": parsed.ahead,
                "behind": parsed.behind,
                "files": parsed.files.len(),
                "truncated": parsed.truncated,
            })),
        );
    }

    /// Working-tree or staged diff of `opts.relative`. `allow` drops guarded files by path so a tracked
    /// credentials file never prints.
    pub async fn diff(
        &self,
        diag: &Diagnostics,
        root: &Path,
        opts: &DiffOptions<'_>,
        allow: &(dyn Fn(&Path) -> bool + Sync),
    ) -> Value {
        if !self.available(diag).await {
            return fail(NOT_INSTALLED);
        }
        if self.prefix_of(diag, root).await.is_none() {
            return fail("This folder is not a git repository.");
        }
        let Some(disarmed) = self.disarm(diag, root).await else {
            return fail(REFUSED);
        };

        let mut timer = diag.time(
            SCOPE,
            "diff",
            Some(json!({ "staged": opts.staged })),
            TimeOptions::default(),
        );
        let mut common = disarmed;
        common.extend(words(&[
            "diff",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=all",
            "--relative",
        ]));
        if opts.ignore_whitespace {
            common.push("-w".to_owned());
        }
        if opts.staged {
            common.push("--cached".to_owned());
        }

        let relative = if opts.relative.is_empty() {
            "."
        } else {
            opts.relative
        };
        let mut listing = common.clone();
        listing.extend(words(&["--name-only", "-z", "--"]));
        listing.push(relative.to_owned());
        let listed = self.git(diag, root, listing).await;
        if listed.code != 0 {
            diag.error(
                SCOPE,
                "diff list failed",
                Some(json!({ "subcommand": "diff", "code": listed.code, "stderrTail": tail_lines(&listed.stderr, 3) })),
            );
            return fail(first_line(&listed.stderr));
        }

        let changed: Vec<&str> = listed
            .stdout
            .split('\0')
            .filter(|name| !name.is_empty())
            .collect();
        let allowed: Vec<&str> = changed
            .iter()
            .copied()
            .filter(|name| allow(&root.join(name)))
            .collect();
        let added = if !opts.staged && opts.untracked {
            self.untracked_diff(diag, root, relative, allow).await
        } else {
            Added::default()
        };
        let skipped = changed.len() - allowed.len() + added.skipped;

        if allowed.is_empty() {
            timer.end(Some(json!({ "files": added.files, "skipped": skipped })));
            let text = clip_diff(&added.text);
            let truncated = added.more || text.len() < added.text.len();
            return json!({
                "success": true,
                "diff": text,
                "truncated": truncated,
                "staged": opts.staged,
                "files": added.files,
                "skipped": skipped,
                "changes": if truncated { added.changes() } else { Vec::new() },
            });
        }

        let named: Vec<String> = allowed
            .iter()
            .take(MAX_DIFF_FILES)
            .map(|name| (*name).to_owned())
            .collect();
        let mut rest = common.clone();
        rest.push("--".to_owned());
        rest.extend(named.iter().cloned());
        let result = self.git(diag, root, rest).await;
        if result.code != 0 {
            diag.error(
                SCOPE,
                "diff failed",
                Some(json!({ "subcommand": "diff", "code": result.code, "files": named.len(), "stderrTail": tail_lines(&result.stderr, 3) })),
            );
            return fail(first_line(&result.stderr));
        }

        let mut whole = result.stdout.clone();
        if !result.stdout.is_empty() && !added.text.is_empty() && !result.stdout.ends_with('\n') {
            whole.push('\n');
        }
        whole.push_str(&added.text);
        let text = clip_diff(&whole);
        let truncated = text.len() < whole.len() || named.len() < allowed.len() || added.more;
        let files = named.len() + added.files;
        timer.end(Some(json!({
            "files": files,
            "skipped": skipped,
            "chars": whole.encode_utf16().count(),
            "truncated": truncated,
        })));

        // What was cut away is still named, with its line counts.
        let mut changes = Vec::new();
        if truncated {
            let mut listing = common;
            listing.extend(words(&["--raw", "--numstat", "-z", "--"]));
            listing.push(relative.to_owned());
            let listed = self.git(diag, root, listing).await;
            changes = git::parse_changes(&listed.stdout);
            changes.retain(|file| file.allowed(root, allow));
            changes.append(&mut added.changes());
        }
        json!({
            "success": true,
            "diff": text,
            "truncated": truncated,
            "staged": opts.staged,
            "files": files,
            "skipped": skipped,
            "changes": changes,
        })
    }

    /// New files as additions, since `git diff` does not list files git does not know yet.
    async fn untracked_diff(
        &self,
        diag: &Diagnostics,
        root: &Path,
        relative: &str,
        allow: &(dyn Fn(&Path) -> bool + Sync),
    ) -> Added {
        let mut listing = words(&["ls-files", "--others", "--exclude-standard", "-z", "--"]);
        listing.push(relative.to_owned());
        let listed = self.git(diag, root, listing).await;
        if listed.code != 0 {
            return Added::default();
        }

        let mut names: Vec<&str> = listed
            .stdout
            .split('\0')
            .filter(|name| !name.is_empty())
            .collect();
        let total = names.len();
        names.retain(|name| allow(&root.join(name)));
        let mut added = Added {
            skipped: total - names.len(),
            ..Added::default()
        };
        for name in names.iter().take(MAX_UNTRACKED_DIFFS) {
            let mut argv = words(&[
                "diff",
                "--no-index",
                "--no-color",
                "--no-ext-diff",
                "--no-textconv",
                "--",
                "/dev/null",
            ]);
            argv.push((*name).to_owned());
            // Exit 1 is how --no-index says the two sides differ.
            let result = self.git(diag, root, argv).await;
            if result.code > 1 || result.stdout.is_empty() {
                continue;
            }
            added.text.push_str(&result.stdout);
            if !result.stdout.ends_with('\n') {
                added.text.push('\n');
            }
            added.files += 1;
        }
        added.more = names.len() > MAX_UNTRACKED_DIFFS;
        added.names = names.into_iter().map(str::to_owned).collect();
        added
    }

    /// The latest commits on the current branch, or on every branch with `all`, with parents and refs.
    pub async fn log(
        &self,
        diag: &Diagnostics,
        root: &Path,
        limit: Option<f64>,
        all: bool,
    ) -> Value {
        if !self.available(diag).await {
            return fail(NOT_INSTALLED);
        }
        let count = log_count(limit);
        let mut argv = words(&["log"]);
        argv.push(format!("-n{count}"));
        argv.extend(words(&[
            "--topo-order",
            "--no-show-signature",
            "--decorate=full",
        ]));
        if all {
            argv.push("--all".to_owned());
        }
        argv.push("--format=%H%x1f%h%x1f%an%x1f%aI%x1f%s%x1f%P%x1f%D%x1e".to_owned());

        let result = self.git(diag, root, argv).await;
        if result.code != 0 {
            // A repository with no commits yet has no log, which is not an error.
            if result
                .stderr
                .to_lowercase()
                .contains("does not have any commits")
            {
                return json!({ "success": true, "commits": [] });
            }
            return fail(first_line(&result.stderr));
        }

        let commits: Vec<Value> = result
            .stdout
            .split('\x1e')
            .map(|record| {
                record
                    .strip_prefix("\r\n")
                    .or_else(|| record.strip_prefix('\n'))
                    .unwrap_or(record)
            })
            .filter(|record| !record.is_empty())
            .map(|record| {
                let fields: Vec<&str> = record.split('\x1f').collect();
                let field = |index: usize| fields.get(index).copied().unwrap_or("");
                let parents: Vec<&str> = field(5)
                    .split(' ')
                    .filter(|part| !part.is_empty())
                    .collect();
                json!({
                    "hash": field(0),
                    "short": field(1),
                    "author": field(2),
                    "date": field(3),
                    "subject": field(4),
                    "parents": parents,
                    "refs": ref_list(field(6)),
                })
            })
            .collect();
        json!({ "success": true, "commits": commits })
    }

    /// Local branches, the current one marked.
    pub async fn branches(&self, diag: &Diagnostics, root: &Path) -> Value {
        if !self.available(diag).await {
            return fail(NOT_INSTALLED);
        }
        let result = self
            .git(
                diag,
                root,
                words(&[
                    "for-each-ref",
                    "--format=%(HEAD)%1f%(refname:short)%1f%(upstream:short)",
                    "refs/heads",
                ]),
            )
            .await;
        if result.code != 0 {
            return fail(first_line(&result.stderr));
        }
        let list: Vec<Value> = result
            .stdout
            .split(['\r', '\n'])
            .filter(|line| !line.is_empty())
            .map(|line| {
                let fields: Vec<&str> = line.split('\x1f').collect();
                let head = fields.first().copied().unwrap_or("");
                let name = fields.get(1).copied().unwrap_or("");
                let upstream = fields.get(2).copied().unwrap_or("");
                let mut item = json!({ "name": name, "current": head == "*" });
                if !upstream.is_empty() {
                    item["upstream"] = json!(upstream);
                }
                item
            })
            .collect();
        json!({ "success": true, "branches": list })
    }

    /// Moves files into the next commit. Paths were checked by the caller.
    pub async fn stage(&self, diag: &Diagnostics, root: &Path, paths: &[String]) -> Value {
        let named = path_list(paths);
        if !self.available(diag).await {
            return fail(NOT_INSTALLED);
        }
        if named.is_empty() {
            return fail(NO_NAMES);
        }
        let mut argv = words(&["add", "--"]);
        argv.extend(named.iter().cloned());
        let result = self.git_without_hooks(diag, root, argv).await;
        if result.code == 0 {
            diag.info(SCOPE, "staged", Some(json!({ "files": named.len() })));
            json!({ "success": true, "files": named.len() })
        } else {
            diag.warn(
                SCOPE,
                "stage failed",
                Some(json!({ "files": named.len(), "code": result.code, "stderrTail": tail_lines(&result.stderr, 3) })),
            );
            fail(first_line(&result.stderr))
        }
    }

    /// Takes files back out of the next commit, leaving the working tree as it is.
    pub async fn unstage(&self, diag: &Diagnostics, root: &Path, paths: &[String]) -> Value {
        let named = path_list(paths);
        if !self.available(diag).await {
            return fail(NOT_INSTALLED);
        }
        if named.is_empty() {
            return fail(NO_NAMES);
        }
        // A repository with no commits has no HEAD to restore from; rm --cached does the same job.
        let has_head = self
            .git(diag, root, words(&["rev-parse", "--verify", "-q", "HEAD"]))
            .await
            .code
            == 0;
        let mut argv = if has_head {
            words(&["restore", "--staged", "--"])
        } else {
            words(&["rm", "--cached", "-r", "-q", "--"])
        };
        argv.extend(named.iter().cloned());
        let result = self.git_without_hooks(diag, root, argv).await;
        if result.code == 0 {
            diag.info(
                SCOPE,
                "unstaged",
                Some(json!({ "files": named.len(), "firstCommit": !has_head })),
            );
            json!({ "success": true, "files": named.len() })
        } else {
            diag.warn(
                SCOPE,
                "unstage failed",
                Some(json!({ "files": named.len(), "code": result.code, "stderrTail": tail_lines(&result.stderr, 3) })),
            );
            fail(first_line(&result.stderr))
        }
    }

    /// Commits what is staged, unsigned and with no hook run.
    pub async fn commit(&self, diag: &Diagnostics, root: &Path, message: &str) -> Value {
        let text = message.trim();
        if text.is_empty() {
            return fail("A commit needs a message.");
        }
        if text.encode_utf16().count() > MAX_COMMIT_MESSAGE_UNITS {
            return fail("The commit message is too long.");
        }
        if !self.available(diag).await {
            return fail(NOT_INSTALLED);
        }

        let mut argv = words(&["commit", "--no-verify", "--no-gpg-sign", "-m"]);
        argv.push(text.to_owned());
        let result = self.git_without_hooks(diag, root, argv).await;
        if result.code != 0 {
            diag.error(
                SCOPE,
                "commit failed",
                Some(json!({ "subcommand": "commit", "code": result.code, "stderrTail": tail_lines(&result.stderr, 3) })),
            );
            let detail = if result.stderr.is_empty() {
                &result.stdout
            } else {
                &result.stderr
            };
            return fail(first_line(detail));
        }
        let head = self
            .git(diag, root, words(&["rev-parse", "--short", "HEAD"]))
            .await;
        let hash = (head.code == 0).then(|| head.stdout.trim().to_owned());
        diag.info(
            SCOPE,
            "committed",
            Some(json!({ "hash": hash, "messageLen": text.encode_utf16().count() })),
        );
        json!({ "success": true, "hash": hash })
    }

    /// Switches to an existing local branch. Git refuses when uncommitted changes would be lost.
    pub async fn checkout(&self, diag: &Diagnostics, root: &Path, branch: &str) -> Value {
        let name = branch.trim();
        if name.is_empty() || name.starts_with('-') {
            return fail(NOT_A_BRANCH);
        }
        if !self.available(diag).await {
            return fail(NOT_INSTALLED);
        }
        let valid = self
            .git(diag, root, words(&["check-ref-format", "--branch", name]))
            .await;
        if valid.code != 0 {
            return fail(NOT_A_BRANCH);
        }
        let result = self
            .git_without_hooks(diag, root, words(&["switch", "--no-guess", name]))
            .await;
        if result.code == 0 {
            diag.info(SCOPE, "branch switched", Some(json!({ "hasName": true })));
            json!({ "success": true, "branch": name })
        } else {
            diag.warn(
                SCOPE,
                "branch switch failed",
                Some(json!({ "code": result.code, "stderrTail": tail_lines(&result.stderr, 3) })),
            );
            fail(first_line(&result.stderr))
        }
    }
}

/// The argument list as the log shows it: the commit message is never written out.
fn shown(argv: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(argv.len());
    let mut hide_next = false;
    for arg in argv {
        if hide_next {
            out.push("<message>".to_owned());
            hide_next = false;
            continue;
        }
        hide_next = arg == "-m";
        out.push(arg.clone());
    }
    out
}

/// The `limit` a log call gets: Math.trunc of it, 50 when that is 0 or not a number, held to 1..=200.
fn log_count(limit: Option<f64>) -> usize {
    let truncated = limit.map(f64::trunc).unwrap_or(f64::NAN);
    let value = if truncated.is_nan() || truncated == 0.0 {
        50.0
    } else {
        truncated
    };
    value.clamp(1.0, MAX_LOG_ENTRIES as f64) as usize
}

/// The names in a full `%D` decoration: "HEAD -> refs/heads/main, refs/remotes/origin/main, tag: refs/tags/v1" gives
/// each ref with its short name and its kind. A local branch may have a slash in its name too.
fn ref_list(text: &str) -> Vec<Value> {
    text.split(", ")
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(|part| {
            let (name, kind) = if let Some(name) = part.strip_prefix("HEAD -> ") {
                (name.strip_prefix("refs/heads/").unwrap_or(name), "head")
            } else if part == "HEAD" {
                (part, "head")
            } else if let Some(name) = part.strip_prefix("tag: ") {
                (name.strip_prefix("refs/tags/").unwrap_or(name), "tag")
            } else if let Some(name) = part.strip_prefix("refs/remotes/") {
                (name, "remote")
            } else {
                let name = part
                    .strip_prefix("refs/heads/")
                    .or(part.strip_prefix("refs/"));
                (name.unwrap_or(part), "branch")
            };
            json!({ "name": name, "kind": kind })
        })
        .collect()
}

fn path_list(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .filter(|path| !path.is_empty())
        .cloned()
        .collect()
}

/// Cuts a diff at the last whole line within the character budget, so a cut never ends in half a line.
pub fn clip_diff(text: &str) -> String {
    if text.encode_utf16().count() <= MAX_DIFF_CHARS {
        return text.to_owned();
    }
    let mut units = 0;
    let mut end = text.len();
    for (index, c) in text.char_indices() {
        units += c.len_utf16();
        if units > MAX_DIFF_CHARS {
            end = index;
            break;
        }
    }
    let cut = &text[..end];
    match cut.rfind('\n') {
        Some(newline) if newline > 0 => cut[..=newline].to_owned(),
        _ => cut.to_owned(),
    }
}

/// The last few stderr lines, for a failure log. Git's own messages hold no file contents.
fn tail_lines(text: &str, count: usize) -> Option<String> {
    let lines: Vec<&str> = text.lines().filter(|line| !line.is_empty()).collect();
    let start = lines.len().saturating_sub(count);
    let joined = lines[start..].join(" | ");
    (!joined.is_empty()).then_some(joined)
}

/// The first line of git's message, with a fixed fallback when git said nothing.
fn first_line(text: &str) -> String {
    text.trim()
        .lines()
        .next()
        .filter(|line| !line.is_empty())
        .unwrap_or("Git did not say what went wrong.")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use draggy_diagnostics::{Config, SystemClock};
    use std::path::PathBuf;
    use std::sync::Arc;

    fn diag(dir: &Path) -> Diagnostics {
        let config = Config::from_env(|_| None, "test", 1, true, None);
        Diagnostics::open(dir, config, Arc::new(SystemClock::default()))
    }

    async fn run(root: &Path, args: &[&str]) {
        let mut argv: Vec<String> = vec![
            "-c".into(),
            "user.email=t@t".into(),
            "-c".into(),
            "user.name=t".into(),
        ];
        argv.extend(args.iter().map(|arg| (*arg).to_owned()));
        // Plain git without SpawnRunner's 10 s timeout, which turns a slow first start into code 1 with no stderr.
        let output = draggy_tools::spawn::exec_hidden("git", &argv, |command| {
            command.current_dir(root);
        })
        .await
        .expect("git starts");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            output.status.success(),
            "setup git {args:?}: {} {stderr}",
            output.status
        );
    }

    fn write(root: &Path, name: &str, text: &str) {
        let path = root.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// A repository with one commit, a readme and a source file, as the Electron suite builds it.
    async fn repo() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("repo");
        std::fs::create_dir_all(&root).unwrap();
        let root = std::fs::canonicalize(&root).unwrap();
        run(&root, &["init", "-q", "-b", "main", "."]).await;
        run(&root, &["config", "user.email", "t@t"]).await;
        run(&root, &["config", "user.name", "t"]).await;
        write(&root, "readme.md", "hello\n");
        write(&root, "src/app.ts", "export const a = 1;\n");
        run(&root, &["add", "."]).await;
        run(&root, &["commit", "-q", "-m", "first"]).await;
        (dir, root)
    }

    fn files(value: &Value) -> Vec<Value> {
        value["files"].as_array().cloned().unwrap_or_default()
    }

    fn warned_exits(dir: &Path) -> usize {
        std::fs::read_to_string(dir.join("app.log"))
            .unwrap_or_default()
            .lines()
            .filter(|line| line.contains(" WARN ") && line.contains("git exited"))
            .count()
    }

    /// The real git, except that the filter listing timed out.
    struct SlowConfig;

    impl GitRunner for SlowConfig {
        async fn run(&self, args: &[String], cwd: &Path) -> GitRun {
            if args.iter().any(|arg| arg == "--get-regexp") {
                return GitRun {
                    code: 1,
                    unfinished: true,
                    ..GitRun::default()
                };
            }
            SpawnRunner.run(args, cwd).await
        }
    }

    #[tokio::test]
    async fn git_answering_no_is_not_a_warning_but_a_timeout_is() {
        let (_repo, root) = repo().await;
        write(&root, "fresh.txt", "new\n");
        let logs = tempfile::tempdir().unwrap();
        let d = diag(logs.path());
        let git = Git::new(SpawnRunner);
        assert_eq!(git.status(&d, &root).await["success"], true);
        let untracked = DiffOptions {
            relative: ".",
            staged: false,
            untracked: true,
            ignore_whitespace: false,
        };
        assert!(
            git.diff(&d, &root, &untracked, &|_| true).await["diff"]
                .as_str()
                .unwrap()
                .contains("+new")
        );
        assert_eq!(warned_exits(logs.path()), 0);

        Git::new(SlowConfig).status(&d, &root).await;
        assert_eq!(warned_exits(logs.path()), 1);
    }

    #[tokio::test]
    async fn nothing_runs_when_the_repository_programs_could_not_be_listed() {
        let (dir, root) = repo().await;
        let d = diag(dir.path());
        write(&root, "readme.md", "changed\n");
        run(&root, &["branch", "side"]).await;
        let git = Git::new(SlowConfig);
        assert_eq!(git.status(&d, &root).await["success"], false);
        for refused in [
            git.stage(&d, &root, &["readme.md".into()]).await,
            git.commit(&d, &root, "update").await,
            git.checkout(&d, &root, "side").await,
        ] {
            assert_eq!(refused["success"], false, "{refused}");
        }
        let after = Git::new(SpawnRunner).status(&d, &root).await;
        assert_eq!(after["branch"], "main");
    }

    #[tokio::test]
    async fn the_log_tells_a_local_branch_with_a_slash_from_a_remote_one() {
        let (dir, root) = repo().await;
        run(&root, &["branch", "feature/x"]).await;
        run(&root, &["update-ref", "refs/remotes/origin/main", "HEAD"]).await;
        run(&root, &["tag", "v1/beta"]).await;
        let log = Git::new(SpawnRunner)
            .log(&diag(dir.path()), &root, None, true)
            .await;
        let mut refs = log["commits"][0]["refs"].as_array().cloned().unwrap();
        refs.sort_by_key(|entry| entry["name"].to_string());
        assert_eq!(
            Value::Array(refs),
            json!([
                { "name": "feature/x", "kind": "branch" },
                { "name": "main", "kind": "head" },
                { "name": "origin/main", "kind": "remote" },
                { "name": "v1/beta", "kind": "tag" },
            ])
        );
    }

    #[tokio::test]
    async fn status_reports_clean_tree() {
        let (dir, root) = repo().await;
        let out = Git::new(SpawnRunner).status(&diag(dir.path()), &root).await;
        assert_eq!(out["success"], true);
        assert_eq!(out["isRepo"], true);
        assert!(files(&out).is_empty());
    }

    #[tokio::test]
    async fn status_sees_edit_new_and_staged() {
        let (dir, root) = repo().await;
        write(&root, "readme.md", "changed\n");
        write(&root, "fresh.txt", "new\n");
        write(&root, "src/app.ts", "export const a = 2;\n");
        run(&root, &["add", "src/app.ts"]).await;
        let out = Git::new(SpawnRunner).status(&diag(dir.path()), &root).await;
        assert_eq!(out["success"], true);
        assert_eq!(files(&out).len(), 3);
    }

    #[tokio::test]
    async fn diff_one_file_and_subfolder_scope() {
        let (dir, root) = repo().await;
        let d = diag(dir.path());
        write(&root, "readme.md", "changed\n");
        write(&root, "src/app.ts", "export const a = 3;\n");
        let opts = DiffOptions {
            relative: "readme.md",
            staged: false,
            untracked: false,
            ignore_whitespace: false,
        };
        let out = Git::new(SpawnRunner)
            .diff(&d, &root, &opts, &|_| true)
            .await;
        let text = out["diff"].as_str().unwrap();
        assert!(text.contains("+changed"));
        assert!(!text.contains("app.ts"));
        let scoped = DiffOptions {
            relative: "src",
            ..opts
        };
        let out = Git::new(SpawnRunner)
            .diff(&d, &root, &scoped, &|_| true)
            .await;
        assert!(out["diff"].as_str().unwrap().contains("app.ts"));
    }

    #[tokio::test]
    async fn diff_skips_files_the_guard_refuses() {
        let (dir, root) = repo().await;
        write(&root, "src/app.ts", "export const a = 4;\n");
        let opts = DiffOptions {
            relative: ".",
            staged: false,
            untracked: false,
            ignore_whitespace: false,
        };
        let out = Git::new(SpawnRunner)
            .diff(&diag(dir.path()), &root, &opts, &|p| !p.ends_with("app.ts"))
            .await;
        assert!(!out["diff"].as_str().unwrap().contains("app.ts"));
        assert_eq!(out["skipped"], 1);
    }

    #[tokio::test]
    async fn untracked_file_appears_in_diff_when_asked() {
        let (dir, root) = repo().await;
        write(&root, "fresh.txt", "brand new\n");
        let opts = DiffOptions {
            relative: ".",
            staged: false,
            untracked: true,
            ignore_whitespace: false,
        };
        let out = Git::new(SpawnRunner)
            .diff(&diag(dir.path()), &root, &opts, &|_| true)
            .await;
        assert!(out["diff"].as_str().unwrap().contains("+brand new"));
    }

    #[tokio::test]
    async fn a_diff_that_was_cut_still_names_every_file_the_guard_allows() {
        let (dir, root) = repo().await;
        write(&root, "readme.md", &"changed\n".repeat(20_000));
        write(&root, "src/app.ts", "export const a = 2;\n");
        for at in 0..30 {
            write(&root, &format!("new/{at:02}.txt"), "new\n");
        }
        write(&root, "new/secret.txt", "secret\n");
        let opts = DiffOptions {
            relative: ".",
            staged: false,
            untracked: true,
            ignore_whitespace: false,
        };
        let out = Git::new(SpawnRunner)
            .diff(&diag(dir.path()), &root, &opts, &|p| {
                !p.ends_with("secret.txt")
            })
            .await;
        assert_eq!(out["truncated"], true);
        let changes = out["changes"].as_array().unwrap();
        assert_eq!(changes.len(), 32);
        assert_eq!(changes[0]["added"], 20_000);
        assert_eq!(changes[1]["path"], "src/app.ts");
        assert_eq!(out["skipped"], 1);
        assert!(!out.to_string().contains("secret"));
    }

    #[tokio::test]
    async fn log_lists_the_commit() {
        let (dir, root) = repo().await;
        let d = diag(dir.path());
        let git = Git::new(SpawnRunner);
        let log = git.log(&d, &root, None, false).await;
        assert_eq!(log["success"], true);
        assert_eq!(log["commits"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn branches_and_checkout() {
        let (dir, root) = repo().await;
        let d = diag(dir.path());
        let git = Git::new(SpawnRunner);
        run(&root, &["branch", "side"]).await;
        assert_eq!(git.branches(&d, &root).await["success"], true);
        assert_eq!(git.checkout(&d, &root, "side").await["success"], true);
        assert_eq!(git.checkout(&d, &root, "--detach").await["success"], false);
    }

    #[tokio::test]
    async fn stage_unstage_and_commit() {
        let (dir, root) = repo().await;
        let d = diag(dir.path());
        let git = Git::new(SpawnRunner);
        write(&root, "readme.md", "changed\n");
        assert_eq!(
            git.stage(&d, &root, &["readme.md".into()]).await["success"],
            true
        );
        let unstaged = git.unstage(&d, &root, &["readme.md".into()]).await;
        assert_eq!(unstaged["success"], true, "{unstaged}");
        assert_eq!(
            git.stage(&d, &root, &["readme.md".into()]).await["success"],
            true
        );
        assert_eq!(
            git.commit(&d, &root, "update readme").await["success"],
            true
        );
        assert!(files(&git.status(&d, &root).await).is_empty());
    }

    /// Hooks in a folder that core.hooksPath names, as husky sets up, each leaving a file in `out` when it runs.
    async fn hooks_that_record(root: &Path, out: &Path) -> Vec<PathBuf> {
        let names = [
            "post-checkout",
            "post-index-change",
            "pre-commit",
            "post-commit",
        ];
        for name in names {
            let marker = out.join(name).display().to_string().replace('\\', "/");
            write(
                root,
                &format!(".husky/{name}"),
                &format!("#!/bin/sh\necho ran > \"{marker}\"\n"),
            );
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let path = root.join(".husky").join(name);
                std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
            }
        }
        run(root, &["config", "core.hooksPath", ".husky"]).await;
        // Git 2.54 and later also read hooks from the config.
        for name in names {
            let marker = out.join(format!("config-{name}")).display().to_string();
            let command = format!("echo ran > \"{}\"", marker.replace('\\', "/"));
            let key = |part: &str| format!("hook.{name}.local.{part}");
            run(root, &["config", &key("command"), &command]).await;
            run(root, &["config", &key("event"), name]).await;
        }
        let made = names.iter().map(|name| (*name).to_owned());
        let configured = names.iter().map(|name| format!("config-{name}"));
        made.chain(configured).map(|name| out.join(name)).collect()
    }

    #[tokio::test]
    async fn no_repository_hook_runs_on_any_call() {
        let (dir, root) = repo().await;
        let d = diag(dir.path());
        let git = Git::new(SpawnRunner);
        let out = tempfile::tempdir().unwrap();
        let ran = hooks_that_record(&root, out.path()).await;
        run(&root, &["branch", "side"]).await;

        // The control: plain git runs the hooks, so the check below means something.
        run(&root, &["switch", "-q", "side"]).await;
        run(&root, &["switch", "-q", "main"]).await;
        assert!(ran[0].exists());
        for marker in &ran {
            let _ = std::fs::remove_file(marker);
        }

        write(&root, "readme.md", "changed\n");
        git.status(&d, &root).await;
        git.stage(&d, &root, &["readme.md".into()]).await;
        git.unstage(&d, &root, &["readme.md".into()]).await;
        git.stage(&d, &root, &["readme.md".into()]).await;
        assert_eq!(git.commit(&d, &root, "update").await["success"], true);
        assert_eq!(git.checkout(&d, &root, "side").await["success"], true);
        let left: Vec<_> = ran.iter().filter(|marker| marker.exists()).collect();
        assert!(left.is_empty(), "hooks ran: {left:?}");
    }

    #[tokio::test]
    async fn empty_commit_message_is_refused() {
        let (dir, root) = repo().await;
        let out = Git::new(SpawnRunner)
            .commit(&diag(dir.path()), &root, "   ")
            .await;
        assert_eq!(out["success"], false);
    }

    #[tokio::test]
    async fn leading_dash_path_is_kept_as_a_path() {
        let (dir, root) = repo().await;
        write(&root, "-flag.txt", "x\n");
        let out = Git::new(SpawnRunner)
            .stage(&diag(dir.path()), &root, &["-flag.txt".into()])
            .await;
        assert_eq!(out["success"], true);
    }

    #[test]
    fn log_count_defaults_and_caps() {
        assert_eq!(log_count(None), 50);
        assert_eq!(log_count(Some(0.0)), 50);
        assert_eq!(log_count(Some(7.9)), 7);
        assert_eq!(log_count(Some(100_000.0)), MAX_LOG_ENTRIES);
    }

    #[test]
    fn clip_diff_keeps_whole_lines_under_budget() {
        let text = "a\n".repeat(MAX_DIFF_CHARS);
        let clipped = clip_diff(&text);
        assert!(clipped.encode_utf16().count() <= MAX_DIFF_CHARS);
        assert!(clipped.ends_with('\n'));
    }
}
