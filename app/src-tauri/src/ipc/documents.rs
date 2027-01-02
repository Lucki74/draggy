//! Handlers for read-document and chat:export. Text extraction comes from draggy_documents; a chat leaves the app
//! only through the save dialog or a copy the user asks for, so nothing is written before the user picks a path.

use std::path::Path;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use draggy_documents::office_files::document_text;
use draggy_storage::{SessionImportError, StorageError};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};
use tauri_plugin_dialog::DialogExt;
use tauri_plugin_opener::OpenerExt;

use super::pdf_writer;
use super::storage::blocking;
use super::{IpcError, Registry};
use crate::AppState;

const DEFAULT_CHAT_NAME: &str = "Conversation";

pub fn register_all(registry: &mut Registry) {
    register!(registry, "read-document" => read_document);
    register!(registry, "chat:export" => export_chat);
    register!(registry, "chat:export-session" => export_session);
    register!(registry, "chat:session-json" => session_json);
    register!(registry, "chat:import-session" => import_session);
}

/// The bridge sends a Uint8Array through JSON, so it arrives as an index-keyed object; base64 and arrays also work.
pub(crate) fn bytes_arg(value: Option<&Value>) -> Option<Vec<u8>> {
    match value? {
        Value::String(encoded) => STANDARD.decode(encoded).ok(),
        Value::Array(items) => items
            .iter()
            .map(|item| item.as_u64().and_then(|n| u8::try_from(n).ok()))
            .collect(),
        Value::Object(map) => (0..map.len())
            .map(|index| {
                map.get(&index.to_string())
                    .and_then(Value::as_u64)
                    .and_then(|n| u8::try_from(n).ok())
            })
            .collect(),
        _ => None,
    }
}

async fn read_document(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let filename = args
        .first()
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let Some(bytes) = bytes_arg(args.get(1)) else {
        return Ok(json!({ "success": false, "error": "No document data" }));
    };
    let outcome = blocking(move || document_text(&filename, &bytes)).await?;
    Ok(match outcome {
        Ok(read) if read.text.is_empty() => {
            json!({ "success": false, "error": "No readable text found" })
        }
        Ok(read) => json!({ "success": true, "text": read.text, "truncated": read.truncated }),
        Err(error) => json!({ "success": false, "error": error.to_string() }),
    })
}

async fn export_chat(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request = args.into_iter().next().unwrap_or(Value::Null);
    let ext = export_format(request.get("ext").and_then(Value::as_str));
    let content = request
        .get("content")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let limit = if matches!(ext, "svg" | "png") {
        MAX_IMAGE_EXPORT_BYTES
    } else {
        MAX_EXPORT_BYTES
    };
    if content.len() > limit {
        return Err(IpcError::Failed("export is too large".into()));
    }
    if ext == "svg" {
        check_svg(content).map_err(IpcError::Failed)?;
    }
    let content = content.to_owned();
    let raw_name = request
        .get("defaultName")
        .and_then(Value::as_str)
        .filter(|name| !name.is_empty())
        .unwrap_or(DEFAULT_CHAT_NAME);
    let name = safe_name(raw_name);
    if name != raw_name
        && let Some(state) = app.try_state::<AppState>()
    {
        state.diag.debug(
            "browser.dialogs",
            "download name sanitised",
            Some(json!({ "changed": true, "len": name.chars().count() })),
        );
    }
    let default_file = if name.is_empty() {
        format!("{DEFAULT_CHAT_NAME}.{ext}")
    } else {
        name
    };

    let Some(picked) = pick_save_path(&app, &default_file, filter_label(ext), ext).await else {
        return Ok(json!({ "saved": false }));
    };

    let target = with_extension(picked, ext);
    // PNG and WAV arrive as base64 so the bytes survive the JSON bridge.
    let content = if ext == "png" {
        decode_png(&content).map_err(IpcError::Failed)?
    } else if ext == "wav" {
        STANDARD
            .decode(&content)
            .map_err(|error| IpcError::Failed(error.to_string()))?
    } else {
        content.into_bytes()
    };
    let bytes = content.len();
    if ext == "pdf" {
        // The PDF is laid out from the HTML transcript.
        pdf_writer::write_pdf(&app, &target, &String::from_utf8_lossy(&content))
            .await
            .map_err(IpcError::Failed)?;
    } else {
        let write_target = target.clone();
        blocking(move || {
            replace_file(&write_target, |file| {
                std::io::Write::write_all(file, &content).map_err(|error| error.to_string())
            })
        })
        .await?
        .map_err(IpcError::Failed)?;
    }
    let file = target.to_string_lossy().into_owned();
    if let Some(state) = app.try_state::<AppState>() {
        state.diag.info(
            "files",
            "chat exported",
            Some(json!({ "format": ext, "bytes": bytes })),
        );
    }
    let _ = app.opener().reveal_item_in_dir(&target);
    Ok(json!({ "saved": true, "file": file, "bytes": bytes }))
}

/// Writes a file beside `target` and puts it in its place once `write` is done. When that fails, a file that was there
/// before stays as it was.
pub(super) fn replace_file<T>(
    target: &Path,
    write: impl FnOnce(&mut std::fs::File) -> Result<T, String>,
) -> Result<T, String> {
    let text = |error: std::io::Error| error.to_string();
    // A link keeps pointing at its file, which is the one that changes.
    let target = std::fs::canonicalize(target).unwrap_or_else(|_| target.to_owned());
    let before = std::fs::metadata(&target)
        .map(|file| file.permissions())
        .ok();
    if before.as_ref().is_some_and(std::fs::Permissions::readonly) {
        return Err(text(std::io::ErrorKind::PermissionDenied.into()));
    }
    let mut random = [0; 8];
    getrandom::fill(&mut random).map_err(|error| error.to_string())?;
    let name = format!(".{:016x}.part", u64::from_ne_bytes(random));
    let beside = target.with_file_name(name);
    let mut file = std::fs::File::create_new(&beside).map_err(text)?;
    let written = write(&mut file).and_then(|value| {
        if let Some(before) = before {
            file.set_permissions(before).map_err(text)?;
        }
        file.sync_all().map_err(text)?;
        Ok(value)
    });
    drop(file);
    let replaced = written.and_then(|value| {
        std::fs::rename(&beside, &target).map_err(text)?;
        Ok(value)
    });
    if replaced.is_err() {
        drop(std::fs::remove_file(&beside));
    }
    replaced
}

/// The path the user picked in a Save dialog opened on Documents, or the e2e answer in a debug build.
pub(super) async fn pick_save_path(
    app: &AppHandle,
    suggested: &str,
    label: &str,
    ext: &str,
) -> Option<std::path::PathBuf> {
    if let Some(path) = super::e2e_dialog::answer() {
        return Some(path);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file().set_file_name(suggested);
    // A name such as LICENSE has no ending to filter by.
    if !ext.is_empty() {
        dialog = dialog.add_filter(label, &[ext]);
    }
    if let Ok(documents) = app.path().document_dir() {
        dialog = dialog.set_directory(documents);
    }
    dialog.save_file(move |picked| {
        let _ = tx.send(picked);
    });
    match rx.await {
        Ok(Some(picked)) => picked.into_path().ok(),
        _ => None,
    }
}

const SESSION_EXT: &str = "draggy-session";

/// Writes one chat as a session archive. The writer in draggy_storage decides what goes in; this only picks the file.
async fn export_session(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let chat_id = args
        .first()
        .and_then(|request| request.get("chatId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let raw_name = args
        .first()
        .and_then(|request| request.get("defaultName"))
        .and_then(Value::as_str)
        .unwrap_or(DEFAULT_CHAT_NAME);
    let name = safe_name(raw_name);
    let name = if name.is_empty() {
        DEFAULT_CHAT_NAME.to_owned()
    } else {
        name
    };
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return Err(IpcError::Failed("The chat database is not open.".into()));
    };
    let suggested = format!("{name}.{SESSION_EXT}");
    let Some(picked) = pick_save_path(&app, &suggested, "Draggy session", SESSION_EXT).await else {
        return Ok(json!({ "saved": false }));
    };
    let target = with_extension(picked, SESSION_EXT);
    let write_target = target.clone();
    let written = blocking(move || -> Result<_, String> {
        replace_file(&write_target, |file| {
            let mut out = std::io::BufWriter::new(file);
            let summary = storage
                .export_session(&chat_id, &mut out)
                .map_err(|error| error.to_string())?;
            std::io::Write::flush(&mut out).map_err(|error| error.to_string())?;
            summary.ok_or_else(|| "That chat is not saved yet.".to_owned())
        })
    })
    .await?
    .map_err(IpcError::Failed)?;
    let bytes = std::fs::metadata(&target)
        .map(|meta| meta.len())
        .unwrap_or(0);
    if let Some(state) = app.try_state::<AppState>() {
        state.diag.info(
            "files",
            "session exported",
            Some(json!({ "messages": written.messages, "blobs": written.blobs, "checkpoints": written.checkpoints, "bytes": bytes })),
        );
    }
    let _ = app.opener().reveal_item_in_dir(&target);
    Ok(json!({ "saved": true, "file": target.to_string_lossy(), "bytes": bytes }))
}

/// The session archive's chat.json for a copy to the clipboard. Nothing is written, so there is no dialog.
async fn session_json(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let chat_id = args
        .first()
        .and_then(|request| request.get("chatId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return Err(IpcError::Failed("The chat database is not open.".into()));
    };
    let text = blocking(move || storage.session_json(&chat_id))
        .await?
        .map_err(|error| IpcError::Failed(error.to_string()))?
        .ok_or_else(|| IpcError::Failed("That chat is not saved yet.".into()))?;
    Ok(Value::String(text))
}

/// What the renderer tells the user about an archive the reader refused. None is a failure of this machine, not the file.
fn import_refusal(error: &StorageError) -> Option<&'static str> {
    match error {
        StorageError::SessionImport(SessionImportError::NewerVersion { .. }) => Some("newer"),
        StorageError::SessionImport(
            SessionImportError::TooManyEntries(_) | SessionImportError::TooLarge(_),
        ) => Some("too-large"),
        StorageError::SessionImport(_) | StorageError::Zip(_) | StorageError::Json(_) => {
            Some("invalid")
        }
        _ => None,
    }
}

/// Reads a session archive the user picks into a new chat. The reader in draggy_storage checks the file and picks fresh ids.
async fn import_session(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let workspace_id = args
        .first()
        .and_then(|request| request.get("workspaceId"))
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    let Some(storage) = app.state::<AppState>().storage.handle() else {
        return Err(IpcError::Failed("The chat database is not open.".into()));
    };
    let Some(picked) = pick_open_path(&app, "Draggy session", SESSION_EXT).await else {
        return Ok(json!({ "imported": false }));
    };
    let outcome = blocking(move || -> Result<_, StorageError> {
        let file = std::fs::File::open(&picked)?;
        storage.import_session(std::io::BufReader::new(file), &workspace_id)
    })
    .await?;
    let chat = match outcome {
        Ok(chat) => chat,
        Err(error) => {
            let Some(reason) = import_refusal(&error) else {
                return Err(IpcError::Failed(error.to_string()));
            };
            if let Some(state) = app.try_state::<AppState>() {
                state.diag.warn(
                    "files",
                    "session import refused",
                    Some(json!({ "reason": reason, "error": error.to_string() })),
                );
            }
            return Ok(json!({ "imported": false, "reason": reason }));
        }
    };
    if let Some(state) = app.try_state::<AppState>() {
        let messages = chat.messages.as_ref().map_or(0, Vec::len);
        state.diag.info(
            "files",
            "session imported",
            Some(json!({ "messages": messages })),
        );
    }
    Ok(json!({ "imported": true, "chat": chat }))
}

/// The file the user picked in an Open dialog on Documents, or the e2e answer in a debug build.
pub(super) async fn pick_open_path(
    app: &AppHandle,
    label: &str,
    ext: &str,
) -> Option<std::path::PathBuf> {
    if let Some(path) = super::e2e_dialog::answer() {
        return Some(path);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let mut dialog = app.dialog().file().add_filter(label, &[ext]);
    if let Ok(documents) = app.path().document_dir() {
        dialog = dialog.set_directory(documents);
    }
    dialog.pick_file(move |picked| {
        let _ = tx.send(picked);
    });
    match rx.await {
        Ok(Some(picked)) => picked.into_path().ok(),
        _ => None,
    }
}

/// Largest export accepted over IPC (64 MiB of text or base64).
const MAX_EXPORT_BYTES: usize = 64 * 1024 * 1024;
/// Largest SVG or PNG export (8 MiB of markup or base64).
const MAX_IMAGE_EXPORT_BYTES: usize = 8 * 1024 * 1024;
const PNG_MAGIC: &[u8] = &[0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/// Maps the requested extension to a known export format, defaulting to markdown.
fn export_format(ext: Option<&str>) -> &'static str {
    match ext {
        Some("html") => "html",
        Some("pdf") => "pdf",
        Some("svg") => "svg",
        Some("png") => "png",
        Some("wav") => "wav",
        Some("json") => "json",
        _ => "md",
    }
}

fn filter_label(ext: &str) -> &'static str {
    match ext {
        "html" => "HTML",
        "pdf" => "PDF",
        "svg" => "SVG",
        "png" => "PNG",
        "wav" => "WAV",
        "json" => "JSON",
        _ => "Markdown",
    }
}

/// Accepts only an SVG document root with no script or foreignObject markup.
fn check_svg(content: &str) -> Result<(), String> {
    let text = content.trim_start();
    let lower = text.to_ascii_lowercase();
    if !(lower.starts_with("<svg") || lower.starts_with("<?xml")) {
        return Err("export is not an SVG document".into());
    }
    if lower.contains("<script") || lower.contains("<foreignobject") {
        return Err("SVG export contains active markup".into());
    }
    Ok(())
}

/// Decodes a base64 PNG, with or without its data URL prefix, and checks the signature.
fn decode_png(content: &str) -> Result<Vec<u8>, String> {
    let encoded = content.trim_start_matches("data:image/png;base64,");
    let bytes = STANDARD
        .decode(encoded)
        .map_err(|error| error.to_string())?;
    if !bytes.starts_with(PNG_MAGIC) {
        return Err("not a PNG".into());
    }
    Ok(bytes)
}

/// Replaces the characters a file name cannot hold with spaces.
pub(super) fn safe_name(raw: &str) -> String {
    raw.chars()
        .map(|c| {
            if matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control() {
                ' '
            } else {
                c
            }
        })
        .collect::<String>()
        .trim()
        .to_owned()
}

/// Adds an ending the user left out, unless that names an existing file: the dialog asked about replacing the picked
/// one only, so then the picked name stays as it is.
pub(super) fn with_extension(picked: std::path::PathBuf, ext: &str) -> std::path::PathBuf {
    let text = picked.to_string_lossy().into_owned();
    if text.to_lowercase().ends_with(&format!(".{ext}")) {
        return picked;
    }
    let named = std::path::PathBuf::from(format!("{text}.{ext}"));
    if named.exists() { picked } else { named }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_export_that_fails_leaves_the_old_file_alone() {
        let folder = tempfile::tempdir().expect("a folder");
        let target = folder.path().join("chat.draggy-session");
        let names = || {
            let entries = std::fs::read_dir(folder.path()).expect("lists");
            entries.count()
        };
        let write = |text: &'static str, outcome: Result<(), String>| {
            replace_file(&target, move |file| {
                std::io::Write::write_all(file, text.as_bytes()).expect("writes");
                outcome
            })
        };
        assert!(write("half", Err("no such chat".into())).is_err());
        assert_eq!(names(), 0);
        write("first", Ok(())).expect("exports");
        assert_eq!(std::fs::read_to_string(&target).expect("reads"), "first");
        assert!(write("half", Err("disk full".into())).is_err());
        assert_eq!(std::fs::read_to_string(&target).expect("reads"), "first");
        write("second", Ok(())).expect("exports");
        assert_eq!(std::fs::read_to_string(&target).expect("reads"), "second");
        assert_eq!(names(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn an_export_over_a_link_changes_the_file_it_points_at() {
        use std::os::unix::fs::PermissionsExt;
        let folder = tempfile::tempdir().expect("a folder");
        let file = folder.path().join("kept.md");
        std::fs::write(&file, "old").expect("writes");
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).expect("sets");
        let link = folder.path().join("link.md");
        std::os::unix::fs::symlink(&file, &link).expect("links");
        replace_file(&link, |out| {
            std::io::Write::write_all(out, b"new").map_err(|error| error.to_string())
        })
        .expect("exports");
        assert_eq!(std::fs::read_to_string(&file).expect("reads"), "new");
        assert!(link.is_symlink());
        let mode = std::fs::metadata(&file)
            .expect("there")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);

        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o400)).expect("sets");
        assert!(replace_file(&link, |_| Ok(())).is_err());
        assert_eq!(std::fs::read_to_string(&file).expect("reads"), "new");
    }

    #[test]
    fn an_export_may_have_the_longest_name_a_disk_allows() {
        let folder = tempfile::tempdir().expect("a folder");
        let target = folder.path().join("a".repeat(255));
        replace_file(&target, |_| Ok(())).expect("exports");
        assert!(target.is_file());
    }

    #[test]
    fn a_refused_archive_names_its_reason_and_a_disk_failure_stays_an_error() {
        let refused = |error: SessionImportError| import_refusal(&StorageError::from(error));
        let newer = SessionImportError::NewerVersion { found: 2, known: 1 };
        assert_eq!(refused(newer), Some("newer"));
        assert_eq!(refused(SessionImportError::TooLarge(1)), Some("too-large"));
        assert_eq!(
            refused(SessionImportError::TooManyEntries(1)),
            Some("too-large")
        );
        assert_eq!(
            refused(SessionImportError::UnsafeName("../x".into())),
            Some("invalid")
        );
        let disk = StorageError::Io(std::io::Error::other("disk full"));
        assert_eq!(import_refusal(&disk), None);
    }

    #[test]
    fn decodes_base64_and_byte_arrays() {
        assert_eq!(bytes_arg(Some(&json!("aGk="))), Some(b"hi".to_vec()));
        assert_eq!(bytes_arg(Some(&json!([104, 105]))), Some(b"hi".to_vec()));
        assert_eq!(
            bytes_arg(Some(&json!({"0": 104, "1": 105}))),
            Some(b"hi".to_vec())
        );
        assert_eq!(bytes_arg(Some(&json!({"0": 104, "2": 105}))), None);
        assert_eq!(bytes_arg(Some(&json!([300]))), None);
        assert_eq!(bytes_arg(None), None);
    }

    #[test]
    fn validates_svg_export_content() {
        assert!(check_svg("  <svg viewBox=\"0 0 1 1\"></svg>").is_ok());
        assert!(check_svg("<?xml version=\"1.0\"?><svg></svg>").is_ok());
        assert!(check_svg("<html><body></body></html>").is_err());
        assert!(check_svg("<svg><script>alert(1)</script></svg>").is_err());
        assert!(check_svg("<svg><foreignObject><div/></foreignObject></svg>").is_err());
    }

    #[test]
    fn picks_known_export_formats() {
        assert_eq!(export_format(Some("svg")), "svg");
        assert_eq!(export_format(Some("png")), "png");
        assert_eq!(export_format(Some("pdf")), "pdf");
        assert_eq!(export_format(Some("json")), "json");
        assert_eq!(export_format(Some("exe")), "md");
        assert_eq!(export_format(None), "md");
        assert_eq!(filter_label("png"), "PNG");
    }

    #[test]
    fn decodes_only_real_png_data() {
        let png = [PNG_MAGIC, b"rest".as_slice()].concat();
        let encoded = STANDARD.encode(&png);
        assert_eq!(
            decode_png(&format!("data:image/png;base64,{encoded}")),
            Ok(png)
        );
        assert!(decode_png(&STANDARD.encode(b"<svg></svg>")).is_err());
        assert!(decode_png("%%%").is_err());
    }

    #[test]
    fn strips_reserved_characters_from_names() {
        assert_eq!(safe_name("a/b:c*d?"), "a b c d");
        assert_eq!(safe_name("  Chat\u{0007} "), "Chat");
    }

    #[test]
    fn a_left_out_ending_is_added_once() {
        let dir = tempfile::tempdir().unwrap();
        let named = |name: &str| with_extension(dir.path().join(name), "md");
        assert_eq!(named("notes"), dir.path().join("notes.md"));
        assert_eq!(named("notes.MD"), dir.path().join("notes.MD"));
        // The dialog asked about this one, so it may be replaced.
        std::fs::write(dir.path().join("plan.md"), "old").unwrap();
        assert_eq!(named("plan.md"), dir.path().join("plan.md"));
    }

    #[test]
    fn a_file_the_dialog_did_not_ask_about_is_never_the_target() {
        let dir = tempfile::tempdir().unwrap();
        for ext in ["md", SESSION_EXT, "draggy-recipe"] {
            let other = dir.path().join(format!("notes.{ext}"));
            std::fs::write(other, "another file").unwrap();
            let picked = dir.path().join("notes");
            assert_eq!(with_extension(picked.clone(), ext), picked);
        }
    }

    #[test]
    fn extracts_text_from_unsupported_type_as_error() {
        let error = document_text("notes.txt", b"plain").unwrap_err();
        assert_eq!(error.to_string(), "Unsupported document type");
    }
}
