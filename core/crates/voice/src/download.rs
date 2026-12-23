//! Fetches the pinned files. Each one is hashed as it arrives and takes its name only once its SHA-256 matches, so a
//! file under its real name is always the pinned one.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use draggy_models::download::{Body, Cancel, HttpClient, Reply, TransportError};
use serde::Serialize;
use sha2::{Digest, Sha256};
use url::Url;

use crate::manifest::{FILES, PinnedFile};

const HUB: &str = "https://huggingface.co/";
const MAX_REDIRECTS: usize = 5;
const TRIES: usize = 3;
const RETRY_DELAY: Duration = Duration::from_millis(1_500);
/// A connection that sends nothing for this long is given up.
const STALL_LIMIT: Duration = Duration::from_secs(60);
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
const PART_SUFFIX: &str = ".part";
const HASH_CHUNK: usize = 1024 * 1024;

/// How far the whole download is; `file` is the one arriving now.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Progress {
    pub file: String,
    pub loaded: u64,
    pub total: u64,
    pub percent: f64,
    pub files_done: usize,
    pub files_total: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum DownloadError {
    #[error("The download was cancelled.")]
    Cancelled,
    #[error("Voice files only come from Hugging Face.")]
    Refused,
    #[error("The server returned HTTP {0}.")]
    Status(u16),
    #[error("{0}")]
    Network(String),
    #[error("{0} is not the pinned file.")]
    Mismatch(&'static str),
    #[error("{0}")]
    Io(#[from] io::Error),
}

impl DownloadError {
    /// The failure by name, for the log.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::Cancelled => "cancelled",
            Self::Refused => "refused",
            Self::Status(_) => "http-status",
            Self::Network(_) => "network",
            Self::Mismatch(_) => "mismatch",
            Self::Io(_) => "io",
        }
    }

    fn is_passing(&self) -> bool {
        match self {
            Self::Network(_) => true,
            Self::Status(status) => *status == 429 || *status >= 500,
            _ => false,
        }
    }
}

/// Bytes known to be right so far, and what the app was last told.
struct Tally<'a> {
    total: u64,
    done: u64,
    files_done: usize,
    files_total: usize,
    told: Option<Instant>,
    on_progress: &'a (dyn Fn(Progress) + Send + Sync),
}

impl Tally<'_> {
    fn tell(&mut self, file: &PinnedFile, received: u64, now: bool) {
        if !now
            && self
                .told
                .is_some_and(|told| told.elapsed() < PROGRESS_EVERY)
        {
            return;
        }
        self.told = Some(Instant::now());
        let loaded = self.done + received;
        (self.on_progress)(Progress {
            file: file.path.to_owned(),
            loaded,
            total: self.total,
            percent: loaded as f64 * 100.0 / self.total.max(1) as f64,
            files_done: self.files_done,
            files_total: self.files_total,
        });
    }
}

/// Fetches every pinned file that is missing or wrong under `root`.
pub async fn download_all<C: HttpClient>(
    client: &C,
    root: &Path,
    cancel: &Cancel,
    on_progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<(), DownloadError> {
    download_files(client, &FILES, root, cancel, on_progress).await
}

async fn download_files<C: HttpClient>(
    client: &C,
    files: &'static [PinnedFile],
    root: &Path,
    cancel: &Cancel,
    on_progress: &(dyn Fn(Progress) + Send + Sync),
) -> Result<(), DownloadError> {
    let mut tally = Tally {
        total: files.iter().map(|file| file.bytes).sum(),
        done: 0,
        files_done: 0,
        files_total: files.len(),
        told: None,
        on_progress,
    };
    for file in files {
        if cancel.is_cancelled() {
            return Err(DownloadError::Cancelled);
        }
        if !is_verified(file, root).await? {
            fetch_with_retries(client, file, root, cancel, &mut tally).await?;
        }
        tally.done += file.bytes;
        tally.files_done += 1;
        tally.tell(file, 0, true);
    }
    Ok(())
}

/// Whether the file is there already and hashes to its pin.
async fn is_verified(file: &'static PinnedFile, root: &Path) -> Result<bool, DownloadError> {
    if !file.is_present(root) {
        return Ok(false);
    }
    let path = file.local(root);
    let digest = tokio::task::spawn_blocking(move || hash_file(&path))
        .await
        .map_err(io::Error::other)??;
    Ok(digest == file.sha256)
}

fn hash_file(path: &Path) -> io::Result<String> {
    let mut source = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut chunk = vec![0; HASH_CHUNK];
    loop {
        let read = source.read(&mut chunk)?;
        if read == 0 {
            return Ok(hex(hasher));
        }
        hasher.update(&chunk[..read]);
    }
}

fn hex(hasher: Sha256) -> String {
    hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

async fn fetch_with_retries<C: HttpClient>(
    client: &C,
    file: &PinnedFile,
    root: &Path,
    cancel: &Cancel,
    tally: &mut Tally<'_>,
) -> Result<(), DownloadError> {
    let mut tried = 0;
    loop {
        tried += 1;
        match fetch(client, file, root, cancel, tally).await {
            Err(error) if error.is_passing() && tried < TRIES => {
                tokio::select! {
                    () = tokio::time::sleep(RETRY_DELAY) => {}
                    () = cancel.cancelled() => return Err(DownloadError::Cancelled),
                }
            }
            result => return result,
        }
    }
}

/// The partial file, removed again unless the download got as far as its real name.
struct PartFile(PathBuf);

impl Drop for PartFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

async fn fetch<C: HttpClient>(
    client: &C,
    file: &PinnedFile,
    root: &Path,
    cancel: &Cancel,
    tally: &mut Tally<'_>,
) -> Result<(), DownloadError> {
    let target = file.local(root);
    if let Some(folder) = target.parent() {
        fs::create_dir_all(folder)?;
    }
    let mut part_name = target.clone().into_os_string();
    part_name.push(PART_SUFFIX);
    let part = PartFile(part_name.into());

    let mut reply = open(client, file.url(), cancel).await?;
    let mut sink = File::create(&part.0)?;
    let mut hasher = Sha256::new();
    let mut received = 0;
    loop {
        let chunk = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(DownloadError::Cancelled),
            chunk = reply.body.next_chunk() => chunk.map_err(network)?,
        };
        let Some(chunk) = chunk else { break };
        received += chunk.len() as u64;
        if received > file.bytes {
            return Err(DownloadError::Mismatch(file.path));
        }
        hasher.update(&chunk);
        sink.write_all(&chunk)?;
        tally.tell(file, received, false);
    }
    if received < file.bytes {
        return Err(DownloadError::Network(
            "The connection closed before the download finished.".to_owned(),
        ));
    }
    if hex(hasher) != file.sha256 {
        return Err(DownloadError::Mismatch(file.path));
    }
    // On disk before it gets its name: later checks look at the size only.
    sink.sync_all()?;
    drop(sink);
    fs::rename(&part.0, &target)?;
    Ok(())
}

/// Asks the hub for a file and follows its redirects, each checked before it is asked.
async fn open<C: HttpClient>(
    client: &C,
    url: String,
    cancel: &Cancel,
) -> Result<Reply<C::Body>, DownloadError> {
    if !url.starts_with(HUB) {
        return Err(DownloadError::Refused);
    }
    let mut url = Url::parse(&url).map_err(|_| DownloadError::Refused)?;
    for _ in 0..=MAX_REDIRECTS {
        let reply = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(DownloadError::Cancelled),
            reply = client.get(url.as_str(), &[], Some(STALL_LIMIT)) => reply.map_err(network)?,
        };
        match reply.status {
            200 => return Ok(reply),
            300..=399 => {
                let next = reply
                    .header("location")
                    .and_then(|location| url.join(location).ok());
                url = next.filter(serves_the_hub).ok_or(DownloadError::Refused)?;
            }
            status => return Err(DownloadError::Status(status)),
        }
    }
    Err(DownloadError::Network("Too many redirects.".to_owned()))
}

/// The hub sends large files from its own storage hosts.
fn serves_the_hub(url: &Url) -> bool {
    url.scheme() == "https"
        && url.port().is_none()
        && url.host_str().is_some_and(|host| {
            host == "huggingface.co"
                || host.ends_with(".huggingface.co")
                || host.ends_with(".hf.co")
        })
}

fn network(error: TransportError) -> DownloadError {
    DownloadError::Network(if error.timed_out {
        "The download stalled.".to_owned()
    } else {
        error.message
    })
}

#[cfg(test)]
#[path = "download_tests.rs"]
mod tests;
