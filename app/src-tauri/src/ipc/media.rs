//! Pictures, videos and sounds the page plays from disk, and saving a copy of one. The page is given an address that
//! says nothing about the file; what lies behind it is looked up again for every piece that is read.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::UNIX_EPOCH;

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use draggy_tools::files::{MediaFile, media_mime};
use serde_json::{Value, json};
use tauri::{AppHandle, Manager};

use super::documents::{pick_save_path, safe_name, with_extension};
use super::files::media_file;
use super::storage::blocking;
use super::{IpcError, Registry};
use crate::AppState;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "media:open" => open);
    register!(registry, "media:save" => save);
}

/// A file as the page named it. Without a workspace it is one of the created files.
#[derive(Clone, PartialEq, Eq)]
struct Asked {
    workspace: Option<String>,
    path: String,
}

impl Asked {
    fn of(request: &Value) -> Option<Self> {
        Some(Self {
            workspace: request["workspaceId"].as_str().map(str::to_owned),
            path: request["path"].as_str()?.to_owned(),
        })
    }

    fn find(&self) -> Result<MediaFile, String> {
        media_file(self.workspace.as_deref(), &self.path)
    }
}

/// The files the page opened, each under its random name. A file asked for twice keeps its name.
static OPENED: Mutex<Vec<(String, Asked)>> = Mutex::new(Vec::new());

fn name_for(asked: Asked) -> Result<String, String> {
    let mut opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((name, _)) = opened.iter().find(|(_, known)| *known == asked) {
        return Ok(name.clone());
    }
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
    let name: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    opened.push((name.clone(), asked));
    Ok(name)
}

/// The file behind an address, if the page was given it and the path rules still allow it.
pub(crate) fn opened(name: &str) -> Option<MediaFile> {
    let asked = {
        let opened = OPENED.lock().unwrap_or_else(PoisonError::into_inner);
        opened.iter().find(|(known, _)| known == name)?.1.clone()
    };
    asked.find().ok()
}

/// The file behind a whole address, as `address_of` wrote it.
pub(crate) fn at_address(address: &str) -> Option<MediaFile> {
    opened(address.strip_prefix("media/")?.split('?').next()?)
}

/// Where the page finds a file. A file that is written anew gets another address, or the page would go on showing the
/// picture it has.
fn address_of(name: &str, file: &MediaFile) -> String {
    let changed = fs::metadata(&file.path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|at| at.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |age| age.as_nanos());
    format!("media/{name}?{changed}")
}

fn refusal(error: impl ToString) -> Value {
    json!({ "success": false, "error": error.to_string() })
}

async fn open(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let asked = args.first().and_then(Asked::of);
    blocking(move || {
        let Some(asked) = asked else {
            return refusal("No file was named.");
        };
        match asked.find().and_then(|file| Ok((name_for(asked)?, file))) {
            Ok((name, file)) => json!({
                "success": true,
                "address": address_of(&name, &file),
                "path": file.path.to_string_lossy(),
                "bytes": file.bytes,
            }),
            Err(error) => refusal(error),
        }
    })
    .await
}

/// Where the copy comes from: a file, or the bytes of a picture that lies in a message.
enum Original {
    File(PathBuf),
    Bytes(Vec<u8>),
}

fn original(app: &AppHandle, source: &Value) -> Result<Original, String> {
    if let Some(data) = source["data"].as_str() {
        let bytes = STANDARD.decode(data).map_err(|error| error.to_string())?;
        return Ok(Original::Bytes(bytes));
    }
    if let Some(hash) = source["hash"].as_str() {
        let storage = app.state::<AppState>().storage.handle();
        let path = storage.and_then(|storage| storage.video_path(hash).ok().flatten());
        return path
            .map(Original::File)
            .ok_or_else(|| "The video is no longer there.".to_owned());
    }
    let asked = Asked::of(source).ok_or_else(|| "No file was named.".to_owned())?;
    Ok(Original::File(asked.find()?.path))
}

/// Asks where to, then writes a copy there. The original is found before the question, so a refusal comes at once.
async fn save(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let request = args.into_iter().next().unwrap_or_default();
    let name = safe_name(request["name"].as_str().unwrap_or_default());
    let Some(ext) = media_mime(Path::new(&name))
        .and_then(|_| Path::new(&name).extension())
        .map(|ext| ext.to_string_lossy().to_lowercase())
    else {
        return Ok(refusal("That is not a picture, a video or a sound."));
    };
    let from = app.clone();
    let found = match blocking(move || original(&from, &request["source"])).await? {
        Ok(found) => found,
        Err(error) => return Ok(refusal(error)),
    };
    let Some(picked) = pick_save_path(&app, &name, &ext.to_uppercase(), &ext).await else {
        return Ok(json!({ "success": true, "saved": false }));
    };
    let target = with_free_ending(picked, &ext);
    Ok(match blocking(move || write_copy(&found, &target)).await? {
        Ok(()) => json!({ "success": true, "saved": true }),
        Err(error) => refusal(error),
    })
}

/// Adds a left out ending, unless that names another file: the dialog only asked about replacing the one picked.
fn with_free_ending(picked: PathBuf, ext: &str) -> PathBuf {
    let named = with_extension(picked.clone(), ext);
    if named.exists() { picked } else { named }
}

fn write_copy(original: &Original, target: &Path) -> std::io::Result<()> {
    match original {
        Original::Bytes(bytes) => fs::write(target, bytes),
        Original::File(path) => {
            // Copied onto itself, a file would be emptied first.
            if fs::canonicalize(target)
                .is_ok_and(|same| fs::canonicalize(path).is_ok_and(|own| own == same))
            {
                return Ok(());
            }
            fs::copy(path, target).map(|_| ())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(workspace: Option<&str>, path: &str) -> Asked {
        Asked {
            workspace: workspace.map(str::to_owned),
            path: path.to_owned(),
        }
    }

    #[test]
    fn a_file_keeps_its_address_and_an_address_tells_nothing_about_it() {
        let first = name_for(asked(Some("w"), "clips/take-off.mp4")).unwrap();
        assert_eq!(
            first,
            name_for(asked(Some("w"), "clips/take-off.mp4")).unwrap()
        );
        assert_ne!(first, name_for(asked(None, "clips/take-off.mp4")).unwrap());
        assert!(first.len() == 32 && first.bytes().all(|byte| byte.is_ascii_hexdigit()));
    }

    #[test]
    fn a_file_written_anew_gets_another_address() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("chart.png");
        fs::write(&path, "first").unwrap();
        let file = MediaFile::at(path.clone()).unwrap();
        let first = address_of("a", &file);
        assert_eq!(first, address_of("a", &file));
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(5);
        // Windows changes the time only through a handle that may write.
        let writable = fs::OpenOptions::new().write(true).open(&path).unwrap();
        writable.set_modified(later).unwrap();
        assert_ne!(first, address_of("a", &file));
        assert!(first.starts_with("media/a?"));
    }

    #[test]
    fn an_address_nobody_was_given_opens_nothing() {
        assert!(opened("00000000000000000000000000000000").is_none());
        assert!(opened("clips/take-off.mp4").is_none());
    }

    #[test]
    fn a_left_out_ending_is_added_but_never_replaces_another_file() {
        let dir = tempfile::tempdir().unwrap();
        let (bare, whole) = (dir.path().join("clip"), dir.path().join("clip.mp4"));
        assert_eq!(with_free_ending(bare.clone(), "mp4"), whole);
        fs::write(&whole, "another video").unwrap();
        assert_eq!(with_free_ending(bare.clone(), "mp4"), bare);
        assert_eq!(with_free_ending(whole.clone(), "mp4"), whole);
    }

    #[test]
    fn saving_a_file_onto_itself_leaves_it_whole() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.mp4");
        fs::write(&path, "video").unwrap();
        write_copy(&Original::File(path.clone()), &path).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"video");

        let copy = dir.path().join("b.mp4");
        write_copy(&Original::File(path), &copy).unwrap();
        assert_eq!(fs::read(&copy).unwrap(), b"video");
    }
}
