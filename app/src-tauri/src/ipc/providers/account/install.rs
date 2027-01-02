//! The disk and the network behind the Claude Code install. The core installer decides what to write; this carries it out.

use std::fs;
use std::io::{ErrorKind, Write};
use std::path::Path;
use std::sync::OnceLock;

use draggy_providers::http::{ByteStream, TransportError};
use draggy_providers::install_fs::{Download, FileView, InstallFs};
use sha2::{Digest, Sha256};

pub struct Disk;

impl FileView for Disk {
    fn exists(&self, path: &str) -> bool {
        Path::new(path).exists()
    }

    fn list(&self, dir: &str) -> Option<Vec<String>> {
        let entries = fs::read_dir(dir).ok()?;
        Some(
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect(),
        )
    }
}

fn not_written(error: std::io::Error) -> String {
    match error.kind() {
        ErrorKind::StorageFull => "The disk is full.".to_owned(),
        _ => format!("The download could not be saved: {error}"),
    }
}

impl InstallFs for Disk {
    fn write_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        fs::write(path, bytes).map_err(not_written)
    }

    fn append_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), String> {
        let mut options = fs::OpenOptions::new();
        let file = options.create(true).append(true).open(path);
        file.and_then(|mut file| file.write_all(bytes))
            .map_err(not_written)
    }

    fn make_dir(&mut self, path: &str) {
        let _ = fs::create_dir_all(path);
    }

    fn remove_tree(&mut self, path: &str) {
        let _ = fs::remove_dir_all(path);
    }

    fn rename(&mut self, from: &str, to: &str) -> Result<(), String> {
        fs::rename(from, to).map_err(|error| error.to_string())
    }

    fn sha256(&self, path: &str) -> Option<String> {
        let bytes = fs::read(path).ok()?;
        Some(
            Sha256::digest(bytes)
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect(),
        )
    }

    /// Windows runs any file with an executable extension, so there is nothing to set.
    fn set_executable(&mut self, _path: &str) {}
}

/// Streams a body with the app's HTTP client. The installer runs on a blocking thread, so waiting here is fine.
pub struct Net;

fn client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        draggy_web::tls::platform_roots(reqwest::Client::builder())
            .build()
            .unwrap_or_default()
    })
}

/// A small text body, such as a release's version or manifest, or None on any failure. Runs on a blocking thread.
pub fn fetch_text(url: &str) -> Option<String> {
    let request = client()
        .get(url)
        .header(reqwest::header::USER_AGENT, "Draggy")
        .timeout(std::time::Duration::from_secs(20))
        .send();
    let response = tauri::async_runtime::block_on(request).ok()?;
    if !response.status().is_success() {
        return None;
    }
    tauri::async_runtime::block_on(response.text()).ok()
}

fn failed() -> TransportError {
    TransportError {
        message: "The download failed.".to_owned(),
        cause_message: None,
        code: None,
    }
}

impl Download for Net {
    fn open(&mut self, url: &str) -> Result<Box<dyn ByteStream>, TransportError> {
        let response =
            tauri::async_runtime::block_on(client().get(url).send()).map_err(|_| failed())?;
        if !response.status().is_success() {
            return Err(failed());
        }
        Ok(Box::new(Body {
            response: Some(response),
        }))
    }
}

struct Body {
    response: Option<reqwest::Response>,
}

impl ByteStream for Body {
    fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        let Some(response) = self.response.as_mut() else {
            return Ok(None);
        };
        match tauri::async_runtime::block_on(response.chunk()) {
            Ok(Some(bytes)) => Ok(Some(bytes.to_vec())),
            Ok(None) => {
                self.response = None;
                Ok(None)
            }
            Err(_) => Err(failed()),
        }
    }

    fn cancel(&mut self) {
        self.response = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_that_cannot_be_written_says_so() {
        let dir = tempfile::tempdir().expect("tempdir");
        let missing = dir.path().join("missing").join("claude");
        let missing = missing.to_string_lossy();
        assert!(Disk.write_file(&missing, b"x").is_err());
        assert!(Disk.append_file(&missing, b"x").is_err());
    }

    /// Linux has a device on which every write finds the disk full.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_full_disk_is_named() {
        let full = Err("The disk is full.".to_owned());
        assert_eq!(Disk.write_file("/dev/full", b"x"), full);
        assert_eq!(Disk.append_file("/dev/full", b"x"), full);
    }
}
