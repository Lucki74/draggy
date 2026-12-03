//! Hugging Face organization avatars, the icon of a local model no family keyword names. Each organization is asked
//! once: the picture stays on disk in the data folder, and a marker that it has none for 30 days.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine as _;
use draggy_models::huggingface::{Avatar, image_kind, is_org_name};

const FOLDER: &str = "hf-avatars";
const NONE: &str = "none";
/// An organization may add a picture later, so "none" is asked again after this.
const NONE_KEPT: Duration = Duration::from_secs(30 * 24 * 60 * 60);

/// The cached avatar as a data URL; with `fetch`, a miss asks the hub once. None when there is no picture to show.
pub async fn avatar(data_dir: &Path, org: &str, fetch: bool) -> Option<String> {
    if !is_org_name(org) {
        return None;
    }
    let folder = data_dir.join(FOLDER);
    let key = org.to_ascii_lowercase();
    if let Some(cached) = cached(&folder, &key) {
        return cached;
    }
    if !fetch {
        return None;
    }
    let hub = super::hub::hub().ok()?;
    let (bytes, kind) = match hub.org_avatar(org).await {
        Avatar::Image { bytes, kind } => (bytes, kind),
        Avatar::Missing => {
            let _ = fs::create_dir_all(&folder).and_then(|()| fs::write(marker(&folder, &key), []));
            return None;
        }
        Avatar::Unknown => return None,
    };
    let _ = fs::create_dir_all(&folder).and_then(|()| fs::write(file(&folder, &key), &bytes));
    Some(data_url(kind, &bytes))
}

/// Some(answer) when the organization was asked before: its picture, or None for the marker.
fn cached(folder: &Path, key: &str) -> Option<Option<String>> {
    let marked = fs::metadata(marker(folder, key)).and_then(|meta| meta.modified());
    if marked.is_ok_and(|at| at.elapsed().is_ok_and(|age| age < NONE_KEPT)) {
        return Some(None);
    }
    let bytes = fs::read(file(folder, key)).ok()?;
    image_kind(&bytes).map(|kind| Some(data_url(kind, &bytes)))
}

fn file(folder: &Path, key: &str) -> PathBuf {
    folder.join(format!("{key}.img"))
}

fn marker(folder: &Path, key: &str) -> PathBuf {
    folder.join(format!("{key}.{NONE}"))
}

fn data_url(kind: &str, bytes: &[u8]) -> String {
    let body = base64::engine::general_purpose::STANDARD.encode(bytes);
    format!("data:image/{kind};base64,{body}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_or_a_marker_on_disk_answers_without_asking_the_hub() {
        let dir = tempfile::tempdir().expect("temp dir");
        let folder = dir.path().join(FOLDER);
        fs::create_dir_all(&folder).expect("folder");
        fs::write(file(&folder, "qwen"), b"\x89PNG\r\n\x1a\nrest").expect("picture");
        fs::write(marker(&folder, "google"), []).expect("marker");
        let run = |org: &str| tauri::async_runtime::block_on(avatar(dir.path(), org, false));
        assert!(run("Qwen").is_some_and(|url| url.starts_with("data:image/png;base64,")));
        assert_eq!(run("google"), None);
        assert_eq!(run("unsloth"), None, "not cached and not allowed to ask");
        assert_eq!(run("../secrets"), None);

        let old = std::time::SystemTime::now() - NONE_KEPT - Duration::from_secs(60);
        fs::File::options()
            .write(true)
            .open(marker(&folder, "google"))
            .and_then(|marker| marker.set_modified(old))
            .expect("aged marker");
        assert_eq!(
            cached(&folder, "google"),
            None,
            "an old marker is asked again"
        );
    }
}
