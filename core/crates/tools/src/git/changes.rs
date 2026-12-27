//! Every changed file with its line counts, whatever its size, and the text of those short enough to send along.
//! A file whose text was left out is read again by its own path.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::Read as _;
use std::path::{Component, Path};

use serde::{Deserialize, Serialize};

use super::{Git, GitError, GitRun, GitRunner, Kind, MAX_DIFF_FILES, args, first_line, tail_lines};

/// Changed lines past which a file's text waits until it is asked for by itself.
pub const LONG_FILE_LINES: u64 = 2_000;
/// The same for one file's text, since one line can be a whole bundle.
const LONG_FILE_BYTES: usize = 200_000;
/// How many changed lines and how much text all files of one answer hold together.
const MAX_ANSWER_LINES: u64 = 20_000;
const MAX_ANSWER_BYTES: usize = 1_000_000;
/// How many new files are opened to count their lines, and how much of them is read. The others are only named.
pub const MAX_COUNTED_FILES: usize = 500;
const MAX_COUNTED_BYTES: u64 = 32 * 1024 * 1024;
/// Git takes a file with a zero byte this early for a binary one.
const BINARY_CHECK_BYTES: usize = 8_000;
const SUBMODULE_MODE: &str = "160000";
/// How many files `describe_changes` names, as a status does.
const MAX_DESCRIBED_FILES: usize = super::MAX_STATUS_FILES;

/// What the changes are measured against.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Compared<'a> {
    /// Everything not committed yet: staged, unstaged and new files.
    LastCommit,
    /// What one commit did to its first parent.
    Commit(&'a str),
}

/// Which changes are asked for. With a path, that file's text comes at any length.
#[derive(Debug, Clone, Copy)]
pub struct ChangesQuery<'a> {
    pub compared: Compared<'a>,
    pub path: Option<&'a str>,
    /// The earlier name of a renamed file, without which git shows it as a new one.
    pub from: Option<&'a str>,
    pub ignore_whitespace: bool,
}

/// One changed file. `added` and `removed` are missing for a binary file and for one that was not counted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub kind: Kind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub added: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub removed: Option<u64>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub binary: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub submodule: bool,
    /// The file's permissions before and after, when they changed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub modes: Option<[String; 2]>,
    /// The file's own patch. Missing when it was left out for its length.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub diff: Option<String>,
}

/// Every changed file. `skipped` counts the ones the guard keeps back, `uncounted` the new ones that were only named.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Changes {
    pub files: Vec<ChangedFile>,
    pub skipped: usize,
    pub uncounted: usize,
}

fn is_false(value: &bool) -> bool {
    !value
}

impl ChangedFile {
    /// A file that is only named so far.
    pub fn new(path: &str, kind: Kind) -> Self {
        Self {
            path: path.to_owned(),
            from: None,
            kind,
            added: None,
            removed: None,
            binary: false,
            submodule: false,
            modes: None,
            diff: None,
        }
    }

    /// Whether the guard lets both names of the file be shown.
    pub fn allowed(&self, root: &Path, allow: &(impl Fn(&Path) -> bool + ?Sized)) -> bool {
        let mut names = [Some(&self.path), self.from.as_ref()].into_iter().flatten();
        names.all(|name| allow(&root.join(name)))
    }

    fn lines(&self) -> u64 {
        self.added.unwrap_or(0) + self.removed.unwrap_or(0)
    }

    /// The `diff --git` line git writes above this file's patch.
    fn header(&self) -> String {
        let from = self.from.as_deref().unwrap_or(&self.path);
        format!(
            "diff --git {} {}",
            quoted("a/", from),
            quoted("b/", &self.path)
        )
    }
}

impl<R: GitRunner> Git<R> {
    /// Every file changed since the last commit or in one commit. `allow` drops guarded files by path.
    pub async fn changes(
        &self,
        root: &Path,
        query: &ChangesQuery<'_>,
        allow: impl Fn(&Path) -> bool,
    ) -> Result<Changes, GitError> {
        let paths: Vec<&str> = [query.path, query.from].into_iter().flatten().collect();
        if !paths.iter().all(|path| stays_inside(path)) {
            return Err(GitError::Failed(
                "That path is outside the project.".to_owned(),
            ));
        }
        if !self.available().await {
            return Err(GitError::NotInstalled);
        }
        if self.prefix_of(root).await.is_none() {
            return Err(GitError::NotRepository);
        }
        let Some(mut common) = self.disarm_filters(root).await else {
            return Err(GitError::Refused);
        };
        let revision = match query.compared {
            Compared::Commit(hash) if is_hash(hash) => {
                common.extend(args(&["show", "--format=", "--diff-merges=first-parent"]));
                hash.to_owned()
            }
            Compared::Commit(_) => {
                return Err(GitError::Failed("That is not a commit.".to_owned()));
            }
            Compared::LastCommit => {
                common.push("diff".to_owned());
                self.last_commit(root).await?
            }
        };
        // `dirty` compares only the commit a submodule stands at, so no git runs inside it with its own config.
        common.extend(args(&[
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            "--ignore-submodules=dirty",
            "--submodule=short",
            "--src-prefix=a/",
            "--dst-prefix=b/",
            "--relative",
        ]));
        if query.ignore_whitespace {
            common.push("-w".to_owned());
        }

        let scope = if paths.is_empty() { vec!["."] } else { paths };
        let listed = self
            .list_changes(root, &common, Some(&revision), &scope)
            .await?;
        let total = listed.len();
        let mut files: Vec<ChangedFile> = listed
            .into_iter()
            .filter(|file| file.allowed(root, &allow))
            .collect();
        let skipped = total - files.len();

        let mut room = Room::new(query.path.is_some());
        self.add_texts(root, &common, &revision, &mut files, &mut room)
            .await;

        let mut uncounted = 0;
        if query.compared == Compared::LastCommit {
            let names = self.new_files(root, &scope).await?;
            let new = names
                .into_iter()
                .filter(|name| allow(&root.join(name)))
                .collect();
            let (mut added, left) = read_new_files(root, new, &mut room).await;
            uncounted = left;
            files.append(&mut added);
        }
        Ok(Changes {
            files,
            skipped,
            uncounted,
        })
    }

    /// What uncommitted work is compared with: the last commit, or nothing at all before the first one.
    async fn last_commit(&self, root: &Path) -> Result<String, GitError> {
        let verify = args(&["rev-parse", "--verify", "-q", "HEAD^{commit}"]);
        let head = self.git(root, &verify).await;
        if head.code == 0 {
            return Ok("HEAD".to_owned());
        }
        // Asked and not written down, because its name depends on the repository's hash.
        let empty = self
            .git(root, &args(&["hash-object", "-t", "tree", "/dev/null"]))
            .await;
        match empty.code {
            0 => Ok(draggy_js::trim(&empty.stdout).to_owned()),
            _ => Err(failed("empty tree failed", &empty)),
        }
    }

    /// The changed files with their counts. Counting reads every file, so when that takes too long they are only named.
    pub(super) async fn list_changes(
        &self,
        root: &Path,
        common: &[String],
        revision: Option<&str>,
        scope: &[&str],
    ) -> Result<Vec<ChangedFile>, GitError> {
        let ask = |options: &[&str]| {
            let mut argv = common.to_vec();
            argv.extend(args(options));
            argv.extend(revision.map(str::to_owned));
            argv.push("--".to_owned());
            argv.extend(args(scope));
            argv
        };
        let mut listed = self.git(root, &ask(&["--raw", "--numstat", "-z"])).await;
        if listed.unfinished {
            listed = self.git(root, &ask(&["--raw", "-z"])).await;
        }
        match listed.code {
            0 => Ok(parse_changes(&listed.stdout)),
            _ => Err(failed("change list failed", &listed)),
        }
    }

    /// Gives the files their patches, as many whole ones as there is room for.
    async fn add_texts(
        &self,
        root: &Path,
        common: &[String],
        revision: &str,
        files: &mut [ChangedFile],
        room: &mut Room,
    ) {
        let mut argv = common.to_vec();
        argv.extend([revision.to_owned(), "--".to_owned()]);
        let first = argv.len();
        let mut places: HashMap<String, usize> = HashMap::new();
        for (index, file) in files.iter().enumerate() {
            let names = 1 + usize::from(file.from.is_some());
            if argv.len() - first + names > MAX_DIFF_FILES {
                break;
            }
            if room.takes_lines(file.lines()) {
                argv.extend(file.from.clone());
                argv.push(file.path.clone());
                places.insert(file.header(), index);
            }
        }
        if places.is_empty() {
            return;
        }
        let run = self.git(root, &argv).await;
        if run.code != 0 {
            failed("change text failed", &run);
            return;
        }
        for patch in patches(&run.stdout) {
            let header = patch.split('\n').next().unwrap_or_default();
            let Some(file) = places.get(header).map(|index| &mut files[*index]) else {
                continue;
            };
            // A file that turned into a link has two patches, one for each.
            match &mut file.diff {
                Some(text) => text.push_str(patch),
                None if room.takes_bytes(patch.len()) => file.diff = Some(patch.to_owned()),
                None => {}
            }
        }
    }

    /// The files git does not know yet and is not told to ignore.
    async fn new_files(&self, root: &Path, scope: &[&str]) -> Result<Vec<String>, GitError> {
        let mut argv = args(&["ls-files", "--others", "--exclude-standard", "-z", "--"]);
        argv.extend(args(scope));
        let listed = self.git(root, &argv).await;
        match listed.code {
            0 => Ok(names(&listed.stdout).map(str::to_owned).collect()),
            _ => Err(failed("new file list failed", &listed)),
        }
    }
}

/// What still fits into one answer. A file asked for by itself has all the room git's own output has.
struct Room {
    alone: bool,
    lines: u64,
    bytes: usize,
}

impl Room {
    fn new(alone: bool) -> Self {
        Self {
            alone,
            lines: MAX_ANSWER_LINES,
            bytes: MAX_ANSWER_BYTES,
        }
    }

    fn takes_lines(&mut self, lines: u64) -> bool {
        let fits = self.alone || (lines <= LONG_FILE_LINES && lines <= self.lines);
        if fits {
            self.lines = self.lines.saturating_sub(lines);
        }
        fits
    }

    fn takes_bytes(&mut self, bytes: usize) -> bool {
        let fits = self.alone || (bytes <= LONG_FILE_BYTES && bytes <= self.bytes);
        if fits {
            self.bytes = self.bytes.saturating_sub(bytes);
        }
        fits
    }
}

/// Reads new files off the runtime: the first ones with counts and text, the others by name. Also says how many those are.
async fn read_new_files(
    root: &Path,
    names: Vec<String>,
    room: &mut Room,
) -> (Vec<ChangedFile>, usize) {
    let folder = root.to_path_buf();
    let read = tokio::task::spawn_blocking(move || {
        let mut left = MAX_COUNTED_BYTES;
        let mut uncounted = 0;
        let files: Vec<(ChangedFile, Option<String>)> = names
            .iter()
            .enumerate()
            .map(|(index, name)| {
                let mut file = ChangedFile::new(name, Kind::Untracked);
                let content = (index < MAX_COUNTED_FILES)
                    .then(|| new_content(&folder.join(name), &mut left))
                    .flatten();
                let Some((mode, bytes)) = content else {
                    uncounted += 1;
                    return (file, None);
                };
                if bytes.iter().take(BINARY_CHECK_BYTES).any(|byte| *byte == 0) {
                    file.binary = true;
                    return (file, None);
                }
                let text = String::from_utf8_lossy(&bytes);
                file.added = Some(text.split_inclusive('\n').count() as u64);
                file.removed = Some(0);
                let patch = new_file_patch(&file.header(), name, mode, &text);
                (file, Some(patch))
            })
            .collect();
        (files, uncounted)
    });
    let (read, uncounted) = read.await.unwrap_or_default();
    let files = read
        .into_iter()
        .map(|(mut file, patch)| {
            file.diff =
                patch.filter(|text| room.takes_lines(file.lines()) && room.takes_bytes(text.len()));
            file
        })
        .collect();
    (files, uncounted)
}

/// A new file's mode and bytes as git would store them, so a link is its target's name and is never followed.
fn new_content(path: &Path, left: &mut u64) -> Option<(&'static str, Vec<u8>)> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() {
        let target = fs::read_link(path).ok()?;
        return Some(("120000", target.to_string_lossy().into_owned().into_bytes()));
    }
    if !meta.is_file() || meta.len() > *left {
        return None;
    }
    let mut bytes = Vec::new();
    File::open(path)
        .ok()?
        .take(*left)
        .read_to_end(&mut bytes)
        .ok()?;
    *left -= bytes.len() as u64;
    Some((mode_of(&meta), bytes))
}

#[cfg(unix)]
fn mode_of(meta: &fs::Metadata) -> &'static str {
    use std::os::unix::fs::PermissionsExt as _;
    if meta.permissions().mode() & 0o100 == 0 {
        "100644"
    } else {
        "100755"
    }
}

#[cfg(not(unix))]
fn mode_of(_meta: &fs::Metadata) -> &'static str {
    "100644"
}

/// The patch that adds a whole file, as git writes it.
fn new_file_patch(header: &str, name: &str, mode: &str, text: &str) -> String {
    let count = text.split_inclusive('\n').count();
    let mut patch = format!("{header}\nnew file mode {mode}\n");
    if count == 0 {
        return patch;
    }
    let range = if count == 1 {
        "+1".to_owned()
    } else {
        format!("+1,{count}")
    };
    let _ = write!(
        patch,
        "--- /dev/null\n+++ {}\n@@ -0,0 {range} @@\n",
        quoted("b/", name)
    );
    for line in text.split_inclusive('\n') {
        patch.push('+');
        patch.push_str(line);
    }
    if !text.ends_with('\n') {
        patch.push_str("\n\\ No newline at end of file\n");
    }
    patch
}

fn names(text: &str) -> impl Iterator<Item = &str> {
    text.split('\0').filter(|name| !name.is_empty())
}

/// Reads `--raw --numstat -z`: first a record per file with its modes and kind, then one per file with its counts.
pub fn parse_changes(text: &str) -> Vec<ChangedFile> {
    let mut files: Vec<ChangedFile> = Vec::new();
    let mut places: HashMap<String, usize> = HashMap::new();
    let mut tokens = text.trim_start_matches('\n').split('\0');
    while let Some(token) = tokens.next() {
        if let Some(record) = token.strip_prefix(':') {
            let fields: Vec<&str> = record.split(' ').collect();
            let [before, after, _, _, status] = fields[..] else {
                continue;
            };
            let Some(first) = tokens.next() else { break };
            let moved = status.starts_with(['R', 'C']);
            let path = if moved {
                tokens.next().unwrap_or(first)
            } else {
                first
            };
            let mut file = ChangedFile::new(path, kind_of(status));
            file.from = status.starts_with('R').then(|| first.to_owned());
            file.submodule = [before, after].contains(&SUBMODULE_MODE);
            let both = before != "000000" && after != "000000";
            file.modes = (both && before != after).then(|| [before.to_owned(), after.to_owned()]);
            places.insert(path.to_owned(), files.len());
            files.push(file);
            continue;
        }
        let mut fields = token.splitn(3, '\t');
        let (Some(added), Some(removed), Some(name)) =
            (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        // A rename leaves the name empty and gives both names after it.
        let path = if name.is_empty() {
            tokens.next();
            tokens.next().unwrap_or_default()
        } else {
            name
        };
        if let Some(file) = places.get(path).map(|index| &mut files[*index]) {
            file.binary = added == "-";
            file.added = added.parse().ok();
            file.removed = removed.parse().ok();
        }
    }
    files
}

fn kind_of(status: &str) -> Kind {
    match status.as_bytes().first() {
        Some(b'A' | b'C') => Kind::Added,
        Some(b'D') => Kind::Deleted,
        Some(b'R') => Kind::Renamed,
        Some(b'U') => Kind::Conflicted,
        _ => Kind::Modified,
    }
}

/// Cuts git's output into one patch per file. Lines of code always start with a sign, so none looks like a header.
fn patches(text: &str) -> impl Iterator<Item = &str> {
    let starts: Vec<usize> = text
        .match_indices("diff --git ")
        .map(|(at, _)| at)
        .filter(|at| *at == 0 || text.as_bytes()[at - 1] == b'\n')
        .collect();
    let ends: Vec<usize> = starts.iter().skip(1).copied().chain([text.len()]).collect();
    starts
        .into_iter()
        .zip(ends)
        .map(|(start, end)| &text[start..end])
}

/// A name as git writes it in a patch: in quotes, with escapes, once it holds a quote, a backslash or a control character.
fn quoted(prefix: &str, name: &str) -> String {
    if !name
        .chars()
        .any(|c| c.is_ascii_control() || c == '"' || c == '\\')
    {
        return format!("{prefix}{name}");
    }
    let mut out = format!("\"{prefix}");
    for c in name.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            c if c.is_ascii_control() => {
                let _ = write!(out, "\\{:03o}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The changed files as text for the model, one per line, for a diff that was too long to show whole.
pub fn describe_changes(files: &[ChangedFile]) -> String {
    let mut lines = vec!["Every changed file, with its added and removed lines:".to_owned()];
    lines.extend(files.iter().take(MAX_DESCRIBED_FILES).map(|file| {
        let place = match &file.from {
            Some(from) => format!("{from} -> {}", file.path),
            None => file.path.clone(),
        };
        let counts = match (file.added, file.removed) {
            (Some(added), Some(removed)) => format!("+{added} -{removed}"),
            _ if file.binary => "(binary)".to_owned(),
            _ => "(not counted)".to_owned(),
        };
        format!("{} {place} {counts}", file.kind.letter())
    }));
    if files.len() > MAX_DESCRIBED_FILES {
        lines.push(format!("and {} more", files.len() - MAX_DESCRIBED_FILES));
    }
    lines.join("\n")
}

/// Whether a path the page named stays below the project folder when read as plain folders and names.
fn stays_inside(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

fn is_hash(text: &str) -> bool {
    (4..=64).contains(&text.len()) && text.chars().all(|c| c.is_ascii_hexdigit())
}

fn failed(what: &'static str, run: &GitRun) -> GitError {
    tracing::error!(target: "files.git", code = run.code, stderrTail = tail_lines(&run.stderr).as_deref(), "{what}");
    GitError::Failed(first_line(&run.stderr))
}
