//! Routes a file by its extension: which Office reader or writer handles it, and which names are refused outright.

use std::path::Path;

use crate::html::html_document;
use crate::office_docx::write_docx;
use crate::office_error::OfficeError;
use crate::office_html;
use crate::office_pdf::{PAGES_NOT_READ, read_pdf};
use crate::office_pptx::write_pptx;
use crate::office_read::{read_docx, read_pptx, read_xlsx};
use crate::office_xlsx::write_xlsx;

/// The most text one PDF contributes. A longer one is cut off at the page where this is reached.
pub const DOCUMENT_TEXT_LIMIT: usize = 200_000;

/// How many pages of a PDF are read. A thousand-page scan produces almost no text and would otherwise be read in full.
pub const MAX_PDF_PAGES: usize = 500;

/// File extensions that are never opened or written by Draggy, including double extensions that end in one of them.
pub const EXECUTABLE_EXTENSIONS: &[&str] = &[
    ".exe",
    ".msi",
    ".msix",
    ".appx",
    ".com",
    ".scr",
    ".pif",
    ".cpl",
    ".dll",
    ".bat",
    ".cmd",
    ".ps1",
    ".psm1",
    ".psd1",
    ".vbs",
    ".vbe",
    ".js",
    ".jse",
    ".wsf",
    ".wsh",
    ".hta",
    ".lnk",
    ".url",
    ".scf",
    ".reg",
    ".inf",
    ".jar",
    ".app",
    ".dmg",
    ".pkg",
    ".command",
    ".desktop",
    ".run",
    ".appimage",
    ".gadget",
    ".msc",
    ".sh",
    ".bash",
    ".zsh",
    ".chm",
    ".hlp",
    ".application",
    ".appref-ms",
    ".settingcontent-ms",
    ".library-ms",
    ".search-ms",
    ".searchconnector-ms",
    ".msp",
    ".mst",
    ".wsc",
    ".sct",
    ".ws",
    ".vb",
    ".py",
    ".pyw",
    ".xll",
    ".iso",
    ".img",
    ".vhd",
    ".vhdx",
    ".diagcab",
    ".website",
    ".xbap",
    ".jnlp",
    ".ps1xml",
    ".psc1",
    // Windows: installers, launchers and settings files that run or load code when opened.
    ".appinstaller",
    ".appxbundle",
    ".msixbundle",
    ".wsb",
    ".rdp",
    ".theme",
    ".themepack",
    ".deskthemepack",
    ".diagcfg",
    ".diagpkg",
    ".job",
    ".ins",
    ".isp",
    ".shb",
    ".shs",
    ".sys",
    ".ocx",
    ".mde",
    ".accde",
    ".ade",
    ".adp",
    ".msh",
    ".msh1",
    ".msh2",
    ".mshxml",
    ".msh1xml",
    ".msh2xml",
    ".ps2",
    ".ps2xml",
    ".psc2",
    ".xnk",
    ".xla",
    ".xlam",
    ".ppa",
    ".ppam",
    // Scripts an installed interpreter runs on a double-click.
    ".pl",
    ".rb",
    ".rbw",
    ".tcl",
    ".pyz",
    ".pyzw",
    ".pyc",
    ".pyo",
    ".ahk",
    ".au3",
    // macOS: launchers, installers and bundles.
    ".terminal",
    ".tool",
    ".fileloc",
    ".webloc",
    ".inetloc",
    ".afploc",
    ".ftploc",
    ".vncloc",
    ".mailloc",
    ".term",
    ".mobileconfig",
    ".mpkg",
    ".workflow",
    ".prefpane",
    ".kext",
    // Linux: shells, packages and software-centre installers.
    ".csh",
    ".tcsh",
    ".ksh",
    ".fish",
    ".deb",
    ".rpm",
    ".snap",
    ".flatpak",
    ".flatpakref",
    ".flatpakrepo",
];

/// The lowercase extension with its dot, or an empty string when there is none.
fn extension_of(path: &str) -> String {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| format!(".{}", ext.to_lowercase()))
        .unwrap_or_default()
}

/// Whether a file name ends in an executable extension, ignoring case. Windows writes `run.bat.`, `run.bat ` and
/// `run.bat::$DATA` as `run.bat`, so a stream suffix and trailing dots and spaces are dropped before the check.
pub fn is_executable_name(filename: &str) -> bool {
    let base = filename.rsplit(['/', '\\']).next().unwrap_or(filename);
    let stream_free = base.split(':').next().unwrap_or(base);
    let name = stream_free.trim_end_matches(['.', ' ']);
    EXECUTABLE_EXTENSIONS.contains(&extension_of(name).as_str())
}

/// The last part of a name the way Node's `path.basename` gives it, for either slash.
fn base_name(text: &str) -> &str {
    text.trim_end_matches(['/', '\\'])
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or("")
}

/// Whether a file name has a `.pdf` extension, ignoring case.
pub fn is_pdf(name: &str) -> bool {
    Path::new(name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("pdf"))
}

/// The bare name a generated file is saved under, or why the name is refused.
pub fn validate_generated_name(filename: &str) -> Result<String, String> {
    let safe = base_name(filename);
    // On Windows a colon names a drive (`D:x.md` joins to that drive's current folder) or an NTFS stream.
    if safe.is_empty() || safe == "." || safe == ".." || safe.contains(':') {
        return Err("That file name is not usable.".to_owned());
    }
    if is_executable_name(safe) {
        return Err(format!(
            "Refused to write {safe}: Draggy does not create executable or script files that Windows would run on a double-click. Use a .txt or .md extension instead."
        ));
    }
    Ok(safe.to_owned())
}

/// The text of an Office file or PDF, chosen by the name's extension. Other types are refused.
pub fn extract_text(filename: &str, bytes: &[u8]) -> Result<String, OfficeError> {
    let result = match extension_of(filename).as_str() {
        ".docx" => read_docx(bytes),
        ".pptx" => read_pptx(bytes),
        ".xlsx" => read_xlsx(bytes),
        ".pdf" => read_pdf(bytes),
        _ => Err(OfficeError::Unsupported),
    };
    if let Err(error) = &result {
        tracing::warn!(target: "files.documents", error = %error, "extract text failed");
    }
    result
}

/// A document as a chat gets it. When `truncated`, some of the document is missing and the text ends by saying so.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentText {
    pub text: String,
    pub truncated: bool,
}

/// The text of an Office file or PDF, cut to [`DOCUMENT_TEXT_LIMIT`] characters.
pub fn document_text(filename: &str, bytes: &[u8]) -> Result<DocumentText, OfficeError> {
    extract_text(filename, bytes).map(|text| cut_to_limit(&text))
}

fn cut_to_limit(text: &str) -> DocumentText {
    let text = text.trim();
    let Some((end, _)) = text.char_indices().nth(DOCUMENT_TEXT_LIMIT) else {
        return DocumentText {
            text: text.to_owned(),
            truncated: text.ends_with(PAGES_NOT_READ),
        };
    };
    DocumentText {
        text: format!(
            "{}\n\n--- The document goes on. Only its first {DOCUMENT_TEXT_LIMIT} characters were read ---",
            text[..end].trim_end()
        ),
        truncated: true,
    }
}

/// Writes content to a file, chosen by its extension. HTML content goes to the HTML writers, Markdown to the Markdown
/// ones, and other names get the text as it is.
pub fn write_generated_file(path: &Path, content: &str) -> Result<(), OfficeError> {
    let name = path.to_string_lossy();
    let html = html_document(content);
    match extension_of(&name).as_str() {
        ".docx" if let Some(html) = html => {
            let (bytes, blocks) = office_html::docx_from_html(html)?;
            std::fs::write(path, bytes)?;
            tracing::debug!(target: "files.documents", blocks, "html docx written");
            Ok(())
        }
        ".pptx" if let Some(html) = html => {
            let (bytes, slides) = office_html::pptx_from_html(html)?;
            std::fs::write(path, bytes)?;
            tracing::debug!(target: "files.documents", slides, "html pptx written");
            Ok(())
        }
        ".xlsx" if let Some(html) = html => {
            let (bytes, sheets) = office_html::xlsx_from_html(html)?;
            std::fs::write(path, bytes)?;
            tracing::debug!(target: "files.documents", sheets, "html xlsx written");
            Ok(())
        }
        ".docx" => write_docx(path, content).map(|_| ()),
        ".pptx" => write_pptx(path, content).map(|_| ()),
        ".xlsx" => write_xlsx(path, content).map(|_| ()),
        _ => std::fs::write(path, content).map_err(OfficeError::from),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_document_is_cut_and_says_so() {
        let whole = "é".repeat(DOCUMENT_TEXT_LIMIT);
        assert_eq!(
            cut_to_limit(&format!(" {whole}\n")),
            DocumentText {
                text: whole.clone(),
                truncated: false
            }
        );
        let cut = cut_to_limit(&format!("{whole}, and the end"));
        assert!(cut.truncated);
        assert!(!cut.text.contains("the end"));
        let note = cut.text.strip_prefix(&whole).expect("the start is kept");
        assert_eq!(
            note.trim(),
            "--- The document goes on. Only its first 200000 characters were read ---"
        );
    }

    #[test]
    fn a_pdf_with_pages_left_out_counts_as_cut() {
        assert!(
            cut_to_limit("--- Page 1 ---\nHi\n\n--- 3 further pages were not read ---").truncated
        );
        assert!(!cut_to_limit("--- Page 1 ---\nHi").truncated);
    }

    #[test]
    fn base_name_takes_the_last_part_for_either_slash() {
        assert_eq!(base_name(r"a\b\c.txt"), "c.txt");
        assert_eq!(base_name("a/b/"), "b");
        assert_eq!(base_name(""), "");
    }

    #[test]
    fn generated_names_lose_folders_and_refuse_scripts() {
        assert_eq!(
            validate_generated_name("../../a/notes.md").unwrap(),
            "notes.md"
        );
        assert_eq!(validate_generated_name(r"C:\x\y.txt").unwrap(), "y.txt");
        for unusable in ["", ".", "..", "a/..", "D:x.md", "a.md:stream"] {
            assert_eq!(
                validate_generated_name(unusable).unwrap_err(),
                "That file name is not usable.",
                "{unusable}"
            );
        }
        let refused = validate_generated_name("run.bat").unwrap_err();
        assert!(refused.starts_with("Refused to write run.bat: Draggy does not create executable"));
    }

    #[test]
    fn executable_names_are_refused_whatever_their_case() {
        assert!(is_executable_name("payload.exe"));
        assert!(is_executable_name("Run.BaT"));
        assert!(is_executable_name("invoice.pdf.exe"));
        assert!(!is_executable_name("executive-summary.docx"));
        assert!(!is_executable_name("Makefile"));
    }

    #[test]
    fn launchers_of_each_system_count_as_executable() {
        let names = "a.lnk a.url a.scf a.library-ms a.settingcontent-ms a.wsb a.rdp a.theme a.appinstaller \
            a.command a.terminal a.fileloc a.webloc a.app a.desktop a.AppImage a.deb a.flatpakref a.rb a.pl a.pyz \
            a.afploc a.ftploc a.vncloc a.mailloc a.ahk a.au3 a.term";
        for name in names.split_whitespace() {
            assert!(is_executable_name(name), "{name}");
        }
    }

    #[test]
    fn an_unsupported_type_is_refused() {
        assert!(matches!(
            extract_text("a.odt", b""),
            Err(OfficeError::Unsupported)
        ));
    }

    #[test]
    fn other_extensions_get_the_text_as_it_is() {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let dir = std::env::temp_dir().join(format!("draggy-office-files-{nanos}"));
        std::fs::create_dir_all(&dir).expect("makes a folder");
        let path = dir.join("notes.md");
        write_generated_file(&path, "# hello").expect("writes");
        assert_eq!(std::fs::read_to_string(&path).expect("reads"), "# hello");
        std::fs::remove_dir_all(&dir).expect("cleans up");
    }
}
