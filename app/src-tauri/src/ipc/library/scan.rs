//! Finds the indexable files under a folder and reads their text, as the library's walk did.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use draggy_documents::office_files::{DOCUMENT_TEXT_LIMIT, extract_text};

const MAX_FILE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_DEPTH: usize = 12;
const OFFICE_EXTENSIONS: &[&str] = &[".docx", ".pptx", ".xlsx", ".pdf"];
const TEXT_EXTENSIONS: &[&str] = &[
    ".txt",
    ".md",
    ".markdown",
    ".rst",
    ".log",
    ".csv",
    ".tsv",
    ".json",
    ".yaml",
    ".yml",
    ".xml",
    ".toml",
    ".ini",
    ".cfg",
    ".conf",
    ".tex",
    ".js",
    ".jsx",
    ".ts",
    ".tsx",
    ".mjs",
    ".cjs",
    ".html",
    ".htm",
    ".css",
    ".scss",
    ".vue",
    ".svelte",
    ".py",
    ".rb",
    ".go",
    ".rs",
    ".java",
    ".kt",
    ".swift",
    ".c",
    ".h",
    ".cpp",
    ".cc",
    ".hpp",
    ".cs",
    ".php",
    ".lua",
    ".r",
    ".pl",
    ".dart",
    ".scala",
    ".sh",
    ".sql",
    ".graphql",
];
const SKIP_DIRECTORIES: &[&str] = &[
    "node_modules",
    ".git",
    ".svn",
    ".hg",
    "dist",
    "build",
    "out",
    "target",
    "__pycache__",
    ".venv",
    "venv",
    ".next",
    ".nuxt",
    ".cache",
    "vendor",
    "Library",
    "AppData",
    "$RECYCLE.BIN",
    "System Volume Information",
];

/// A file the walk kept: its path, modified time in milliseconds, and size in bytes.
#[derive(Debug, Clone)]
pub struct FileInfo {
    pub path: PathBuf,
    pub mtime: i64,
    pub size: u64,
}

fn extension(path: &Path) -> String {
    path.extension()
        .map(|ext| format!(".{}", ext.to_string_lossy().to_lowercase()))
        .unwrap_or_default()
}

fn is_office(path: &Path) -> bool {
    OFFICE_EXTENSIONS.contains(&extension(path).as_str())
}

pub fn eligible(path: &Path) -> bool {
    let ext = extension(path);
    TEXT_EXTENSIONS.contains(&ext.as_str()) || OFFICE_EXTENSIONS.contains(&ext.as_str())
}

/// What a walk found, and what it could not look into.
#[derive(Debug, Default)]
pub struct Walked {
    pub files: Vec<FileInfo>,
    /// Folders and files that are there but could not be read, so nothing below them counts as gone.
    pub unread: Vec<PathBuf>,
    /// Nothing at all is in the root, as in the place of a drive that is not connected.
    pub bare: bool,
}

/// Every eligible file under the root, skipping hidden entries, build folders and very large files.
pub fn walk(root: &Path) -> Walked {
    let mut found = Walked {
        bare: fs::read_dir(root).is_ok_and(|mut entries| entries.next().is_none()),
        ..Walked::default()
    };
    walk_into(root, &mut found, 0);
    found
}

fn walk_into(dir: &Path, found: &mut Walked, depth: usize) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        found.unread.push(dir.to_owned());
        return;
    };
    for entry in entries {
        let Ok(entry) = entry else {
            found.unread.push(dir.to_owned());
            return;
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && name != ".env" {
            continue;
        }
        let full = entry.path();
        let Ok(kind) = entry.file_type() else {
            found.unread.push(full);
            continue;
        };
        if kind.is_dir() {
            if !SKIP_DIRECTORIES.contains(&name.as_str()) {
                walk_into(&full, found, depth + 1);
            }
            continue;
        }
        if !kind.is_file() || !eligible(&full) {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            found.unread.push(full);
            continue;
        };
        let size = meta.len();
        if size == 0 || size > MAX_FILE_BYTES {
            continue;
        }
        let mtime = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as i64);
        found.files.push(FileInfo {
            path: full,
            mtime,
            size,
        });
    }
}

/// The text of a file, cut to the document limit. Office files go through their own readers.
pub fn read_text(path: &Path) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|error| error.to_string())?;
    let text = if is_office(path) {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        extract_text(&name, &bytes).map_err(|error| error.to_string())?
    } else {
        decode_text(&bytes)
    };
    Ok(text.chars().take(DOCUMENT_TEXT_LIMIT).collect())
}

/// Text bytes as a string. Windows saves "Unicode" text as UTF-16, which its byte order mark gives away.
fn decode_text(bytes: &[u8]) -> String {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = rest
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| unit(*pair))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utf16_text_with_a_byte_order_mark_is_read_as_text() {
        let dir = tempfile::tempdir().expect("tempdir");
        let text = "Quarter,Total\nQ1,Ünïcode";
        let le: Vec<u8> = [0xFF, 0xFE]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_le_bytes))
            .collect();
        let be: Vec<u8> = [0xFE, 0xFF]
            .into_iter()
            .chain(text.encode_utf16().flat_map(u16::to_be_bytes))
            .collect();
        for (name, bytes) in [("le.csv", le), ("be.csv", be)] {
            let path = dir.path().join(name);
            fs::write(&path, bytes).expect("write");
            assert_eq!(read_text(&path).expect("read"), text, "{name}");
        }
    }

    #[test]
    fn only_listed_extensions_are_eligible() {
        assert!(eligible(Path::new("notes.MD")));
        assert!(eligible(Path::new("report.docx")));
        assert!(!eligible(Path::new("photo.png")));
    }

    #[test]
    fn hidden_and_build_folders_are_skipped() {
        let dir = tempfile::tempdir().expect("tempdir");
        fs::create_dir_all(dir.path().join("node_modules")).expect("mkdir");
        fs::create_dir_all(dir.path().join("docs")).expect("mkdir");
        fs::write(dir.path().join("node_modules").join("a.md"), "x").expect("write");
        fs::write(dir.path().join(".hidden.md"), "x").expect("write");
        fs::write(dir.path().join("docs").join("b.md"), "hello world").expect("write");
        let walked = walk(dir.path());
        assert!(!walked.bare && walked.unread.is_empty());
        let found = walked.files;
        assert_eq!(found.len(), 1);
        assert!(found[0].path.ends_with("b.md"));
        assert_eq!(read_text(&found[0].path).expect("read"), "hello world");
    }
}
