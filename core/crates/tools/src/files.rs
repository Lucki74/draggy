//! The file tools past the guard: list, read, write, edit, move, delete, search and undo, with every change kept as a
//! checkpoint. Persistence goes
//! through `CheckpointStore`, which the storage crate implements, so this crate does not depend on it.

use std::cmp::Ordering;
use std::fs;
use std::io::{self, Read, Seek, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::UNIX_EPOCH;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use icu_collator::options::CollatorOptions;
use icu_collator::{CollatorBorrowed, CollatorPreferences};
use sha2::{Digest, Sha256};

use crate::fs_guard::{self, Guard, Lines, MAX_READ_BYTES, ReadError, Refusal, ResolveOptions};

pub const MAX_LIST_ENTRIES: usize = 500;
pub const MAX_SEARCH_FILES: usize = 4_000;
pub const MAX_SEARCH_HITS: i64 = 50;
const MAX_SEARCHED_BYTES: u64 = 512 * 1024;
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
/// A search hit shows its line up to this many UTF-16 units, as the reference slices it.
const MAX_LINE_UNITS: usize = 300;

const BYTE_ORDER_MARK: &[u8] = "\u{feff}".as_bytes();

/// Generated, vendored or someone else's. A search walks past all of these.
pub const SKIPPED_DIRS: [&str; 17] = [
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    "dist",
    "dist-electron",
    "build",
    "out",
    ".next",
    ".nuxt",
    "target",
    "vendor",
    "__pycache__",
    ".venv",
    "venv",
    ".cache",
    "coverage",
];

/// Audio and video the file pane plays, by extension.
const MEDIA_MIME: [(&str, &str); 9] = [
    (".mp4", "video/mp4"),
    (".webm", "video/webm"),
    (".mov", "video/quicktime"),
    (".mp3", "audio/mpeg"),
    (".wav", "audio/wav"),
    (".ogg", "audio/ogg"),
    (".m4a", "audio/mp4"),
    (".flac", "audio/flac"),
    (".aac", "audio/aac"),
];

const IMAGE_MIME: [(&str, &str); 14] = [
    (".png", "image/png"),
    (".jpg", "image/jpeg"),
    (".jpeg", "image/jpeg"),
    (".jfif", "image/jpeg"),
    (".gif", "image/gif"),
    (".webp", "image/webp"),
    (".svg", "image/svg+xml"),
    (".ico", "image/x-icon"),
    (".cur", "image/x-icon"),
    (".bmp", "image/bmp"),
    (".avif", "image/avif"),
    (".apng", "image/apng"),
    (".tiff", "image/tiff"),
    (".tif", "image/tiff"),
];

const MUST_EXIST: ResolveOptions = ResolveOptions {
    must_exist: true,
    create_parents: false,
    op: "",
};
const MAY_CREATE: ResolveOptions = ResolveOptions {
    must_exist: false,
    create_parents: true,
    op: "",
};

/// The shared resolve options, tagged with the operation the log names.
const fn with_op(options: ResolveOptions, op: &'static str) -> ResolveOptions {
    ResolveOptions { op, ..options }
}

/// Why a file operation did not happen. A refusal is for the model to read; the rest are failures of the disk or store.
#[derive(Debug, thiserror::Error)]
pub enum FileError {
    #[error(transparent)]
    Refused(#[from] Refusal),
    #[error("could not change the file: {0}")]
    Io(#[from] io::Error),
    #[error(transparent)]
    Store(#[from] StoreError),
}

impl From<ReadError> for FileError {
    fn from(error: ReadError) -> Self {
        match error {
            ReadError::Refused(refusal) => Self::Refused(refusal),
            ReadError::Io(error) => Self::Io(error),
        }
    }
}

fn refused(message: impl Into<String>) -> FileError {
    FileError::Refused(Refusal(message.into()))
}

const NOT_STORED: &str = "The earlier version is no longer stored.";

/// The store could not keep or find a checkpoint. The storage crate maps its own errors into this.
#[derive(Debug, thiserror::Error)]
#[error("checkpoint store failed: {0}")]
pub struct StoreError(pub String);

/// The kind of change a checkpoint records. Storage keeps the lowercase name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Write,
    Move,
    Delete,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Write => "write",
            Self::Move => "move",
            Self::Delete => "delete",
        }
    }
}

/// What a change records before the store adds its id and time.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewCheckpoint {
    pub workspace_id: String,
    pub chat_id: Option<String>,
    pub path: PathBuf,
    pub action: Action,
    /// For a move, the path it came from.
    pub detail: Option<String>,
    /// The hash of the content before the change; None when the file was not there.
    pub before_hash: Option<String>,
    pub after_hash: Option<String>,
}

/// A recorded change, as the store returns it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkpoint {
    pub id: i64,
    pub entry: NewCheckpoint,
}

/// Where checkpoints live: a row for each change, and the bytes its hashes name. Storage implements it.
pub trait CheckpointStore {
    /// Keeps `bytes` under `content_hash(bytes)` and returns that hash. The same bytes are kept once.
    fn keep(&self, bytes: &[u8]) -> Result<String, StoreError>;
    /// The bytes behind a hash, or None when the store no longer has them.
    fn read(&self, hash: &str) -> Option<Vec<u8>>;
    /// Records a change and returns its id.
    fn add(&self, entry: &NewCheckpoint) -> Result<i64, StoreError>;
    fn get(&self, id: i64) -> Result<Option<Checkpoint>, StoreError>;
    fn drop_checkpoint(&self, id: i64) -> Result<(), StoreError>;
}

/// Moves a file into the recycle bin, so a deletion can be taken back. The platform supplies it.
pub trait Recycler {
    fn recycle(&self, path: &Path) -> io::Result<()>;
}

/// The SHA-256 of some bytes, in lowercase hex. Checkpoint hashes are this value.
pub fn content_hash(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

/// The content hash of a file, read in pieces since a moved file can be large. Nothing is stored.
fn file_hash(path: &Path) -> Option<String> {
    let mut hasher = Sha256::new();
    io::copy(&mut fs::File::open(path).ok()?, &mut hasher).ok()?;
    Some(hex::encode(hasher.finalize()))
}

/// Only a regular file is read, since opening a FIFO or a device would block the thread.
fn on_disk(path: &Path) -> OnDisk {
    match fs::metadata(path) {
        Ok(meta) if meta.is_dir() => OnDisk::Folder,
        Ok(meta) if meta.is_file() => OnDisk::File(file_hash(path).unwrap_or_default()),
        Ok(_) => OnDisk::File(String::new()),
        Err(_) => OnDisk::Missing,
    }
}

/// Keeps a file's bytes before a change. None means that there is no file; anything that cannot be kept is an error,
/// because undoing the change would then lose it.
pub fn snapshot<S: CheckpointStore>(store: &S, file: &Path) -> Result<Option<String>, FileError> {
    let bytes = match fs::metadata(file) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Ok(meta) if meta.is_dir() => {
            return Err(io::Error::from(io::ErrorKind::IsADirectory).into());
        }
        // Only a regular file is read, since opening a FIFO or a device would block the thread.
        Ok(meta) if !meta.is_file() => return Err(refused("That is not a regular file.")),
        _ => fs::read(file).map_err(no_copy)?,
    };
    keep_copy(store, &bytes).map(Some)
}

fn keep_copy<S: CheckpointStore>(store: &S, bytes: &[u8]) -> Result<String, FileError> {
    store.keep(bytes).map_err(|error| no_copy(error.0))
}

fn no_copy(error: impl std::fmt::Display) -> FileError {
    refused(format!(
        "Draggy could not keep the copy that Undo needs, so it left the file as it was: {error}"
    ))
}

/// The bytes of a new text for `file`. Refuses a text that would destroy letters the file has, and keeps its byte order mark.
fn text_over(file: &Path, contents: &str, by_model: bool) -> Result<Vec<u8>, FileError> {
    if !file.is_file() {
        return Ok(contents.as_bytes().to_vec());
    }
    let old = fs::read(file)?;
    if !fs_guard::is_utf8_text(&old) {
        return Err(refused(
            "This file is not UTF-8 text, so Draggy will not write over it.",
        ));
    }
    // A model may have read the file while it was in another encoding. A person can type this character on purpose.
    let lost = char::REPLACEMENT_CHARACTER;
    if by_model && contents.contains(lost) && !String::from_utf8_lossy(&old).contains(lost) {
        return Err(refused(
            "This text has lost letters of the file, so Draggy will not write it. Read the file again first.",
        ));
    }
    let mark =
        old.starts_with(BYTE_ORDER_MARK) && !contents.as_bytes().starts_with(BYTE_ORDER_MARK);
    let mark = if mark { BYTE_ORDER_MARK } else { b"" };
    Ok([mark, contents.as_bytes()].concat())
}

/// The payload of a `data:<type>;base64,<payload>` string, or None when the text is not one. Mirrors the JS pattern.
fn data_url_payload(raw: &str) -> Option<&str> {
    let rest = raw.strip_prefix("data:")?;
    let semi = rest.find(';')?;
    if semi == 0 {
        return None;
    }
    let payload = rest[semi..].strip_prefix(";base64,")?;
    let line_break = payload.contains(['\n', '\r', '\u{2028}', '\u{2029}']);
    (!payload.is_empty() && !line_break).then_some(payload)
}

/// Decodes base64 as Node's `Buffer.from(text, "base64")` does: both alphabets, other characters skipped, stop at "=".
// TS quirk: only the low byte of each UTF-16 unit is read, so a non-Latin character can decode as a base64 digit.
fn node_base64(payload: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() / 4 * 3 + 2);
    let mut group = [0u8; 4];
    let mut filled = 0;
    for unit in payload.encode_utf16() {
        let value = match (unit & 0xff) as u8 {
            byte @ b'A'..=b'Z' => byte - b'A',
            byte @ b'a'..=b'z' => byte - b'a' + 26,
            byte @ b'0'..=b'9' => byte - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        group[filled] = value;
        filled += 1;
        if filled == 4 {
            out.push((group[0] << 2) | (group[1] >> 4));
            out.push((group[1] << 4) | (group[2] >> 2));
            out.push((group[2] << 6) | group[3]);
            filled = 0;
        }
    }
    if filled >= 2 {
        out.push((group[0] << 2) | (group[1] >> 4));
    }
    if filled >= 3 {
        out.push((group[1] << 4) | (group[2] >> 2));
    }
    out
}

/// The result of applying one edit to text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    pub next: String,
    pub replaced: usize,
}

/// Replaces `find` with `replace`. `expected` is how many occurrences the caller accepts; zero means one.
/// Exact text first; then a CRLF file matches LF text; then whole lines match ignoring whitespace at their ends, and at
/// last at both ends. New lines end as most lines of the file do.
pub fn apply_edit(
    text: &str,
    find: &str,
    replace: &str,
    expected: i64,
) -> Result<Applied, FileError> {
    if find.is_empty() {
        return Err(refused("Nothing was given to replace."));
    }
    let wanted = if expected == 0 { 1 } else { expected };
    let (next, matched) = match_edit(text, find, replace, wanted);
    match next {
        Some(next) => Ok(Applied {
            next,
            replaced: matched,
        }),
        None if matched == 0 => Err(refused(
            "That text is not in the file. Read it again and copy the lines exactly, whitespace included.",
        )),
        None => Err(refused(format!(
            "That text appears {matched} times, not {wanted}. Include more of the surrounding lines so it matches once, or say how many to replace."
        ))),
    }
}

/// The new text when exactly `wanted` places matched, and how many matched. Only those places change: new lines end as
/// most lines of the file do, and a file with both kinds of line ends keeps the rest as they are.
fn match_edit(text: &str, find: &str, replace: &str, wanted: i64) -> (Option<String>, usize) {
    let mut places: Vec<Range<usize>> = text
        .match_indices(find)
        .map(|(at, hit)| at..at + hit.len())
        .collect();
    let mut new = replace.to_owned();
    if places.is_empty() {
        (places, new) = loose_places(text, find, &replace.replace("\r\n", "\n"));
    }
    if places.len() as i64 != wanted {
        return (None, places.len());
    }

    let ends = text.matches('\n').count();
    let crlf = text.matches("\r\n").count() * 2 > ends;
    if crlf {
        new = new.replace("\r\n", "\n").replace('\n', "\r\n");
    }
    let mut next = String::with_capacity(text.len() + new.len() * places.len());
    let mut done = 0;
    for place in &places {
        let mut before = &text[done..place.start];
        // Found from the middle of a CRLF on, whose first half goes with it.
        if crlf && text[place.start..].starts_with('\n') {
            before = before.strip_suffix('\r').unwrap_or(before);
        }
        next.push_str(before);
        next.push_str(&new);
        done = place.end;
    }
    next.push_str(&text[done..]);
    (Some(next), places.len())
}

/// Where `find` is when the kind of line end does not count, or else the space around whole lines, and what goes there.
fn loose_places(text: &str, find: &str, replace: &str) -> (Vec<Range<usize>>, String) {
    let lf_text = text.replace("\r\n", "\n");
    let lf_find = find.replace("\r\n", "\n");
    // Each CRLF before a place moved it one byte forward.
    let crlfs: Vec<usize> = text
        .match_indices("\r\n")
        .enumerate()
        .map(|(nth, (at, _))| at - nth)
        .collect();
    let in_text = |at: usize| at + crlfs.partition_point(|crlf| *crlf < at);

    let places: Vec<_> = lf_text
        .match_indices(&lf_find)
        .map(|(at, hit)| in_text(at)..in_text(at + hit.len()))
        .collect();
    if !places.is_empty() {
        return (places, replace.to_owned());
    }

    let file_lines: Vec<&str> = lf_text.split('\n').collect();
    let needle_lines = lines_of(&lf_find);
    let mut hits = line_hits(&file_lines, &needle_lines, str::trim_end);
    if hits.is_empty() && needle_lines.iter().any(|line| !line.trim().is_empty()) {
        hits = line_hits(&file_lines, &needle_lines, str::trim);
    }
    // Lines that are only taken out take their last line end with them.
    let whole = replace.is_empty() && lf_find.ends_with('\n');
    let starts: Vec<usize> = std::iter::once(0)
        .chain(lf_text.match_indices('\n').map(|(at, _)| at + 1))
        .chain([lf_text.len() + 1])
        .collect();
    let places = hits
        .into_iter()
        .map(|hit| {
            let after = starts[hit + needle_lines.len()];
            let end = if whole { after } else { after - 1 };
            in_text(starts[hit])..in_text(end.min(lf_text.len()))
        })
        .collect();
    let new = replace.strip_suffix('\n').unwrap_or(replace);
    (places, new.to_owned())
}

/// A trailing newline ends the last line rather than starting an empty one.
fn lines_of(text: &str) -> Vec<&str> {
    text.strip_suffix('\n')
        .unwrap_or(text)
        .split('\n')
        .collect()
}

/// Start indexes of the runs of file lines equal to the needle lines under `norm`, without overlap, as exact text matches.
fn line_hits(file: &[&str], needle: &[&str], norm: fn(&str) -> &str) -> Vec<usize> {
    let mut hits = Vec::new();
    let mut i = 0;
    while i + needle.len() <= file.len() {
        let same = needle
            .iter()
            .zip(&file[i..])
            .all(|(line, held)| norm(held) == norm(line));
        if same {
            hits.push(i);
            i += needle.len();
        } else {
            i += 1;
        }
    }
    hits
}

/// One entry of a folder listing.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub name: String,
    pub path: PathBuf,
    pub is_directory: bool,
    pub size: u64,
    pub modified_ms: f64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Listing {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

/// What kind of content `read` handed back.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ContentKind {
    Text,
    Image,
    Media,
}

/// A file read for the model. Images and media come back as data URLs; SVG also as its source text.
#[derive(Debug, Clone, PartialEq)]
pub struct Opened {
    pub path: PathBuf,
    pub kind: ContentKind,
    pub mime: Option<&'static str>,
    pub data_url: Option<String>,
    pub text: String,
    pub bytes: u64,
    /// Whether `text` is the file's own text, not one read with losses.
    pub utf8: bool,
}

/// A picture, a video or a sound on disk, for a player that reads it piece by piece.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaFile {
    pub path: PathBuf,
    pub mime: &'static str,
    pub bytes: u64,
}

impl MediaFile {
    /// Describes the file at a path whose place the caller has checked.
    pub fn at(path: PathBuf) -> Result<Self, FileError> {
        let Some(mime) = media_mime(&path) else {
            return Err(refused("That is not a picture, a video or a sound."));
        };
        let meta = fs::metadata(&path)?;
        if !meta.is_file() {
            return Err(refused("That is a folder, not a file."));
        }
        Ok(Self {
            path,
            mime,
            bytes: meta.len(),
        })
    }
}

/// The type of a picture, a video or a sound by its extension.
pub fn media_mime(path: &Path) -> Option<&'static str> {
    let ext = extension_of(path);
    lookup(&IMAGE_MIME, &ext).or_else(|| lookup(&MEDIA_MIME, &ext))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub path: PathBuf,
    pub checkpoint_id: i64,
    pub created: bool,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edited {
    pub path: PathBuf,
    pub checkpoint_id: i64,
    pub replaced: usize,
    pub before: String,
    pub after: String,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub path: PathBuf,
    pub from: PathBuf,
    pub checkpoint_id: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Removed {
    pub path: PathBuf,
    pub checkpoint_id: i64,
}

/// What a search asks for. An empty name or text is not a filter; both empty is refused.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Query {
    pub name: String,
    pub text: String,
    /// The reference takes Number(limit), so a fraction stops after the first whole count above it.
    pub limit: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub path: PathBuf,
    pub name: String,
    /// One-based line of a text match; None for a name match.
    pub line: Option<usize>,
    pub text: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Search {
    pub hits: Vec<Hit>,
    pub truncated: bool,
}

/// What a path holds now: nothing, a folder, or a file with its content hash (empty when unreadable).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OnDisk {
    Missing,
    Folder,
    File(String),
}

/// A recorded change beside what its paths hold now, so a rewind can tell whose edits it would overwrite.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointState {
    pub id: i64,
    pub path: PathBuf,
    pub action: Action,
    /// For a move, the path it came from.
    pub from: Option<String>,
    pub before_hash: Option<String>,
    /// For a move, the moved file's hash; None for a folder and for moves recorded before hashes were kept.
    pub after_hash: Option<String>,
    pub disk: OnDisk,
    /// For a move, what its source path holds now.
    pub from_disk: Option<OnDisk>,
    /// Why undoing this change would fail before it starts: its folder is out of reach or its old bytes are gone.
    pub blocked: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reverted {
    pub path: PathBuf,
    /// For an undone move, where the file was before the undo.
    pub from: Option<PathBuf>,
    pub workspace_id: String,
}

/// What a finished operation reports to the log: the file it names and how much it moved or found.
#[derive(Default)]
struct Shown {
    workspace: Option<String>,
    path: Option<PathBuf>,
    bytes: Option<u64>,
    hits: Option<usize>,
}

/// The last part of a path, as Node's path.basename gives it; the whole text when there is none.
fn basename(text: &str) -> String {
    Path::new(text).file_name().map_or_else(
        || text.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    )
}

/// The file tools for one process. `roots` gives the folders a workspace may reach; the store and recycler are handed in.
pub struct FileOps<S, T, R> {
    guard: Guard,
    store: S,
    recycler: T,
    roots: R,
}

impl<S, T, R> FileOps<S, T, R>
where
    S: CheckpointStore,
    T: Recycler,
    R: Fn(&str) -> Vec<PathBuf>,
{
    pub fn new(guard: Guard, store: S, recycler: T, roots: R) -> Self {
        Self {
            guard,
            store,
            recycler,
            roots,
        }
    }

    fn resolve(
        &self,
        workspace: &str,
        requested: &str,
        options: ResolveOptions,
    ) -> Result<PathBuf, FileError> {
        let roots = (self.roots)(workspace);
        self.guard
            .resolve_within(&roots, requested, options)
            .map_err(FileError::from)
    }

    fn record(&self, entry: NewCheckpoint, bytes: u64) -> Result<i64, StoreError> {
        let id = self.store.add(&entry)?;
        tracing::info!(target: "files", files = 1, bytes, "checkpoint created");
        Ok(id)
    }

    fn restored(&self, id: i64) -> Result<(), FileError> {
        self.store.drop_checkpoint(id)?;
        tracing::info!(target: "files", files = 1, "checkpoint restored");
        Ok(())
    }

    /// Lists a folder: folders first, then by name. An empty request means the folder itself.
    pub fn list(&self, workspace: &str, requested: &str) -> Result<Listing, FileError> {
        self.observe(
            "list",
            Some(workspace),
            Some(if requested.is_empty() { "." } else { requested }),
            || self.list_now(workspace, requested),
            |listing| Shown {
                path: Some(listing.path.clone()),
                ..Shown::default()
            },
        )
    }

    /// Reads a file: text under the read limit, or an image or media file as a data URL.
    pub fn read(&self, workspace: &str, requested: &str) -> Result<Opened, FileError> {
        self.observe(
            "read",
            Some(workspace),
            Some(requested),
            || self.read_now(workspace, requested),
            |opened| Shown {
                path: Some(opened.path.clone()),
                bytes: Some(opened.bytes),
                ..Shown::default()
            },
        )
    }

    /// Reads some lines of a text file, which may be over the limit for a whole read.
    pub fn read_lines(
        &self,
        workspace: &str,
        requested: &str,
        start: u64,
        count: Option<u64>,
    ) -> Result<(PathBuf, Lines), FileError> {
        self.observe(
            "read",
            Some(workspace),
            Some(requested),
            || {
                let path = self.resolve(workspace, requested, with_op(MUST_EXIST, "read"))?;
                let lines = fs_guard::read_lines(&path, start, count, MAX_READ_BYTES, "read")?;
                Ok((path, lines))
            },
            |(path, lines)| Shown {
                path: Some(path.clone()),
                bytes: Some(lines.text.len() as u64),
                ..Shown::default()
            },
        )
    }

    /// Writes a whole file, making its folders. Contents that are a base64 data URL are written as the bytes they carry.
    pub fn write(
        &self,
        workspace: &str,
        requested: &str,
        contents: &str,
        chat: Option<&str>,
    ) -> Result<Written, FileError> {
        self.observe(
            "write",
            Some(workspace),
            Some(requested),
            || self.write_now(workspace, requested, contents, chat),
            |written| Shown {
                path: Some(written.path.clone()),
                bytes: Some(written.bytes),
                ..Shown::default()
            },
        )
    }

    /// Replaces exact text in a file. `expected` is the number of occurrences the caller accepts; zero means one.
    pub fn edit(
        &self,
        workspace: &str,
        requested: &str,
        find: &str,
        replace: &str,
        expected: i64,
        chat: Option<&str>,
    ) -> Result<Edited, FileError> {
        self.observe(
            "edit",
            Some(workspace),
            Some(requested),
            || self.edit_now(workspace, requested, find, replace, expected, chat),
            |edited| Shown {
                path: Some(edited.path.clone()),
                bytes: Some(edited.bytes),
                ..Shown::default()
            },
        )
    }

    /// Renames a file or folder within the workspace, refusing to overwrite what is already there.
    pub fn move_path(
        &self,
        workspace: &str,
        from: &str,
        to: &str,
        chat: Option<&str>,
    ) -> Result<Moved, FileError> {
        self.observe(
            "move",
            Some(workspace),
            Some(from),
            || self.move_path_now(workspace, from, to, chat),
            |moved| Shown {
                path: Some(moved.path.clone()),
                ..Shown::default()
            },
        )
    }

    /// Sends a file to the recycle bin and records a checkpoint, so the delete can be undone. Folders are refused.
    pub fn remove(
        &self,
        workspace: &str,
        requested: &str,
        chat: Option<&str>,
    ) -> Result<Removed, FileError> {
        self.observe(
            "remove",
            Some(workspace),
            Some(requested),
            || self.remove_now(workspace, requested, chat),
            |removed| Shown {
                path: Some(removed.path.clone()),
                ..Shown::default()
            },
        )
    }

    /// Finds files by name, by text inside them, or both. Generated, vendored and credential folders are not walked.
    pub fn search(&self, workspace: &str, query: &Query) -> Result<Search, FileError> {
        self.observe(
            "search",
            Some(workspace),
            None,
            || self.search_now(workspace, query),
            |found| Shown {
                hits: Some(found.hits.len()),
                ..Shown::default()
            },
        )
    }

    /// Undoes one recorded change and forgets its row. The path goes back through the guard, since the folder may be gone.
    pub fn revert(&self, id: i64) -> Result<Reverted, FileError> {
        self.observe(
            "revert",
            None,
            None,
            || self.revert_now(id),
            |reverted| Shown {
                workspace: Some(reverted.workspace_id.clone()),
                path: Some(reverted.path.clone()),
                ..Shown::default()
            },
        )
    }

    /// Each change that still has a row, with what its paths hold now and whether it can be undone. Unknown ids are left out.
    pub fn status(&self, ids: &[i64]) -> Result<Vec<CheckpointState>, FileError> {
        let mut states = Vec::with_capacity(ids.len());
        for &id in ids {
            let Some(Checkpoint { entry, .. }) = self.store.get(id)? else {
                continue;
            };
            let blocked = self.undo_ready(&entry).err().map(|error| error.to_string());
            let from = entry.detail.filter(|_| entry.action == Action::Move);
            // A row out of the guard's reach is never read, so a link out of the workspace is not followed.
            let look = |path: &Path| match blocked {
                Some(_) => OnDisk::Missing,
                None => on_disk(path),
            };
            states.push(CheckpointState {
                id,
                disk: look(&entry.path),
                from_disk: from.as_deref().map(|from| look(Path::new(from))),
                path: entry.path,
                action: entry.action,
                from,
                before_hash: entry.before_hash,
                after_hash: entry.after_hash,
                blocked,
            });
        }
        Ok(states)
    }

    /// Checks what an undo needs before any file is touched: its folders in reach and its earlier bytes still stored.
    fn undo_ready(&self, entry: &NewCheckpoint) -> Result<(), FileError> {
        let workspace = &entry.workspace_id;
        let path = entry.path.to_string_lossy();
        self.resolve(workspace, &path, with_op(MAY_CREATE, "revert"))?;
        if entry.action == Action::Move {
            let back = entry.detail.as_deref().unwrap_or("");
            self.resolve(workspace, back, with_op(MAY_CREATE, "revert"))?;
        } else if let Some(hash) = entry.before_hash.as_deref().filter(|hash| !hash.is_empty()) {
            self.earlier(hash)?;
        } else if entry.action == Action::Delete {
            return Err(refused(NOT_STORED));
        }
        Ok(())
    }

    fn earlier(&self, hash: &str) -> Result<Vec<u8>, FileError> {
        self.store.read(hash).ok_or_else(|| refused(NOT_STORED))
    }

    /// Finds a media file under the rules of `read`, whatever its size. A player asks for every piece, so it isn't logged.
    pub fn media(&self, workspace: &str, requested: &str) -> Result<MediaFile, FileError> {
        MediaFile::at(self.resolve(workspace, requested, with_op(MUST_EXIST, "read"))?)
    }

    /// The full path of an existing file or folder, for handing to the system shell.
    pub fn locate(&self, workspace: &str, requested: &str) -> Result<PathBuf, FileError> {
        self.observe(
            "locate",
            Some(workspace),
            Some(requested),
            || self.locate_now(workspace, requested),
            |path| Shown {
                path: Some(path.clone()),
                ..Shown::default()
            },
        )
    }

    /// One line per operation, as the reference's observer writes it: what, where, how much, and the outcome. A refusal
    /// is a WARN; an error that stops the operation is an ERROR, and is returned as it was.
    fn observe<V>(
        &self,
        op: &'static str,
        workspace: Option<&str>,
        requested: Option<&str>,
        run: impl FnOnce() -> Result<V, FileError>,
        shown: impl FnOnce(&V) -> Shown,
    ) -> Result<V, FileError> {
        match run() {
            Ok(value) => {
                let shown = shown(&value);
                let folder = workspace
                    .map(str::to_owned)
                    .or(shown.workspace)
                    .unwrap_or_default();
                let path = match &shown.path {
                    Some(path) => Some(self.shown_path(&folder, path)),
                    None => requested.and_then(|asked| self.related(&folder, asked)),
                };
                tracing::info!(target: "files", op, path = path.as_deref(), bytes = shown.bytes, hits = shown.hits.map(|hits| hits as u64), outcome = "ok", "file op done");
                Ok(value)
            }
            Err(error) => {
                let folder = workspace.unwrap_or_default();
                let path = requested.and_then(|asked| self.related(folder, asked));
                if matches!(error, FileError::Refused(_)) {
                    tracing::warn!(target: "files", op, path = path.as_deref(), outcome = "refused", "file op refused");
                } else {
                    tracing::error!(target: "files", op, path = path.as_deref(), error = %error, "file op failed");
                }
                Err(error)
            }
        }
    }

    /// The workspace-relative path of a file, or its basename when no folder of the workspace holds it.
    fn shown_path(&self, workspace: &str, full: &Path) -> String {
        let folders = (self.roots)(workspace);
        match folders.iter().find(|folder| full.starts_with(folder)) {
            Some(folder) => {
                let relative = full.strip_prefix(folder).unwrap_or(full);
                if relative.as_os_str().is_empty() {
                    ".".to_owned()
                } else {
                    relative.to_string_lossy().into_owned()
                }
            }
            None => basename(full.as_os_str().to_string_lossy().as_ref()),
        }
    }

    /// The path a refused or failed call names: the file it asked for, resolved as the operation would, else its basename.
    fn related(&self, workspace: &str, requested: &str) -> Option<String> {
        if requested.is_empty() {
            return None;
        }
        match self.resolve(workspace, requested, with_op(MAY_CREATE, "related")) {
            Ok(resolved) => Some(self.shown_path(workspace, &resolved)),
            Err(_) => Some(basename(requested)),
        }
    }

    /// Lists a folder: folders first, then by name. An empty request means the folder itself.
    fn list_now(&self, workspace: &str, requested: &str) -> Result<Listing, FileError> {
        let requested = if requested.is_empty() { "." } else { requested };
        let resolved = self.resolve(workspace, requested, with_op(MUST_EXIST, "list"))?;
        if !fs::metadata(&resolved)?.is_dir() {
            return Err(refused("That is a file, not a folder."));
        }

        // Node lists a folder sorted by bytes, so ties in the locale order keep that order.
        let mut read: Vec<fs::DirEntry> = fs::read_dir(&resolved)?.collect::<Result<_, _>>()?;
        read.sort_by_key(fs::DirEntry::file_name);
        let mut entries = Vec::new();
        for entry in read {
            let path = entry.path();
            // A symlink is not a directory here, as Node's Dirent reports it; sizes follow the link as statSync does.
            let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
            let (size, modified_ms) = match fs::metadata(&path) {
                Ok(meta) => (meta.len(), modified_ms(&meta)),
                Err(_) => (0, 0.0),
            };
            entries.push(Entry {
                name: entry.file_name().to_string_lossy().into_owned(),
                path,
                is_directory,
                size,
                modified_ms,
            });
        }
        entries.sort_by(compare_entries);

        let truncated = entries.len() > MAX_LIST_ENTRIES;
        entries.truncate(MAX_LIST_ENTRIES);
        Ok(Listing {
            path: resolved,
            entries,
            truncated,
        })
    }

    /// Reads a file: text under the read limit, or an image or media file as a data URL.
    fn read_now(&self, workspace: &str, requested: &str) -> Result<Opened, FileError> {
        let resolved = self.resolve(workspace, requested, with_op(MUST_EXIST, "read"))?;
        let ext = extension_of(&resolved);

        let Some(mime) = media_mime(&resolved) else {
            let text = fs_guard::read_text(&resolved, MAX_READ_BYTES, "read")?;
            return Ok(Opened {
                path: resolved,
                kind: ContentKind::Text,
                mime: None,
                data_url: None,
                text: text.text,
                bytes: text.bytes,
                utf8: text.utf8,
            });
        };

        let is_media = lookup(&MEDIA_MIME, &ext).is_some();
        let meta = fs_guard::readable(&resolved, "read")?;
        if meta.len() > MAX_IMAGE_BYTES {
            let mb = ((meta.len() as f64) / 1_048_576.0).round() as u64;
            let what = if is_media { "file" } else { "image" };
            return Err(refused(format!(
                "That {what} is {mb} MB, over the 20 MB limit."
            )));
        }

        let bytes = fs::read(&resolved)?;
        let is_svg = ext == ".svg";
        let text = if is_svg {
            String::from_utf8_lossy(&bytes).into_owned()
        } else {
            String::new()
        };
        Ok(Opened {
            path: resolved,
            kind: if is_media {
                ContentKind::Media
            } else {
                ContentKind::Image
            },
            mime: Some(mime),
            data_url: Some(format!("data:{mime};base64,{}", STANDARD.encode(&bytes))),
            text,
            bytes: meta.len(),
            utf8: !is_svg || fs_guard::is_utf8_text(&bytes),
        })
    }

    /// Writes a whole file, making its folders. Contents that are a base64 data URL are written as the bytes they carry.
    fn write_now(
        &self,
        workspace: &str,
        requested: &str,
        contents: &str,
        chat: Option<&str>,
    ) -> Result<Written, FileError> {
        let resolved = self.resolve(workspace, requested, with_op(MAY_CREATE, "write"))?;
        let data = match data_url_payload(contents) {
            Some(payload) => node_base64(payload),
            None => text_over(&resolved, contents, chat.is_some())?,
        };

        let before = snapshot(&self.store, &resolved)?;
        let created = before.is_none();
        let checkpoint_id = self.change(workspace, &resolved, before, &data, chat)?;
        Ok(Written {
            path: resolved,
            checkpoint_id,
            created,
            bytes: data.len() as u64,
        })
    }

    /// Writes a file's new bytes and records the change. Both copies are kept first, so an error means that the file is
    /// as it was.
    fn change(
        &self,
        workspace: &str,
        path: &Path,
        before_hash: Option<String>,
        data: &[u8],
        chat: Option<&str>,
    ) -> Result<i64, FileError> {
        let after_hash = keep_copy(&self.store, data)?;
        make_parent(path)?;
        write_whole(path, data)?;
        let recorded = self.record(
            NewCheckpoint {
                workspace_id: workspace.to_owned(),
                chat_id: chat.map(str::to_owned),
                path: path.to_owned(),
                action: Action::Write,
                detail: None,
                before_hash: before_hash.clone(),
                after_hash: Some(after_hash),
            },
            data.len() as u64,
        );
        recorded.map_err(|error| {
            // Without its row the change could not be undone, so it is taken back.
            let taken_back = match before_hash {
                Some(hash) => self
                    .earlier(&hash)
                    .and_then(|old| Ok(write_whole(path, &old)?)),
                None => fs::remove_file(path).map_err(FileError::from),
            };
            match taken_back {
                Ok(()) => no_copy(error.0),
                Err(_) => error.into(),
            }
        })
    }

    /// Replaces exact text in a file. `expected` is the number of occurrences the caller accepts; zero means one.
    fn edit_now(
        &self,
        workspace: &str,
        requested: &str,
        find: &str,
        replace: &str,
        expected: i64,
        chat: Option<&str>,
    ) -> Result<Edited, FileError> {
        let resolved = self.resolve(workspace, requested, with_op(MUST_EXIST, "edit"))?;
        let current = fs_guard::read_editable(&resolved, MAX_READ_BYTES, "edit")?;
        let applied = apply_edit(&current.text, find, replace, expected)?;

        let before_hash = keep_copy(&self.store, current.text.as_bytes())?;
        let next = applied.next.as_bytes();
        let checkpoint_id = self.change(workspace, &resolved, Some(before_hash), next, chat)?;
        let bytes = next.len() as u64;
        Ok(Edited {
            path: resolved,
            checkpoint_id,
            replaced: applied.replaced,
            before: current.text,
            after: applied.next,
            bytes,
        })
    }

    /// Moves or renames a file. The destination must not exist.
    fn move_path_now(
        &self,
        workspace: &str,
        from: &str,
        to: &str,
        chat: Option<&str>,
    ) -> Result<Moved, FileError> {
        let source = self.resolve(workspace, from, with_op(MUST_EXIST, "move"))?;
        let target = self.resolve(workspace, to, with_op(MAY_CREATE, "move"))?;
        if target.exists() {
            return Err(refused("Something is already there."));
        }

        make_parent(&target)?;
        fs::rename(&source, &target)?;

        let from_text = source.to_string_lossy().into_owned();
        // The moved file's hash lets a rewind see a later hand edit; a folder keeps none and is checked by existence.
        let after_hash = target.is_file().then(|| file_hash(&target)).flatten();
        let checkpoint_id = self.record(
            NewCheckpoint {
                workspace_id: workspace.to_owned(),
                chat_id: chat.map(str::to_owned),
                path: target.clone(),
                action: Action::Move,
                detail: Some(from_text),
                before_hash: None,
                after_hash,
            },
            0,
        )?;
        Ok(Moved {
            path: target,
            from: source,
            checkpoint_id,
        })
    }

    /// Sends a file to the recycle bin. Folders are refused: the model names the files instead.
    fn remove_now(
        &self,
        workspace: &str,
        requested: &str,
        chat: Option<&str>,
    ) -> Result<Removed, FileError> {
        let resolved = self.resolve(workspace, requested, with_op(MUST_EXIST, "remove"))?;
        if fs::metadata(&resolved)?.is_dir() {
            return Err(refused(
                "Draggy does not delete folders. Name the files instead.",
            ));
        }

        let before = snapshot(&self.store, &resolved)?;
        self.recycler.recycle(&resolved)?;

        let checkpoint_id = self.record(
            NewCheckpoint {
                workspace_id: workspace.to_owned(),
                chat_id: chat.map(str::to_owned),
                path: resolved.clone(),
                action: Action::Delete,
                detail: None,
                before_hash: before,
                after_hash: None,
            },
            0,
        )?;
        Ok(Removed {
            path: resolved,
            checkpoint_id,
        })
    }

    /// Finds files by name, by text inside them, or both. Generated, vendored and credential folders are not walked.
    fn search_now(&self, workspace: &str, query: &Query) -> Result<Search, FileError> {
        let folders = (self.roots)(workspace);
        if folders.is_empty() {
            return Err(refused(
                "This conversation has no folder to search. Open a project first.",
            ));
        }
        let name_part = query.name.to_lowercase();
        if name_part.is_empty() && query.text.is_empty() {
            return Err(refused("Give a file name or some text to look for."));
        }

        // TS quirk: a zero, missing or NaN limit means the default of fifty, as `Number(limit) || 50` does.
        let limit = query
            .limit
            .filter(|asked| *asked != 0.0 && !asked.is_nan())
            .unwrap_or(MAX_SEARCH_HITS as f64)
            .min(MAX_SEARCH_HITS as f64);
        let mut walk = Walk {
            scope: None,
            name_part,
            text_part: &query.text,
            limit,
            hits: Vec::new(),
            visited: 0,
        };
        for folder in &folders {
            walk.scope = Some(self.guard.scope(folder));
            walk.walk(folder);
        }
        Ok(Search {
            hits: walk.hits,
            truncated: walk.visited >= MAX_SEARCH_FILES,
        })
    }

    /// Undoes one recorded change and forgets its row. The path goes back through the guard, since the folder may be gone.
    fn revert_now(&self, id: i64) -> Result<Reverted, FileError> {
        let Some(Checkpoint { entry, .. }) = self.store.get(id)? else {
            return Err(refused("There is no such change to undo."));
        };
        let workspace = entry.workspace_id.clone();
        let path_text = entry.path.to_string_lossy().into_owned();

        if entry.action == Action::Move {
            let current = self.resolve(&workspace, &path_text, with_op(MUST_EXIST, "revert"))?;
            let back = self.resolve(
                &workspace,
                entry.detail.as_deref().unwrap_or(""),
                with_op(MAY_CREATE, "revert"),
            )?;
            make_parent(&back)?;
            fs::rename(&current, &back)?;
            self.restored(id)?;
            return Ok(Reverted {
                path: back,
                from: Some(current),
                workspace_id: workspace,
            });
        }

        let resolved = self.resolve(&workspace, &path_text, with_op(MAY_CREATE, "revert"))?;
        match entry.before_hash.as_deref().filter(|hash| !hash.is_empty()) {
            Some(hash) => {
                let previous = self.earlier(hash)?;
                make_parent(&resolved)?;
                write_whole(&resolved, &previous)?;
            }
            // A file at this place now is a newer one, not the one that was deleted.
            None if entry.action == Action::Delete => return Err(refused(NOT_STORED)),
            // Nothing was there before, so undoing means taking the new file away again.
            None if resolved.exists() => self.recycler.recycle(&resolved)?,
            None => {}
        }
        self.restored(id)?;
        Ok(Reverted {
            path: resolved,
            from: None,
            workspace_id: workspace,
        })
    }

    /// The full path of an existing file or folder, for handing to the system shell.
    fn locate_now(&self, workspace: &str, requested: &str) -> Result<PathBuf, FileError> {
        self.resolve(workspace, requested, with_op(MUST_EXIST, "locate"))
    }
}

/// The state of one search walk.
struct Walk<'a> {
    scope: Option<fs_guard::Scope>,
    name_part: String,
    text_part: &'a str,
    limit: f64,
    hits: Vec<Hit>,
    visited: usize,
}

impl Walk<'_> {
    fn done(&self) -> bool {
        self.hits.len() as f64 >= self.limit || self.visited >= MAX_SEARCH_FILES
    }

    fn walk(&mut self, dir: &Path) {
        if self.done() {
            return;
        }
        let Ok(read) = fs::read_dir(dir) else {
            return;
        };
        let mut entries: Vec<_> = read.flatten().collect();
        // Sorted by bytes, as Node's readdir sorts them, so a search gives the same hits every time.
        entries.sort_by_key(|entry| entry.file_name());

        for entry in entries {
            if self.done() {
                return;
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            let full = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };

            if kind.is_dir() {
                if !SKIPPED_DIRS.contains(&name.as_str()) && !fs_guard::is_denied_name(&name) {
                    self.walk(&full);
                }
                continue;
            }
            if !kind.is_file() {
                continue;
            }

            // The rule a named path gets: a search must not be a way to read what the guard would refuse.
            if !self.scope.as_ref().is_some_and(|scope| scope.allows(&full)) {
                continue;
            }
            self.visited += 1;

            if !self.name_part.is_empty() && !name.to_lowercase().contains(&self.name_part) {
                continue;
            }
            if self.text_part.is_empty() {
                self.hits.push(Hit {
                    path: full,
                    name,
                    line: None,
                    text: None,
                });
                continue;
            }

            let Ok(contents) = fs_guard::read_text(&full, MAX_SEARCHED_BYTES, "search") else {
                continue;
            };
            for (index, line) in contents.text.split('\n').enumerate() {
                if self.hits.len() as f64 >= self.limit {
                    break;
                }
                if !line.contains(self.text_part) {
                    continue;
                }
                self.hits.push(Hit {
                    path: full.clone(),
                    name: name.clone(),
                    line: Some(index + 1),
                    text: Some(draggy_js::utf16_prefix(
                        draggy_js::trim(line),
                        MAX_LINE_UNITS,
                    )),
                });
            }
        }
    }
}

/// Sorts folders before files, then by name the way `localeCompare(b)` does.
fn compare_entries(a: &Entry, b: &Entry) -> Ordering {
    match (a.is_directory, b.is_directory) {
        (true, false) => Ordering::Less,
        (false, true) => Ordering::Greater,
        _ => locale_cmp(&a.name, &b.name),
    }
}

/// `localeCompare(b)` in English: ICU's root collation.
/// TS quirk: the reference sorts by the system locale, this port by ICU root. Non-English systems may order differently.
pub fn locale_cmp(a: &str, b: &str) -> Ordering {
    match collator() {
        Some(collator) => collator.compare(a, b),
        None => a.cmp(b),
    }
}

/// Built once. Compiled data always builds, so the code point fallback in `locale_cmp` only guards a broken build.
fn collator() -> Option<&'static CollatorBorrowed<'static>> {
    static COLLATOR: OnceLock<Option<CollatorBorrowed<'static>>> = OnceLock::new();
    COLLATOR
        .get_or_init(|| {
            match CollatorBorrowed::try_new(
                CollatorPreferences::default(),
                CollatorOptions::default(),
            ) {
                Ok(collator) => Some(collator),
                Err(error) => {
                    tracing::error!(target: "files", error = %error, "collator unavailable");
                    None
                }
            }
        })
        .as_ref()
}

/// The lowercase extension with its dot, as Node's extname gives it; empty when there is none.
fn extension_of(path: &Path) -> String {
    path.extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

fn lookup(table: &[(&'static str, &'static str)], ext: &str) -> Option<&'static str> {
    table
        .iter()
        .find(|(known, _)| *known == ext)
        .map(|(_, mime)| *mime)
}

/// Puts `data` in place of a file's contents. It is written beside the file and renamed over it, so a full disk or a
/// crash leaves the old contents. Only a file that has to stay the same one, or has no room beside it, is written into.
pub fn write_whole(path: &Path, data: &[u8]) -> io::Result<()> {
    let old = match fs::metadata(path) {
        Ok(meta) => Some(meta),
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if let Some(old) = &old {
        // Opening a FIFO would block the thread.
        if !old.is_file() {
            return Err(io::Error::other("it is not a regular file"));
        }
        // A rename would get past a file that is marked read-only.
        match fs::OpenOptions::new().write(true).open(path) {
            Err(error) if error.kind() == io::ErrorKind::PermissionDenied => return Err(error),
            _ => {}
        }
    }
    let (temp, mut file) = match create_beside(path, old.is_some()) {
        Ok(created) => created,
        Err(error) if out_of_space(&error) => return Err(error),
        Err(_) => return write_into(path, data),
    };
    if let Some(old) = &old
        && !can_stand_in(&file, old)
    {
        drop(file);
        fs::remove_file(&temp)?;
        return write_into(path, data);
    }

    let written = file.write_all(data).and_then(|()| flush(&file));
    if let Some(old) = &old {
        // Not every file system keeps permissions, so a refusal here is no reason to stop.
        let _ = file.set_permissions(old.permissions());
    }
    drop(file);
    if let Err(error) = written {
        let _ = fs::remove_file(&temp);
        return Err(error);
    }
    let Err(error) = fs::rename(&temp, path) else {
        return Ok(());
    };
    let _ = fs::remove_file(&temp);
    if out_of_space(&error) {
        return Err(error);
    }
    // Refused, for example while another program holds the file open on Windows.
    write_into(path, data)
}

/// Keeps `bytes` as the copy at `target` that Undo reads. They are on the disk before the copy gets its name, so no
/// change can outlast the text it replaced. A copy of another length is damaged and written again.
pub fn keep_blob(target: &Path, bytes: &[u8]) -> io::Result<()> {
    // One at a time: on Windows nobody can read a copy in the moment another one takes its place.
    static KEEPING: Mutex<()> = Mutex::new(());
    let is_kept = || fs::metadata(target).is_ok_and(|kept| kept.len() == bytes.len() as u64);
    if is_kept() {
        return Ok(());
    }
    let _turn = KEEPING.lock().unwrap_or_else(PoisonError::into_inner);
    if is_kept() {
        return Ok(());
    }
    make_parent(target)?;
    let (temp, mut file) = create_beside(target, false)?;
    let written = file.write_all(bytes).and_then(|()| flush(&file));
    drop(file);
    let kept = written.and_then(|()| fs::rename(&temp, target));
    if kept.is_err() {
        let _ = fs::remove_file(&temp);
    }
    // The name has to last too. Only Unix can wait for that.
    #[cfg(unix)]
    if let (Ok(()), Some(folder)) = (&kept, target.parent()) {
        flush(&fs::File::open(folder)?)?;
    }
    kept
}

/// A new, empty file beside `path`. One left over from a crash is never opened. `private` keeps it from other users
/// until it gets the permissions of the file it stands in for.
fn create_beside(path: &Path, private: bool) -> io::Result<(PathBuf, fs::File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = path.file_name().ok_or(io::ErrorKind::InvalidFilename)?;
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    if private {
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    }
    #[cfg(not(unix))]
    let _ = private;
    loop {
        let (pid, next) = (crate::spawn::current_pid(), NEXT.fetch_add(1, Relaxed));
        let mut temp_name = std::ffi::OsString::from(".");
        temp_name.push(name);
        temp_name.push(format!(".draggy-{pid}-{next}.tmp"));
        let temp = path.with_file_name(temp_name);
        match options.open(&temp) {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            opened => return opened.map(|file| (temp, file)),
        }
    }
}

/// Whether a new file may take the old one's place: not when the old one has another name too, or another owner.
#[cfg(unix)]
fn can_stand_in(new: &fs::File, old: &fs::Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    old.nlink() == 1
        && new
            .metadata()
            .is_ok_and(|new| (new.uid(), new.gid()) == (old.uid(), old.gid()))
}

#[cfg(not(unix))]
fn can_stand_in(_: &fs::File, _: &fs::Metadata) -> bool {
    true
}

/// Writes into the file itself. What reaches past its old end goes first, because only that needs more room on the
/// disk, and after a failure the old contents are put back.
fn write_into(path: &Path, data: &[u8]) -> io::Result<()> {
    let is_new = !path.exists();
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(is_new)
        .open(path)?;
    let mut old = Vec::new();
    file.read_to_end(&mut old)?;

    let (front, end) = data.split_at(old.len().min(data.len()));
    let written = write_at(&mut file, front.len(), end)
        .inspect_err(|_| drop(file.set_len(old.len() as u64)))
        .and_then(|()| {
            write_at(&mut file, 0, front)
                .and_then(|()| file.set_len(data.len() as u64))
                .and_then(|()| flush(&file))
                .inspect_err(|_| {
                    drop(write_at(&mut file, 0, &old));
                    drop(file.set_len(old.len() as u64));
                })
        });
    if written.is_err() && is_new {
        drop(file);
        let _ = fs::remove_file(path);
    }
    written
}

fn write_at(file: &mut fs::File, start: usize, bytes: &[u8]) -> io::Result<()> {
    file.seek(io::SeekFrom::Start(start as u64))?;
    file.write_all(bytes)?;
    flush(file)
}

/// Waits until the bytes are on the disk. Some network and mounted folders cannot do that, which is no failed write.
fn flush(file: &fs::File) -> io::Result<()> {
    match file.sync_all() {
        Err(error)
            if matches!(
                error.kind(),
                io::ErrorKind::Unsupported | io::ErrorKind::InvalidInput
            ) =>
        {
            Ok(())
        }
        synced => synced,
    }
}

fn out_of_space(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

fn make_parent(path: &Path) -> io::Result<()> {
    match path.parent() {
        Some(parent) => fs::create_dir_all(parent),
        None => Ok(()),
    }
}

fn modified_ms(meta: &fs::Metadata) -> f64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |since| since.as_secs_f64() * 1000.0)
}

/// A file's own name, for the timeline: the last piece of its path, or the whole text when there is none.
pub fn name_of(file_path: &str) -> String {
    file_path
        .split(['/', '\\'])
        .rfind(|part| !part.is_empty())
        .unwrap_or(file_path)
        .to_owned()
}

#[cfg(test)]
mod tests;
