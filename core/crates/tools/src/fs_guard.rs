//! The path policy behind every file tool: a path is resolved, symlinks followed, and checked against the folders the
//! conversation was given. Refusal messages are the ones the model reads back.

use std::fs;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

use draggy_js::paths::elsewhere;
use unicode_normalization::UnicodeNormalization;

/// How much of a file is worth handing to a model in one go.
pub const MAX_READ_BYTES: u64 = 2 * 1024 * 1024;
/// The leading bytes searched for a NUL, the way editors guess whether a file is text.
const TEXT_PROBE_BYTES: usize = 8_000;

/// Folders that are never opened, even inside a granted root. Matched case-insensitively.
const DENIED_SEGMENTS: [&str; 9] = [
    ".ssh",
    ".aws",
    ".gnupg",
    ".gpg",
    ".docker",
    ".kube",
    ".password-store",
    "keychains",
    "credentials.d",
];

/// Refused by the shape of the name. The JS patterns are /i without /u, which fold ASCII letters only.
fn is_denied_file(lower: &str) -> bool {
    let env = lower == ".env" || lower.starts_with(".env.");
    let key = lower.strip_prefix("id_").is_some_and(|rest| {
        ["rsa", "dsa", "ecdsa", "ed25519"]
            .iter()
            .any(|kind| rest.starts_with(kind))
    });
    let secret_extension = [".pem", ".pfx", ".p12", ".key", ".keystore"]
        .iter()
        .any(|ext| lower.ends_with(ext));
    let exact = [
        ".netrc",
        ".npmrc",
        ".pypirc",
        "credentials",
        ".git-credentials",
    ]
    .contains(&lower);
    env || key || secret_extension || exact
}

/// A name that is never opened. Folder walks use it too, so a search cannot read what a named path would refuse.
/// The name is tested as given and as NFKC-folded, so a Kelvin sign is a k, as in fsGuard.cjs.
pub fn is_denied_name(name: &str) -> bool {
    let folded: String = name.nfkc().collect();
    is_denied_form(name) || is_denied_form(&folded)
}

/// One spelling of a name. Folder names fold with the full Unicode lowercase; file names fold ASCII only.
fn is_denied_form(name: &str) -> bool {
    let segment = name.to_lowercase();
    DENIED_SEGMENTS.contains(&segment.as_str()) || is_denied_file(&name.to_ascii_lowercase())
}

/// Whether any part of a path, split on either separator, is a denied name.
fn has_denied_part(target: &str) -> bool {
    target
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .any(is_denied_name)
}

/// Ops that change what is on disk. They may not reach into a repository's .git folder.
const WRITE_OPS: [&str; 4] = ["write", "edit", "move", "remove"];

/// Whether any part of a path is a .git folder, matched case-insensitively for Windows and macOS.
fn has_git_part(target: &str) -> bool {
    target
        .split(['/', '\\'])
        .any(|part| part.eq_ignore_ascii_case(".git"))
}

/// A refusal the model reads back. Each one is logged at WARN with the op and the rule that matched.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{0}")]
pub struct Refusal(pub String);

fn refuse(op: &str, rule: &'static str, message: &str) -> Refusal {
    tracing::warn!(target: "files.guard", op, rule, "denied");
    Refusal(message.to_owned())
}

/// A refusal that names the file it was about. Only the file name is logged, so the folder layout stays out.
fn refuse_at(op: &str, rule: &'static str, message: &str, path: &Path) -> Refusal {
    tracing::warn!(target: "files.guard", op, rule, file = %file_name(path), "denied");
    Refusal(message.to_owned())
}

/// The op a log line names; a caller that gave none is a plain resolve.
fn op_or_default(op: &'static str) -> &'static str {
    if op.is_empty() { "resolve" } else { op }
}

/// The file name of a path, for the log.
fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
}

/// Failure to read a file: a refusal the model can read, or an I/O error the caller must handle.
#[derive(Debug, thiserror::Error)]
pub enum ReadError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("could not read the file: {0}")]
    Io(#[from] io::Error),
}

/// Whether a request must name something that exists, and whether missing folders on the way may be made.
/// `op` names the caller's operation in the log.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ResolveOptions {
    pub must_exist: bool,
    pub create_parents: bool,
    pub op: &'static str,
}

/// Text a model can work with: its contents and the size on disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextFile {
    pub text: String,
    pub bytes: u64,
    /// False when the text was read with losses, so it must not be written back.
    pub utf8: bool,
}

/// Lexical resolution, like Node's path.resolve: `.` and `..` collapse, nothing touches the disk.
pub fn lexical(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                }
            }
            Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// `lexical` against the current folder when the path is relative.
fn resolve_path(path: &Path) -> PathBuf {
    if path.is_absolute() {
        return lexical(path);
    }
    match std::env::current_dir() {
        Ok(cwd) => lexical(&cwd.join(path)),
        Err(_) => lexical(path),
    }
}

/// The steps from `from` to `to`, joined with "/", the way Node's path.relative gives them for absolute paths.
pub(crate) fn relative_text(from: &Path, to: &Path) -> String {
    let from = lexical(from);
    let to = lexical(to);
    let from_parts: Vec<Component> = from.components().collect();
    let to_parts: Vec<Component> = to.components().collect();
    let common = from_parts
        .iter()
        .zip(&to_parts)
        .take_while(|(a, b)| a == b)
        .count();
    let mut steps: Vec<String> = vec!["..".to_owned(); from_parts.len() - common];
    steps.extend(
        to_parts[common..]
            .iter()
            .map(|part| part.as_os_str().to_string_lossy().into_owned()),
    );
    steps.join("/")
}

/// Is `target` the folder itself or something under it? Both are compared after resolution.
pub fn is_inside(folder: &Path, target: &Path) -> bool {
    let relative = relative_text(folder, target);
    // TS quirk: a child whose name starts with two dots is refused as outside, as the JS check does.
    relative.is_empty() || !relative.starts_with("..")
}

/// The real path of `path`, or of its deepest existing folder with the rest added, so a folder made later still matches.
fn real_form(path: &Path) -> Option<PathBuf> {
    if let Ok(real) = fs::canonicalize(path) {
        return Some(real);
    }
    let base = nearest_existing(path)?;
    let real = fs::canonicalize(&base).ok()?;
    Some(real.join(path.strip_prefix(&base).ok()?))
}

/// Inside a protected folder and not inside the conversation's own chat folder.
fn is_protected(target: &Path, forms: &[PathBuf], own: &[PathBuf]) -> bool {
    forms.iter().any(|form| is_inside(form, target))
        && !own.iter().any(|one| is_inside(one, target))
}

/// The rule every request passes through. Protected paths are Draggy's own storage, compared both as written and as
/// their real path, since a request is compared after `canonicalize` (the `\?\` prefix on Windows, links elsewhere).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Guard {
    protected: Vec<PathBuf>,
}

/// What the guard needs to judge many paths under one folder, looked up once.
pub struct Scope {
    forms: Vec<PathBuf>,
    own: Vec<PathBuf>,
    root: PathBuf,
    real_root: Option<PathBuf>,
}

impl Scope {
    /// Whether a path found by walking the folder may be opened, judged by its path and by its real path.
    pub fn allows(&self, target: &Path) -> bool {
        let resolved = resolve_path(target);
        if is_protected(&resolved, &self.forms, &self.own) {
            return false;
        }
        if let (Some(real_root), Ok(rest)) = (&self.real_root, resolved.strip_prefix(&self.root))
            && is_protected(&real_root.join(rest), &self.forms, &self.own)
        {
            return false;
        }
        !has_denied_part(&resolved.to_string_lossy())
    }
}

impl Guard {
    /// Each protected folder as written and as its real path, looked up now.
    fn forms(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        for one in &self.protected {
            out.push(one.clone());
            if let Some(real) = real_form(one).filter(|real| real != one) {
                out.push(real);
            }
        }
        out
    }

    /// A chat without a project works in `<data>/chats/<id>`. That folder, written and real, when `root` is one and is
    /// not itself a link.
    fn own_chat_folder(root: &Path, forms: &[PathBuf]) -> Vec<PathBuf> {
        let written = resolve_path(root);
        if fs::symlink_metadata(&written).map_or(true, |meta| meta.file_type().is_symlink()) {
            return Vec::new();
        }
        let Ok(real) = fs::canonicalize(&written) else {
            return Vec::new();
        };
        let chats: Vec<PathBuf> = forms.iter().map(|form| form.join("chats")).collect();
        let under = |path: &Path| {
            path.parent()
                .is_some_and(|parent| chats.iter().any(|one| one == parent))
        };
        if under(&written) && under(&real) {
            vec![written, real]
        } else {
            Vec::new()
        }
    }

    /// The rule for walking `root`, as a search does.
    pub fn scope(&self, root: &Path) -> Scope {
        let forms = self.forms();
        let own = Self::own_chat_folder(root, &forms);
        let root = resolve_path(root);
        let real_root = fs::canonicalize(&root).ok();
        Scope {
            forms,
            own,
            root,
            real_root,
        }
    }

    pub fn new(protected: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            protected: protected
                .into_iter()
                .filter(|path| !path.as_os_str().is_empty())
                .map(|path| resolve_path(&path))
                .collect(),
        }
    }

    /// Turns a requested path into one a tool may touch, or the reason it may not. Relative paths resolve against the
    /// first root, the project.
    pub fn resolve_within(
        &self,
        roots: &[PathBuf],
        requested: &str,
        options: ResolveOptions,
    ) -> Result<PathBuf, Refusal> {
        let op = op_or_default(options.op);
        let asked = draggy_js::trim(requested);
        if asked.is_empty() {
            return Err(refuse(op, "empty", "No file was named."));
        }

        let folders: Vec<&Path> = roots
            .iter()
            .filter(|root| !root.as_os_str().is_empty())
            .map(PathBuf::as_path)
            .collect();
        let Some(first) = folders.first() else {
            return Err(refuse(
                op,
                "no-folder",
                "This conversation has no folder to work in. Open a project first.",
            ));
        };

        // A path with a NUL means one thing to this check and another to the system call beneath it.
        if asked.contains('\0') {
            return Err(refuse(op, "null-byte", "That file name is not usable."));
        }

        let joined = if Path::new(asked).is_absolute() {
            PathBuf::from(asked)
        } else {
            first.join(asked)
        };
        let absolute = resolve_path(&joined);

        // Decided by the text alone, before the disk is asked. A project that lies on a share keeps its own files.
        let is_elsewhere =
            elsewhere(asked).is_some() || elsewhere(&absolute.to_string_lossy()).is_some();
        let in_own_folder = || {
            folders.iter().any(|folder| {
                is_inside(&resolve_path(folder), &absolute)
                    || fs::canonicalize(folder).is_ok_and(|real| is_inside(&real, &absolute))
            })
        };
        if is_elsewhere && !in_own_folder() {
            return Err(refuse(
                op,
                "network-or-device",
                "That path is outside the folder this conversation can reach.",
            ));
        }

        let exists = absolute.exists();
        if options.must_exist && !exists {
            let name = absolute
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            return Err(refuse(op, "not-found", &format!("There is no {name}.")));
        }

        // exists() is false for a dangling link, so only the link itself shows it; a write would follow it out of the folder.
        if !exists
            && fs::symlink_metadata(&absolute).is_ok_and(|meta| meta.file_type().is_symlink())
        {
            return Err(refuse(
                op,
                "dangling_link",
                "That is a link to a file that is not there, so Draggy will not create it.",
            ));
        }

        // A new file inherits its folder, so the folder is what must be real. Parents may be made by the write.
        let anchor = if exists {
            Some(absolute.clone())
        } else if absolute.parent().is_some_and(Path::exists) {
            absolute.parent().map(Path::to_path_buf)
        } else if options.create_parents {
            nearest_existing(&absolute)
        } else {
            None
        };
        let real_anchor = anchor
            .as_deref()
            .and_then(|path| fs::canonicalize(path).ok());
        let (Some(anchor), Some(real_anchor)) = (anchor, real_anchor) else {
            return Err(refuse(op, "missing-folder", "That folder does not exist."));
        };

        // Whatever of the path was still missing is rebuilt onto the real ancestor, so a symlink along the way is followed.
        let resolved = if exists {
            real_anchor
        } else {
            match absolute.strip_prefix(&anchor) {
                Ok(rest) if !rest.as_os_str().is_empty() => real_anchor.join(rest),
                _ => real_anchor,
            }
        };

        let inside = folders
            .iter()
            .any(|folder| fs::canonicalize(folder).is_ok_and(|real| is_inside(&real, &resolved)));
        if !inside {
            tracing::warn!(target: "files.guard", op, rule = "outside-project", file = %file_name(&resolved), roots = folders.len(), "denied");
            return Err(Refusal(
                "That path is outside the folder this conversation can reach.".to_owned(),
            ));
        }

        let forms = self.forms();
        let own: Vec<PathBuf> = folders
            .iter()
            .flat_map(|folder| Self::own_chat_folder(folder, &forms))
            .collect();
        if is_protected(&resolved, &forms, &own) {
            return Err(refuse_at(
                op,
                "protected-storage",
                "That is Draggy's own storage, which is not yours to edit.",
                &resolved,
            ));
        }

        let shown = resolved.to_string_lossy();
        if has_denied_part(&shown) {
            return Err(refuse_at(
                op,
                "blocked-name",
                "That file holds credentials, so Draggy does not open it. Tell the user what you need and let them do it.",
                &resolved,
            ));
        }

        // Git runs what .git/config and .git/hooks name, so a tool that changes files never touches the repository's own folder.
        if WRITE_OPS.contains(&op) && has_git_part(&shown) {
            return Err(refuse_at(
                op,
                "git-folder",
                "That is inside .git, where a change can make git run a program. Tell the user what you need and let them do it.",
                &resolved,
            ));
        }

        tracing::debug!(target: "files.guard", op, file = %file_name(&resolved), "allowed");
        Ok(resolved)
    }

    /// Whether a path found by walking a folder may be opened: not Draggy's storage, and no denied part.
    pub fn is_readable(&self, target: &Path) -> bool {
        let resolved = resolve_path(target);
        if is_protected(&resolved, &self.forms(), &[]) {
            return false;
        }
        !has_denied_part(&resolved.to_string_lossy())
    }
}

/// The deepest folder above `target` that exists, or None when none does.
fn nearest_existing(target: &Path) -> Option<PathBuf> {
    let mut current = target;
    loop {
        let parent = current.parent()?;
        if parent.exists() {
            return Some(parent.to_path_buf());
        }
        current = parent;
    }
}

/// Text a model can work with, or the reason it cannot. A file over `limit` is refused, not cut.
pub fn read_text(file: &Path, limit: u64, op: &'static str) -> Result<TextFile, ReadError> {
    let (bytes, size) = read_checked(file, limit, op)?;
    Ok(TextFile {
        utf8: is_utf8_text(&bytes),
        text: String::from_utf8_lossy(&bytes).into_owned(),
        bytes: size,
    })
}

/// Like `read_text`, for a caller that writes the text back: a file that is not UTF-8 is refused,
/// since the lossy text would replace every other byte on disk and in the undo copy.
pub fn read_editable(file: &Path, limit: u64, op: &'static str) -> Result<TextFile, ReadError> {
    let (bytes, size) = read_checked(file, limit, op)?;
    let text = String::from_utf8(bytes).map_err(|_| {
        refuse(
            op_or_default(op),
            "not-utf8",
            "This file is not UTF-8 text, so Draggy will not edit it in place.",
        )
    })?;
    Ok(TextFile {
        text,
        bytes: size,
        utf8: true,
    })
}

/// Whether bytes are text Draggy can read and write back unchanged. UTF-16 is not: it shows as zero bytes.
pub fn is_utf8_text(bytes: &[u8]) -> bool {
    !has_nul(bytes) && std::str::from_utf8(bytes).is_ok()
}

fn has_nul(bytes: &[u8]) -> bool {
    bytes[..bytes.len().min(TEXT_PROBE_BYTES)].contains(&0)
}

/// What is known of a file before it is opened. Opening a pipe or a device could block the thread for ever.
pub(crate) fn readable(file: &Path, op: &'static str) -> Result<fs::Metadata, ReadError> {
    let op = op_or_default(op);
    // TS quirk: a missing file throws from statSync in the reference. Here it is the Io arm, the same failure by value.
    let meta = fs::metadata(file)?;
    if meta.is_dir() {
        return Err(refuse(op, "is-folder", "That is a folder, not a file.").into());
    }
    if !meta.is_file() {
        return Err(refuse(op, "not-regular", "That is not a regular file.").into());
    }
    Ok(meta)
}

fn read_checked(file: &Path, limit: u64, op: &'static str) -> Result<(Vec<u8>, u64), ReadError> {
    let meta = readable(file, op)?;
    let op = op_or_default(op);
    if meta.len() > limit {
        let kb = |bytes: u64| ((bytes as f64) / 1024.0).round() as u64;
        return Err(refuse(
            op,
            "too-large",
            &format!(
                "That file is {} KB, over the {} KB a single read allows. Ask for part of it instead.",
                kb(meta.len()),
                kb(limit)
            ),
        )
        .into());
    }

    let bytes = fs::read(file)?;
    if has_nul(&bytes) {
        return Err(refuse(op, "binary", "That file is not text.").into());
    }
    Ok((bytes, meta.len()))
}

/// Some whole lines of a text, as they stand there.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    pub text: String,
    /// The first and the last line, counted from one.
    pub first: u64,
    pub last: u64,
    /// More lines follow.
    pub more: bool,
}

/// `count` lines of a file from line `start` on, or all the rest without a count. The file may be over `limit`; the
/// lines end before they are.
pub fn read_lines(
    file: &Path,
    start: u64,
    count: Option<u64>,
    limit: u64,
    op: &'static str,
) -> Result<Lines, ReadError> {
    readable(file, op)?;
    let reader = BufReader::with_capacity(TEXT_PROBE_BYTES, fs::File::open(file)?);
    lines_from(reader, start, count, limit, op)
}

/// `read_lines` for a text that is open already.
pub fn lines_from(
    mut reader: impl BufRead,
    start: u64,
    count: Option<u64>,
    limit: u64,
    op: &'static str,
) -> Result<Lines, ReadError> {
    let op = op_or_default(op);
    let probe = reader.fill_buf()?;
    if probe[..probe.len().min(TEXT_PROBE_BYTES)].contains(&0) {
        return Err(refuse(op, "binary", "That file is not text.").into());
    }

    let first = start.max(1);
    let mut line = 1;
    while line < first && skip_line(&mut reader)? {
        line += 1;
    }
    if reader.fill_buf()?.is_empty() {
        let last = line - 1;
        let why = format!("There is no line {first}. The file ends after line {last}.");
        return Err(refuse(op, "past-the-end", &why).into());
    }

    let mut bytes = Vec::new();
    let mut next = first;
    while count.is_none_or(|count| next - first < count) {
        let held = bytes.len() as u64;
        let read = reader
            .by_ref()
            .take(limit - held + 1)
            .read_until(b'\n', &mut bytes)?;
        if read == 0 {
            break;
        }
        if bytes.len() as u64 > limit {
            if held == 0 {
                let kb = limit / 1024;
                let why = format!("Line {first} alone is over the {kb} KB a single read allows.");
                return Err(refuse(op, "too-large", &why).into());
            }
            bytes.truncate(held as usize);
            return Ok(lines(&bytes, first, next - 1, true));
        }
        next += 1;
    }
    let more = !reader.fill_buf()?.is_empty();
    Ok(lines(&bytes, first, next - 1, more))
}

fn lines(bytes: &[u8], first: u64, last: u64, more: bool) -> Lines {
    Lines {
        text: String::from_utf8_lossy(bytes).into_owned(),
        first,
        last,
        more,
    }
}

/// Goes past one line without holding it. False when there is none.
fn skip_line(reader: &mut impl BufRead) -> io::Result<bool> {
    let mut any = false;
    loop {
        let held = reader.fill_buf()?;
        if held.is_empty() {
            return Ok(any);
        }
        any = true;
        let end = held.iter().position(|byte| *byte == b'\n');
        let used = end.map_or(held.len(), |at| at + 1);
        reader.consume(used);
        if end.is_some() {
            return Ok(true);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_of_a_file_over_the_limit_is_read_whole_lines_at_a_time() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("big.log");
        let line = |n: usize| format!("line {n} {}\r\n", "x".repeat(90));
        let all: Vec<String> = (1..=300).map(line).collect();
        fs::write(&path, all.concat()).unwrap();
        const LIMIT: u64 = 10_000;
        assert!(read_text(&path, LIMIT, "read").is_err());

        let read = |start, count| read_lines(&path, start, count, LIMIT, "read").unwrap();
        let part = read(120, Some(3));
        assert_eq!(part.text, all[119..122].concat());
        assert_eq!((part.first, part.last, part.more), (120, 122, true));
        let end = read(299, Some(50));
        assert_eq!(end.text, all[298..].concat());
        assert_eq!((end.last, end.more), (300, false));

        // Without a count it goes on for as long as whole lines fit.
        let rest = read(100, None);
        assert!(rest.more && rest.text.len() as u64 <= LIMIT);
        assert_eq!(rest.text, all[99..rest.last as usize].concat());
        assert!(rest.text.len() + all[rest.last as usize].len() > LIMIT as usize);
    }

    #[test]
    fn a_part_that_cannot_be_read_says_why() {
        let dir = tempfile::tempdir().unwrap();
        let held = |name: &str, bytes: &[u8]| {
            let path = dir.path().join(name);
            fs::write(&path, bytes).unwrap();
            path
        };
        let why = |path: &Path, start| {
            read_lines(path, start, Some(2), 100, "read")
                .unwrap_err()
                .to_string()
        };
        let two = held("two.txt", b"one\ntwo\n");
        assert_eq!(
            why(&two, 3),
            "There is no line 3. The file ends after line 2."
        );
        assert_eq!(
            why(&two, 90),
            "There is no line 90. The file ends after line 2."
        );
        assert!(why(&held("long.txt", &[b'x'; 101]), 1).starts_with("Line 1 alone is over"));
        assert_eq!(
            why(&held("a.bin", b"a\0b\nc\n"), 2),
            "That file is not text."
        );
        assert_eq!(why(dir.path(), 1), "That is a folder, not a file.");
        // A file that ends without a line end has a last line all the same.
        let open = held("open.txt", b"one\ntwo");
        let last = read_lines(&open, 2, None, 100, "read").unwrap();
        assert_eq!(
            (last.text.as_str(), last.last, last.more),
            ("two", 2, false)
        );
    }

    #[test]
    fn an_editable_read_refuses_text_that_is_not_utf8() {
        let dir = tempfile::tempdir().unwrap();
        let latin1 = dir.path().join("legacy.ini");
        fs::write(&latin1, b"Gr\xf6\xdfe=1\r\n").unwrap();
        let utf8 = dir.path().join("modern.ini");
        fs::write(&utf8, "Gr\u{f6}\u{df}e=1\n").unwrap();

        let refused = read_editable(&latin1, 1024, "edit").unwrap_err();
        assert!(refused.to_string().contains("not UTF-8"), "{refused}");
        assert_eq!(
            read_text(&latin1, 1024, "read").unwrap().text,
            "Gr\u{fffd}\u{fffd}e=1\r\n"
        );
        assert_eq!(
            read_editable(&utf8, 1024, "edit").unwrap().text,
            "Gr\u{f6}\u{df}e=1\n"
        );
    }

    #[test]
    fn credential_folders_and_files_are_denied_by_name() {
        assert!(is_denied_name(".SSH"));
        assert!(is_denied_name(".env.production"));
        assert!(is_denied_name("id_ed25519"));
        assert!(is_denied_name("server.PEM"));
        assert!(is_denied_name("server.key"));
        assert!(!is_denied_name("keyboard.keys"));
        assert!(is_denied_name("credentials"));
        assert!(!is_denied_name(".envrc"));
        assert!(!is_denied_name("App.tsx"));
    }

    #[test]
    fn a_kelvin_sign_is_denied_as_the_k_it_folds_to() {
        assert!(is_denied_name(".\u{212A}eystore"));
        assert!(is_denied_name(".KEYSTORE"));
        assert!(is_denied_name(".\u{212A}UBE"));
        assert!(!is_denied_name(".\u{212A}eyboard"));
    }

    #[test]
    fn a_path_to_another_computer_is_refused_before_the_disk_is_asked_for_it() {
        let dir = tempfile::tempdir().unwrap();
        let roots = [dir.path().to_path_buf()];
        for must_exist in [true, false] {
            let options = ResolveOptions {
                must_exist,
                create_parents: !must_exist,
                op: "read",
            };
            let refused = Guard::new([])
                .resolve_within(&roots, "//host.invalid/share/a.png", options)
                .unwrap_err();
            // "There is no a.png." would mean that somebody looked.
            assert!(refused.0.contains("outside the folder"), "{refused}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_project_named_with_two_slashes_keeps_its_own_files() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a.txt"), "").unwrap();
        let project = PathBuf::from(format!("/{}", dir.path().display()));
        let named = project.join("a.txt").to_string_lossy().into_owned();
        let found = Guard::new([]).resolve_within(&[project], &named, ResolveOptions::default());
        assert!(found.is_ok(), "{found:?}");
    }

    #[test]
    fn writes_never_reach_into_a_git_folder_but_reads_do() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".git")).unwrap();
        fs::write(dir.path().join(".git").join("config"), "").unwrap();
        let roots = [dir.path().to_path_buf()];
        let guard = Guard::new([]);
        let check = |path: &str, op: &'static str, must_exist: bool| {
            let options = ResolveOptions {
                must_exist,
                create_parents: true,
                op,
            };
            guard.resolve_within(&roots, path, options).is_ok()
        };
        for op in WRITE_OPS {
            for path in [".git/config", ".GIT/hooks/pre-commit"] {
                assert!(!check(path, op, false), "{op} {path}");
            }
        }
        assert!(check(".git/config", "read", true));
        assert!(check("src/.github/x.yml", "write", false));
    }

    #[test]
    fn a_path_is_denied_when_any_part_of_it_is() {
        assert!(has_denied_part("/work/project/.ssh/config"));
        assert!(has_denied_part("/work/project\\.env"));
        assert!(!has_denied_part("/work/project/src/main.rs"));
    }

    #[test]
    fn lexical_resolution_stops_at_the_root() {
        assert_eq!(lexical(Path::new("/a/b/../../../c")), PathBuf::from("/c"));
        assert_eq!(lexical(Path::new("/a/./b//c/")), PathBuf::from("/a/b/c"));
    }

    /// A project root that holds Draggy's data folder, as when a project is opened at the home folder.
    fn project_with_storage() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("home");
        let data = root.join("Draggy");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("settings.json"), "{}").unwrap();
        (dir, root, data)
    }

    fn allows(guard: &Guard, root: &Path, path: &str, op: &'static str) -> bool {
        let options = ResolveOptions {
            must_exist: false,
            create_parents: true,
            op,
        };
        guard
            .resolve_within(&[root.to_path_buf()], path, options)
            .is_ok()
    }

    #[test]
    fn storage_is_refused_for_reads_and_writes() {
        let (_dir, root, data) = project_with_storage();
        let guard = Guard::new([data]);
        assert!(!allows(&guard, &root, "Draggy/settings.json", "read"));
        assert!(!allows(&guard, &root, "Draggy/settings.json", "write"));
        assert!(!allows(&guard, &root, "Draggy/new.json", "write"));
    }

    #[cfg(unix)]
    #[test]
    fn storage_named_through_a_link_is_refused() {
        let (dir, root, _data) = project_with_storage();
        std::os::unix::fs::symlink(&root, dir.path().join("link")).unwrap();
        let guard = Guard::new([dir.path().join("link").join("Draggy")]);
        assert!(!allows(&guard, &root, "Draggy/settings.json", "read"));
        assert!(!allows(&guard, &root, "Draggy/settings.json", "write"));
    }

    #[test]
    fn storage_made_after_the_guard_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("home");
        fs::create_dir_all(&root).unwrap();
        let guard = Guard::new([root.join("Draggy")]);
        assert!(!allows(&guard, &root, "Draggy/settings.json", "write"));
        fs::create_dir_all(root.join("Draggy")).unwrap();
        fs::write(root.join("Draggy").join("settings.json"), "{}").unwrap();
        assert!(!allows(&guard, &root, "Draggy/settings.json", "read"));
        assert!(!allows(&guard, &root, "Draggy/settings.json", "write"));
    }

    #[cfg(windows)]
    #[test]
    fn storage_named_in_another_case_with_a_trailing_separator_is_refused() {
        let (_dir, root, data) = project_with_storage();
        let shouted = format!("{}\\", data.to_string_lossy().to_uppercase());
        let guard = Guard::new([PathBuf::from(shouted)]);
        assert!(!allows(&guard, &root, "draggy/SETTINGS.json", "read"));
        assert!(!allows(&guard, &root, "DRAGGY\\new.json", "write"));
    }

    #[test]
    fn a_sibling_that_starts_with_the_storage_name_is_allowed() {
        let (_dir, root, data) = project_with_storage();
        for sibling in ["Draggy2", "Draggy-backup"] {
            fs::create_dir_all(root.join(sibling)).unwrap();
            fs::write(root.join(sibling).join("a.txt"), "a").unwrap();
        }
        let guard = Guard::new([data.clone()]);
        assert!(allows(&guard, &root, "Draggy2/a.txt", "read"));
        assert!(allows(&guard, &root, "Draggy-backup/a.txt", "write"));
        assert!(guard.is_readable(&root.join("Draggy2").join("a.txt")));
        assert!(!guard.is_readable(&data.join("settings.json")));
    }

    /// Draggy's data folder with a chat folder inside it, as a chat with no project gets one.
    fn storage_with_chats() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let (dir, _root, data) = project_with_storage();
        for chat in ["c1", "c2"] {
            fs::create_dir_all(data.join("chats").join(chat)).unwrap();
            fs::write(data.join("chats").join(chat).join("x.txt"), "x").unwrap();
        }
        fs::create_dir_all(data.join("bin").join("llama")).unwrap();
        fs::write(data.join("draggy.db"), "db").unwrap();
        fs::write(data.join("bin").join("llama").join("engine.dll"), "dll").unwrap();
        let chat = data.join("chats").join("c1");
        (dir, data, chat)
    }

    #[test]
    fn a_chat_reaches_its_own_folder_inside_storage() {
        let (_dir, data, chat) = storage_with_chats();
        let guard = Guard::new([data]);
        assert!(allows(&guard, &chat, "x.txt", "read"));
        assert!(allows(&guard, &chat, "x.txt", "write"));
        assert!(allows(&guard, &chat, "notes/new.md", "write"));
    }

    #[test]
    fn a_chat_cannot_reach_the_rest_of_storage() {
        let (_dir, data, chat) = storage_with_chats();
        let guard = Guard::new([data.clone()]);
        let elsewhere = [
            data.join("chats").join("c2").join("x.txt"),
            data.join("settings.json"),
            data.join("draggy.db"),
            data.join("bin").join("llama").join("engine.dll"),
        ];
        for path in elsewhere {
            let path = path.to_string_lossy();
            assert!(!allows(&guard, &chat, &path, "read"), "{path}");
            assert!(!allows(&guard, &chat, &path, "write"), "{path}");
        }
        assert!(!allows(&guard, &chat, "../c2/x.txt", "write"));
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_chat_folder_does_not_reach_the_rest_of_storage() {
        let (_dir, data, chat) = storage_with_chats();
        std::os::unix::fs::symlink(data.join("settings.json"), chat.join("s.json")).unwrap();
        let guard = Guard::new([data]);
        assert!(!allows(&guard, &chat, "s.json", "read"));
        assert!(!allows(&guard, &chat, "s.json", "write"));
    }

    /// A link to a folder: a symlink on Unix, a junction on Windows.
    fn link_folder(target: &Path, link: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(target, link).unwrap();
        #[cfg(windows)]
        crate::spawn::make_junction(link, target);
    }

    #[test]
    fn a_project_inside_storage_does_not_reach_it() {
        let (_dir, data, _chat) = storage_with_chats();
        let guard = Guard::new([data.clone()]);
        let cases = [
            (
                data.clone(),
                vec!["settings.json", "draggy.db", "chats/c2/x.txt"],
            ),
            (data.join("chats"), vec!["c2/x.txt"]),
            (data.join("bin").join("llama"), vec!["engine.dll"]),
        ];
        for (root, paths) in cases {
            for path in paths {
                for op in ["read", "write"] {
                    assert!(!allows(&guard, &root, path, op), "{op} {path} in {root:?}");
                }
                assert!(!guard.scope(&root).allows(&root.join(path)), "{path}");
            }
        }
    }

    #[test]
    fn a_chat_folder_that_is_a_link_does_not_reach_storage() {
        let (_dir, data, _chat) = storage_with_chats();
        let chats = data.join("chats");
        link_folder(&data, &chats.join("c3"));
        link_folder(&chats.join("c2"), &chats.join("c4"));
        let guard = Guard::new([data.clone()]);
        let cases = [
            (chats.join("c3"), "settings.json"),
            (chats.join("c3"), "draggy.db"),
            (chats.join("c4"), "x.txt"),
        ];
        for (root, path) in cases {
            for op in ["read", "write"] {
                assert!(!allows(&guard, &root, path, op), "{op} {path} in {root:?}");
            }
            assert!(!guard.scope(&root).allows(&root.join(path)), "{path}");
        }
    }

    #[test]
    fn a_walk_of_a_chat_folder_still_protects_the_rest_of_storage() {
        let (_dir, data, chat) = storage_with_chats();
        let walk = Guard::new([data.clone()]).scope(&chat);
        assert!(walk.allows(&chat.join("x.txt")));
        assert!(!walk.allows(&data.join("settings.json")));
        assert!(!walk.allows(&data.join("chats").join("c2").join("x.txt")));
    }

    #[test]
    fn a_child_named_with_two_dots_is_outside_the_folder() {
        // TS quirk: fsGuard.cjs tests the relative path for a leading "..", so "..notes" is refused too.
        assert!(!is_inside(
            Path::new("/work/project"),
            Path::new("/work/project/..notes")
        ));
        assert!(is_inside(
            Path::new("/work/project"),
            Path::new("/work/project/src")
        ));
    }

    fn may(guard: &Guard, root: &Path, path: &str) -> bool {
        let options = ResolveOptions {
            must_exist: false,
            create_parents: true,
            op: "write",
        };
        guard
            .resolve_within(&[root.to_path_buf()], path, options)
            .is_ok()
    }

    #[test]
    fn storage_is_refused_however_its_path_is_written() {
        let base = tempfile::tempdir().unwrap();
        let data = base.path().join("real").join("Draggy");
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("settings.json"), "{}").unwrap();
        let guard = Guard::new([data.clone()]);
        let root = base.path().join("real");
        assert!(!may(&guard, &root, "Draggy/settings.json"));
        assert!(!may(&guard, &root, "Draggy/new.txt"));
        assert!(may(&guard, &root, "other.txt"));
        let scope = guard.scope(&root);
        assert!(!scope.allows(&data.join("settings.json")));
    }

    #[test]
    fn storage_made_after_the_walk_guard_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let data = base.path().join("Draggy");
        let guard = Guard::new([data.clone()]);
        fs::create_dir_all(&data).unwrap();
        assert!(!may(&guard, base.path(), "Draggy/settings.json"));
    }

    #[cfg(unix)]
    #[test]
    fn storage_reached_through_a_link_is_refused() {
        let base = tempfile::tempdir().unwrap();
        let real = base.path().join("real");
        fs::create_dir_all(real.join("Draggy")).unwrap();
        fs::write(real.join("Draggy").join("settings.json"), "{}").unwrap();
        std::os::unix::fs::symlink(&real, base.path().join("link")).unwrap();
        let guard = Guard::new([base.path().join("link").join("Draggy")]);
        assert!(!may(&guard, &real, "Draggy/settings.json"));
        let linked = Guard::new([real.join("Draggy")]);
        let scope = linked.scope(&base.path().join("link"));
        assert!(
            !scope.allows(
                &base
                    .path()
                    .join("link")
                    .join("Draggy")
                    .join("settings.json")
            )
        );
    }

    #[test]
    fn a_chat_may_use_its_own_folder_and_nothing_else_in_storage() {
        let base = tempfile::tempdir().unwrap();
        let data = base.path().join("Draggy");
        let own = data.join("chats").join("one");
        fs::create_dir_all(&own).unwrap();
        fs::create_dir_all(data.join("chats").join("two")).unwrap();
        fs::write(data.join("settings.json"), "{}").unwrap();
        let guard = Guard::new([data.clone()]);
        assert!(may(&guard, &own, "hello.txt"));
        assert!(!may(&guard, &own, "../two/hello.txt"));
        assert!(!may(&guard, &own, "../../settings.json"));
        assert!(!may(&guard, &data, "chats/one/hello.txt"));
        assert!(!may(&guard, &data.join("chats"), "one/hello.txt"));
        assert!(guard.scope(&own).allows(&own.join("hello.txt")));
        assert!(!guard.scope(&data).allows(&own.join("hello.txt")));
    }
}
