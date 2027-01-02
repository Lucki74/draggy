//! A project's folder of files: what it holds, what goes to the model whole, and what may be added.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use crate::ipc::documents::safe_name;
use crate::ipc::library::scan;

const FOLDER: &str = "project-files";
const MAX_FILE_BYTES: usize = 20 * 1024 * 1024;
const MAX_FILES: usize = 50;
/// Bytes of all files sent whole with every message, about 6000 tokens in any script.
const WHOLE_BYTES: usize = 24_000;

#[derive(Debug, Clone)]
pub(super) struct Kept {
    pub name: String,
    pub text: Arc<str>,
    pub chars: usize,
    pub whole: bool,
    pub unreadable: bool,
}

/// A project's folder, or None for an id that could name anything else.
pub(super) fn folder(data: &Path, project: &str) -> Option<PathBuf> {
    let plain = !project.is_empty()
        && project.len() <= 64
        && project
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    plain.then(|| data.join(FOLDER).join(project))
}

/// The file's text, read again only when the file changed. Reading a long PDF takes seconds, and every message asks.
fn text_of(path: &Path) -> io::Result<Arc<str>> {
    type Read = (Option<SystemTime>, u64, Arc<str>);
    static TEXTS: LazyLock<Mutex<HashMap<PathBuf, Read>>> = LazyLock::new(Mutex::default);
    let texts = || TEXTS.lock().unwrap_or_else(PoisonError::into_inner);
    let meta = fs::metadata(path)?;
    let stamp = (meta.modified().ok(), meta.len());
    if let Some((modified, size, text)) = texts().get(path)
        && (*modified, *size) == stamp
    {
        return Ok(Arc::clone(text));
    }
    let text: Arc<str> = scan::read_text(path).map_err(io::Error::other)?.into();
    let mut texts = texts();
    texts.retain(|known, _| known.exists());
    texts.insert(path.to_owned(), (stamp.0, stamp.1, Arc::clone(&text)));
    Ok(text)
}

/// The project's files by name. The shortest are sent whole, as many as fit a model's window of `window` tokens.
pub(super) fn kept(folder: &Path, window: Option<usize>) -> io::Result<Vec<Kept>> {
    // A token is three to four bytes, so one byte for each leaves most of the window to the conversation.
    let room = window.map_or(WHOLE_BYTES, |tokens| tokens.min(WHOLE_BYTES));
    if !folder.exists() {
        return Ok(Vec::new());
    }
    let mut files = Vec::new();
    for entry in fs::read_dir(folder)? {
        let path = entry?.path();
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        if name.starts_with('.') || !path.is_file() {
            continue;
        }
        // A file that can't be read now is named as unread, not sent as an empty one.
        let text = text_of(&path).ok();
        files.push(Kept {
            name,
            chars: text.as_ref().map_or(0, |text| text.chars().count()),
            whole: text.is_some(),
            unreadable: text.is_none(),
            text: text.unwrap_or_default(),
        });
    }
    files.sort_by(|a, b| (a.text.len(), &a.name).cmp(&(b.text.len(), &b.name)));
    let mut total = 0;
    for file in &mut files {
        total += file.text.len();
        file.whole = file.whole && total <= room;
    }
    files.sort_by_key(|file| file.name.to_lowercase());
    Ok(files)
}

/// Why a file is not taken, as a word the page has a sentence for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refusal {
    Type,
    Size,
    Count,
    Empty,
}

impl Refusal {
    pub fn code(self) -> &'static str {
        match self {
            Self::Type => "type",
            Self::Size => "size",
            Self::Count => "count",
            Self::Empty => "empty",
        }
    }
}

/// Puts a copy into the folder, and returns the name it got. The same file added twice stays one.
pub(super) fn keep(folder: &Path, name: &str, bytes: &[u8]) -> io::Result<Result<String, Refusal>> {
    // One at a time, so two files of one name cannot take the same place.
    static ADDING: Mutex<()> = Mutex::new(());
    let _adding = ADDING.lock().unwrap_or_else(PoisonError::into_inner);
    let name = safe_name(name);
    let name = name.trim_start_matches('.').trim_end_matches(['.', ' ']);
    if name.is_empty() || !scan::eligible(Path::new(name)) {
        return Ok(Err(Refusal::Type));
    }
    if bytes.len() > MAX_FILE_BYTES {
        return Ok(Err(Refusal::Size));
    }
    fs::create_dir_all(folder)?;
    let (stem, extension) = name.rsplit_once('.').unwrap_or((name, ""));
    let mut free = name.to_owned();
    let mut number = 2;
    while folder.join(&free).exists() {
        if fs::read(folder.join(&free))? == bytes {
            return Ok(Ok(free));
        }
        free = format!("{stem} ({number}).{extension}");
        number += 1;
    }
    if kept(folder, None)?.len() >= MAX_FILES {
        return Ok(Err(Refusal::Count));
    }
    // Written under a hidden name first, so a file cut short by a crash never counts as one of the project's.
    let partial = folder.join(format!(".adding.{extension}"));
    fs::write(&partial, bytes)?;
    let readable = scan::read_text(&partial).is_ok_and(|text| !text.trim().is_empty());
    if !readable {
        fs::remove_file(&partial)?;
        return Ok(Err(Refusal::Empty));
    }
    fs::rename(&partial, folder.join(&free))?;
    Ok(Ok(free))
}

/// Deletes the copy of that name. Only a name the list shows is a file of the project, so no path leads out.
pub(super) fn discard(folder: &Path, name: &str) -> io::Result<()> {
    match kept(folder, None)?.iter().find(|file| file.name == name) {
        Some(file) => fs::remove_file(folder.join(&file.name)),
        None => Ok(()),
    }
}

const MARK: &str = ".deleting-";

fn mark_of(folder: &Path) -> Option<PathBuf> {
    let project = folder.file_name()?.to_str()?;
    Some(folder.with_file_name(format!("{MARK}{project}")))
}

/// Notes beside a project's folder that it is being deleted. A project without files needs no note.
pub(super) fn mark(folder: &Path) -> io::Result<()> {
    match mark_of(folder) {
        Some(mark) if folder.exists() => fs::write(mark, ""),
        _ => Ok(()),
    }
}

pub(super) fn unmark(folder: &Path) -> io::Result<()> {
    mark_of(folder).map_or(Ok(()), |mark| gone(fs::remove_file(mark)))
}

/// The projects whose deletion was begun and not finished.
pub(super) fn marked(data: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(data.join(FOLDER)) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| Some(entry.file_name().to_str()?.strip_prefix(MARK)?.to_owned()))
        .filter(|project| folder(data, project).is_some())
        .collect()
}

pub(super) fn discard_all(folder: &Path) -> io::Result<()> {
    gone(fs::remove_dir_all(folder))
}

fn gone(removed: io::Result<()>) -> io::Result<()> {
    match removed {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(folder: &Path, whole: bool) -> Vec<String> {
        kept(folder, None)
            .expect("kept")
            .into_iter()
            .filter(|file| file.whole == whole)
            .map(|file| file.name)
            .collect()
    }

    #[test]
    fn an_id_never_leads_out_of_the_folder() {
        let data = Path::new("/data");
        assert_eq!(
            folder(data, "a1-b2"),
            Some(PathBuf::from("/data/project-files/a1-b2"))
        );
        for id in ["", "..", "a/b", "a\\b", "../../chats", "C:"] {
            assert_eq!(folder(data, id), None, "{id}");
        }
    }

    #[test]
    fn a_name_stays_inside_the_folder() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join("project-files/thesis");
        let name = keep(&folder, "../../outside.md", b"text")
            .expect("write")
            .expect("taken");
        assert!(folder.join(&name).is_file(), "{name}");
        assert!(!dir.path().join("outside.md").exists());
        assert_eq!(names(&folder, true), [name]);
    }

    #[test]
    fn the_same_file_twice_is_one_and_another_of_its_name_gets_a_number() {
        let dir = tempfile::tempdir().expect("tempdir");
        let add = |text: &str| {
            keep(dir.path(), "notes.md", text.as_bytes())
                .expect("write")
                .expect("taken")
        };
        assert_eq!(add("first"), "notes.md");
        assert_eq!(add("first"), "notes.md");
        assert_eq!(add("second"), "notes (2).md");
        assert_eq!(names(dir.path(), true), ["notes (2).md", "notes.md"]);
        assert_eq!(
            fs::read(dir.path().join("notes.md")).expect("read"),
            b"first"
        );
    }

    #[test]
    fn keeps_a_large_file_byte_for_byte_and_never_sends_it_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        let bytes = "Shade cools a street.\n".repeat(300_000).into_bytes();
        assert!(bytes.len() > 6_000_000);
        keep(dir.path(), "interviews.txt", &bytes)
            .expect("write")
            .expect("taken");
        assert_eq!(
            fs::read(dir.path().join("interviews.txt")).expect("read"),
            bytes
        );
        assert_eq!(names(dir.path(), false), ["interviews.txt"]);
    }

    #[test]
    fn discards_only_a_file_of_the_project() {
        let dir = tempfile::tempdir().expect("tempdir");
        let folder = dir.path().join("thesis");
        fs::write(dir.path().join("outside.md"), "text").expect("write");
        for name in ["a.md", "b.md"] {
            keep(&folder, name, b"text").expect("write").expect("taken");
        }
        for name in ["", ".", "../outside.md", "A.md"] {
            discard(&folder, name).expect("nothing to delete");
        }
        assert_eq!(names(&folder, true), ["a.md", "b.md"]);
        assert!(dir.path().join("outside.md").exists());
        discard(&folder, "a.md").expect("deleted");
        assert_eq!(names(&folder, true), ["b.md"]);
    }

    #[test]
    fn says_why_a_file_is_not_taken_and_leaves_nothing_behind() {
        let dir = tempfile::tempdir().expect("tempdir");
        let refused = |name: &str, bytes: &[u8]| {
            keep(dir.path(), name, bytes)
                .expect("write")
                .expect_err("refused")
        };
        assert_eq!(refused("photo.png", b"png"), Refusal::Type);
        assert_eq!(refused(".md", b"text"), Refusal::Type);
        assert_eq!(
            refused("big.txt", &vec![b'a'; MAX_FILE_BYTES + 1]),
            Refusal::Size
        );
        assert_eq!(refused("blank.txt", b" \n"), Refusal::Empty);
        assert_eq!(refused("broken.pdf", b"not a pdf"), Refusal::Empty);
        assert_eq!(fs::read_dir(dir.path()).expect("dir").count(), 0);
        for number in 0..MAX_FILES {
            keep(dir.path(), &format!("{number}.txt"), b"text")
                .expect("write")
                .expect("taken");
        }
        assert_eq!(refused("one more.txt", b"text"), Refusal::Count);
    }

    #[test]
    fn sends_the_shortest_files_whole_until_they_are_too_much() {
        let dir = tempfile::tempdir().expect("tempdir");
        for (name, chars) in [
            ("book.txt", 23_000),
            ("a list.txt", 500),
            ("Notes.txt", 900),
        ] {
            keep(dir.path(), name, "é".repeat(chars).as_bytes())
                .expect("write")
                .expect("taken");
        }
        assert_eq!(names(dir.path(), true), ["a list.txt", "Notes.txt"]);
        assert_eq!(names(dir.path(), false), ["book.txt"]);
    }

    #[test]
    fn a_small_window_takes_fewer_files_whole() {
        let dir = tempfile::tempdir().expect("tempdir");
        for (name, text) in [
            ("latin.txt", "a".repeat(3_000)),
            ("chinese.txt", "字".repeat(3_000)),
        ] {
            keep(dir.path(), name, text.as_bytes())
                .expect("write")
                .expect("taken");
        }
        let whole = |window| -> Vec<String> {
            let files = kept(dir.path(), window).expect("kept");
            files
                .into_iter()
                .filter(|file| file.whole)
                .map(|file| file.name)
                .collect()
        };
        assert_eq!(whole(None), ["chinese.txt", "latin.txt"]);
        assert_eq!(whole(Some(200_000)), ["chinese.txt", "latin.txt"]);
        assert_eq!(whole(Some(8_192)), ["latin.txt"]);
        assert!(whole(Some(2_048)).is_empty());
    }

    #[test]
    fn a_file_that_cannot_be_read_is_not_passed_off_as_empty() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::write(dir.path().join("broken.pdf"), b"not a pdf").expect("write");
        assert_eq!(names(dir.path(), false), ["broken.pdf"]);
        assert!(names(dir.path(), true).is_empty());
        let files = kept(dir.path(), None).expect("kept");
        assert!(files[0].unreadable);
    }

    #[test]
    fn a_deletion_cut_short_is_remembered_until_its_files_are_gone() {
        let dir = tempfile::tempdir().expect("tempdir");
        let project = |id: &str| folder(dir.path(), id).expect("folder");
        for id in ["thesis", "garden"] {
            keep(&project(id), "a.md", b"text")
                .expect("write")
                .expect("taken");
        }
        mark(&project("thesis")).expect("noted");
        mark(&project("without-files")).expect("nothing to note");
        assert_eq!(marked(dir.path()), ["thesis"]);

        for _ in 0..2 {
            discard_all(&project("thesis")).expect("deleted");
            unmark(&project("thesis")).expect("settled");
        }
        assert!(marked(dir.path()).is_empty());
        assert!(!project("thesis").exists());
        assert_eq!(names(&project("garden"), true), ["a.md"]);
    }

    #[test]
    fn reads_a_changed_file_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("notes.md");
        fs::write(&path, "before").expect("write");
        assert_eq!(&*text_of(&path).expect("text"), "before");
        fs::write(&path, "after it changed").expect("write");
        assert_eq!(&*text_of(&path).expect("text"), "after it changed");
    }
}
