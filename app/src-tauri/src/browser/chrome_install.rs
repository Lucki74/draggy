//! Downloads and unpacks the pinned Chrome for Testing for the agent's browser, after the user agreed in
//! Settings. Nothing is unpacked until the whole archive matches the pinned size and SHA-256.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use draggy_tools::spawn::CancelToken;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::chrome_pin::{self, PinnedArtifact};
use super::chrome_sandbox::{self, Blocked};

const BROWSER_DIR: &str = "browser";
const INSTALL_DIR: &str = "chrome-for-testing";
const PROFILE_DIR: &str = "agent-profile";
const STAGING_DIR: &str = ".staging";
const MARKER: &str = ".draggy-pin.json";
const ARCHIVE: &str = "archive.zip";
const UNPACKED: &str = "unpacked";

const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const CHUNK_TIMEOUT: Duration = Duration::from_secs(60);
const PROGRESS_EVERY: Duration = Duration::from_millis(100);
const MAX_REDIRECTS: usize = 5;
/// The pinned archives hold a few hundred entries and under half a gigabyte; these bound a hostile one.
const MAX_ENTRIES: usize = 12_000;
const MAX_UNCOMPRESSED_BYTES: u64 = 1_500_000_000;
#[cfg(unix)]
const MAX_LINK_TARGET: u64 = 4096;

/// What the agent's browser runs on here, as Settings and the tool list read it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", rename_all = "lowercase")]
pub enum DriverStatus {
    Ready {
        engine: &'static str,
        version: Option<String>,
    },
    Missing(Setup),
    Installing(Setup),
    Unavailable(Unavailable),
}

/// Why the agent cannot browse on this computer, so the app offers no download.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "reason", rename_all = "lowercase")]
pub enum Unavailable {
    /// No Chrome for Testing build for this computer, such as an Intel Mac.
    Arch,
    /// Chrome's sandbox cannot start here: the probe says so before the download, or the agent's launch after it.
    Sandbox { cause: Blocked, installed: bool },
}

/// What setting up Chrome for Testing costs and where it goes, as the setup card states it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setup {
    pub version: String,
    pub bytes: u64,
    pub disk_bytes: u64,
    pub platform: String,
    pub sha256: String,
    pub folder: PathBuf,
}

impl DriverStatus {
    /// Missing or installing: a build exists for this computer and the agent cannot browse yet.
    pub fn awaits_setup(&self) -> bool {
        matches!(self, Self::Missing(_) | Self::Installing(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Download,
    Extract,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Progress {
    pub phase: Phase,
    pub received: u64,
    pub total: u64,
}

pub type OnProgress = Arc<dyn Fn(Progress) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InstallError {
    AlreadyInstalling,
    Unsupported,
    Offline(String),
    Cancelled,
    Http(u16),
    ChecksumMismatch,
    Failed(String),
}

impl InstallError {
    /// The code the renderer words the failure by.
    pub fn code(&self) -> &'static str {
        match self {
            Self::AlreadyInstalling => "busy",
            Self::Offline(_) => "offline",
            Self::Cancelled => "cancelled",
            Self::Http(_) => "http",
            Self::ChecksumMismatch => "checksum",
            Self::Unsupported | Self::Failed(_) => "failed",
        }
    }

    pub fn detail(&self) -> Option<String> {
        match self {
            Self::Offline(detail) | Self::Failed(detail) => Some(detail.clone()),
            Self::Http(status) => Some(format!("the server answered {status}")),
            _ => None,
        }
    }
}

impl From<io::Error> for InstallError {
    fn from(error: io::Error) -> Self {
        Self::Failed(error.to_string())
    }
}

/// Written next to the unpacked browser; a folder without a matching one is never run.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
struct Marker {
    version: String,
    platform: String,
    sha256: String,
}

pub fn install_root(data_dir: &Path) -> PathBuf {
    data_dir.join(BROWSER_DIR).join(INSTALL_DIR)
}

/// The agent's own Chrome profile, apart from anything the user browses.
pub fn profile_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(BROWSER_DIR).join(PROFILE_DIR)
}

fn current_pin() -> Option<PinnedArtifact> {
    chrome_pin::current_platform_key().and_then(chrome_pin::pinned_for)
}

/// The browser to launch: the pinned build, unpacked whole, with its marker. `None` before setup.
pub fn installed_binary(data_dir: &Path) -> Option<PathBuf> {
    installed_for(&install_root(data_dir), &current_pin()?)
}

fn installed_for(root: &Path, pin: &PinnedArtifact) -> Option<PathBuf> {
    let folder = root.join(&pin.version);
    let marker: Marker = serde_json::from_slice(&fs::read(folder.join(MARKER)).ok()?).ok()?;
    let expected = Marker {
        version: pin.version.clone(),
        platform: pin.platform.clone(),
        sha256: pin.sha256.clone(),
    };
    let binary = folder.join(&pin.binary);
    let regular = fs::symlink_metadata(&binary).is_ok_and(|meta| meta.is_file());
    (marker == expected && regular).then_some(binary)
}

/// Removes what an install stopped by a crash or a quit left behind.
pub fn sweep_staging(data_dir: &Path) {
    let _ = fs::remove_dir_all(install_root(data_dir).join(STAGING_DIR));
}

fn lock<T>(slot: &Mutex<T>) -> MutexGuard<'_, T> {
    slot.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One install at a time; its token lets Settings cancel it.
#[derive(Default)]
pub struct ChromeInstaller {
    in_flight: Mutex<Option<CancelToken>>,
    probed: Mutex<Probed>,
    probing: tokio::sync::Mutex<()>,
    /// Set when the installed Chrome quit because its sandbox could not start. A passing probe or a removal clears it.
    failed_at_launch: Mutex<Option<Blocked>>,
}

/// The sandbox probe's last answer while Chrome for Testing is not installed, and how many probes have finished.
#[derive(Default)]
struct Probed {
    runs: u64,
    blocked: Option<Blocked>,
}

/// Clears the in-flight slot however the install ends.
struct Flight<'a>(&'a Mutex<Option<CancelToken>>);

impl Drop for Flight<'_> {
    fn drop(&mut self) {
        lock(self.0).take();
    }
}

impl ChromeInstaller {
    pub fn status(&self, data_dir: &Path) -> DriverStatus {
        if cfg!(windows) {
            return DriverStatus::Ready {
                engine: "webview2",
                version: None,
            };
        }
        let Some(pin) = current_pin() else {
            return DriverStatus::Unavailable(Unavailable::Arch);
        };
        let root = install_root(data_dir);
        let installing = self.installing();
        if !installing && installed_for(&root, &pin).is_some() {
            return match *lock(&self.failed_at_launch) {
                Some(cause) => DriverStatus::Unavailable(Unavailable::Sandbox {
                    cause,
                    installed: true,
                }),
                None => DriverStatus::Ready {
                    engine: "chrome-for-testing",
                    version: Some(pin.version),
                },
            };
        }
        if let Some(cause) = lock(&self.probed).blocked.filter(|_| !installing) {
            return DriverStatus::Unavailable(Unavailable::Sandbox {
                cause,
                installed: false,
            });
        }
        let setup = Setup {
            version: pin.version,
            bytes: pin.size,
            disk_bytes: pin.unpacked_size,
            platform: pin.platform,
            sha256: pin.sha256,
            folder: root,
        };
        if installing {
            DriverStatus::Installing(setup)
        } else {
            DriverStatus::Missing(setup)
        }
    }

    pub fn installing(&self) -> bool {
        lock(&self.in_flight).is_some()
    }

    /// The status, after probing the sandbox again while the download would be offered or the browser is refused, so
    /// a system fixed since the last read shows without a restart. An installed Chrome is never started to check it.
    pub async fn checked_status(&self, data_dir: &Path) -> DriverStatus {
        self.checked_status_with(data_dir, chrome_sandbox::check)
            .await
    }

    async fn checked_status_with<F: Future<Output = Option<Blocked>>>(
        &self,
        data_dir: &Path,
        probe: impl FnOnce() -> F,
    ) -> DriverStatus {
        let status = self.status(data_dir);
        if !matches!(
            status,
            DriverStatus::Missing(_) | DriverStatus::Unavailable(Unavailable::Sandbox { .. })
        ) {
            return status;
        }
        // One probe at a time. Readers that waited for one take its answer instead of starting their own.
        let seen = lock(&self.probed).runs;
        let _one = self.probing.lock().await;
        if lock(&self.probed).runs == seen {
            let blocked = probe().await;
            // A pass lets the next agent step launch the installed Chrome again; a disagreeing Chrome costs one step.
            if blocked.is_none() {
                lock(&self.failed_at_launch).take();
            }
            *lock(&self.probed) = Probed {
                runs: seen + 1,
                blocked,
            };
        }
        self.status(data_dir)
    }

    #[cfg(test)]
    pub(crate) fn probes_run(&self) -> u64 {
        lock(&self.probed).runs
    }

    /// The installed Chrome just quit because its sandbox could not start: the browser is off until a probe passes.
    pub fn sandbox_failed_at_launch(&self) {
        *lock(&self.failed_at_launch) = Some(chrome_sandbox::Settings::read().cause());
    }

    /// Stops the running install. False when none runs.
    pub fn cancel(&self) -> bool {
        lock(&self.in_flight)
            .as_ref()
            .map(CancelToken::cancel)
            .is_some()
    }

    pub async fn install(
        &self,
        data_dir: &Path,
        on_progress: OnProgress,
    ) -> Result<PathBuf, InstallError> {
        let pin = current_pin().ok_or(InstallError::Unsupported)?;
        self.install_pin(&install_root(data_dir), &pin, on_progress)
            .await
    }

    async fn install_pin(
        &self,
        root: &Path,
        pin: &PinnedArtifact,
        on_progress: OnProgress,
    ) -> Result<PathBuf, InstallError> {
        let token = {
            let mut slot = lock(&self.in_flight);
            if slot.is_some() {
                return Err(InstallError::AlreadyInstalling);
            }
            let token = CancelToken::new();
            *slot = Some(token.clone());
            token
        };
        let _flight = Flight(&self.in_flight);
        if let Some(binary) = installed_for(root, pin) {
            return Ok(binary);
        }
        let staging = Staging::create(root, &pin.version)?;
        let archive = staging.path.join(ARCHIVE);
        let client = download_client()?;
        fetch(
            &client,
            &pin.url,
            pin.size,
            &pin.sha256,
            &archive,
            &token,
            &on_progress,
        )
        .await?;
        let unpacked = staging.path.join(UNPACKED);
        {
            let (archive, unpacked, token) = (archive.clone(), unpacked.clone(), token.clone());
            let on_progress = on_progress.clone();
            tokio::task::spawn_blocking(move || extract(&archive, &unpacked, &token, &on_progress))
                .await
                .map_err(|error| InstallError::Failed(error.to_string()))??;
        }
        let _ = fs::remove_file(&archive);
        let inner = unpacked.join(&pin.binary);
        if !fs::symlink_metadata(&inner).is_ok_and(|meta| meta.is_file()) {
            return Err(InstallError::Failed(
                "the archive has no browser in it".to_owned(),
            ));
        }
        let marker = Marker {
            version: pin.version.clone(),
            platform: pin.platform.clone(),
            sha256: pin.sha256.clone(),
        };
        fs::write(
            unpacked.join(MARKER),
            serde_json::to_vec(&marker).map_err(|error| InstallError::Failed(error.to_string()))?,
        )?;
        if token.is_cancelled() {
            return Err(InstallError::Cancelled);
        }
        swap_in(root, &pin.version, &unpacked, &staging.path)?;
        drop(staging);
        prune(root, &pin.version);
        installed_for(root, pin)
            .ok_or_else(|| InstallError::Failed("the browser did not land in place".to_owned()))
    }

    /// Deletes the browser and the agent's profile. Refused while an install runs.
    pub fn remove(&self, data_dir: &Path) -> Result<(), String> {
        if self.installing() {
            return Err("an install is running".to_owned());
        }
        for folder in [install_root(data_dir), profile_dir(data_dir)] {
            match fs::remove_dir_all(&folder) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        lock(&self.failed_at_launch).take();
        Ok(())
    }
}

/// `<root>/.staging/<version>-<random>`, deleted with whatever is still in it when dropped.
struct Staging {
    path: PathBuf,
}

impl Staging {
    fn create(root: &Path, version: &str) -> Result<Self, InstallError> {
        let mut noise = [0u8; 8];
        getrandom::fill(&mut noise).map_err(|error| InstallError::Failed(error.to_string()))?;
        let suffix: String = noise.iter().map(|byte| format!("{byte:02x}")).collect();
        let path = root.join(STAGING_DIR).join(format!("{version}-{suffix}"));
        fs::create_dir_all(&path)?;
        Ok(Self { path })
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn download_client() -> Result<reqwest::Client, InstallError> {
    let policy = reqwest::redirect::Policy::custom(|attempt| {
        if attempt.previous().len() >= MAX_REDIRECTS {
            attempt.error("too many redirects")
        } else if chrome_pin::allowed_url(attempt.url().as_str()) {
            attempt.follow()
        } else {
            attempt.error("a redirect left the Chrome for Testing bucket")
        }
    });
    draggy_web::tls::platform_roots(reqwest::Client::builder())
        .redirect(policy)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(CHUNK_TIMEOUT)
        .build()
        .map_err(|error| InstallError::Failed(error.to_string()))
}

fn transport(error: &reqwest::Error) -> InstallError {
    if error.is_connect() || error.is_timeout() {
        InstallError::Offline(error.to_string())
    } else if let Some(status) = error.status() {
        InstallError::Http(status.as_u16())
    } else {
        InstallError::Failed(error.to_string())
    }
}

/// Streams `url` to `dest`, hashing as it goes. More bytes than pinned, fewer, or another hash fail it.
async fn fetch(
    client: &reqwest::Client,
    url: &str,
    size: u64,
    sha256: &str,
    dest: &Path,
    token: &CancelToken,
    on_progress: &OnProgress,
) -> Result<(), InstallError> {
    let sent = tokio::select! {
        sent = client.get(url).send() => sent,
        () = token.cancelled() => return Err(InstallError::Cancelled),
    };
    let mut response = sent.map_err(|error| transport(&error))?;
    let status = response.status();
    if !status.is_success() {
        return Err(InstallError::Http(status.as_u16()));
    }
    let mut file = File::create(dest)?;
    let mut hasher = Sha256::new();
    let mut received: u64 = 0;
    let mut reported = Instant::now();
    loop {
        let next = tokio::select! {
            next = tokio::time::timeout(CHUNK_TIMEOUT, response.chunk()) => next,
            () = token.cancelled() => return Err(InstallError::Cancelled),
        };
        let chunk = match next {
            Ok(Ok(Some(chunk))) => chunk,
            Ok(Ok(None)) => break,
            Ok(Err(error)) => return Err(transport(&error)),
            Err(_) => return Err(InstallError::Offline("the download stalled".to_owned())),
        };
        received += chunk.len() as u64;
        if received > size {
            return Err(InstallError::ChecksumMismatch);
        }
        hasher.update(&chunk);
        file.write_all(&chunk)?;
        if reported.elapsed() >= PROGRESS_EVERY {
            reported = Instant::now();
            on_progress(Progress {
                phase: Phase::Download,
                received,
                total: size,
            });
        }
    }
    file.flush()?;
    on_progress(Progress {
        phase: Phase::Download,
        received,
        total: size,
    });
    let digest: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    if received != size || digest != sha256 {
        return Err(InstallError::ChecksumMismatch);
    }
    Ok(())
}

/// Unpacks a verified archive into `dest`, refusing any entry or link that would land outside it.
fn extract(
    archive: &Path,
    dest: &Path,
    token: &CancelToken,
    on_progress: &OnProgress,
) -> Result<(), InstallError> {
    let bad = |why: &str| InstallError::Failed(format!("the archive is not usable: {why}"));
    let mut zip = zip::ZipArchive::new(File::open(archive)?).map_err(|_| bad("unreadable"))?;
    let total = zip.len();
    if total > MAX_ENTRIES {
        return Err(bad("too many entries"));
    }
    fs::create_dir_all(dest)?;
    let mut written: u64 = 0;
    let mut reported = Instant::now();
    for index in 0..total {
        if token.is_cancelled() {
            return Err(InstallError::Cancelled);
        }
        let mut entry = zip.by_index(index).map_err(|_| bad("unreadable entry"))?;
        // The raw name is checked too, since the reader quietly turns `/a` into `a`.
        let raw_is_plain = entry
            .name()
            .is_ok_and(|name| is_plain_relative(Path::new(name.trim_end_matches('/'))));
        let relative = entry
            .enclosed_name()
            .filter(|path| raw_is_plain && is_plain_relative(path))
            .ok_or_else(|| bad("an entry points outside the folder"))?;
        let target = dest.join(&relative);
        if passes_through_link(dest, &relative) {
            return Err(bad("an entry goes through a link"));
        }
        if entry.is_dir() {
            fs::create_dir_all(&target)?;
            continue;
        }
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        #[cfg(unix)]
        if entry.is_symlink() {
            let link = read_link_target(&mut entry).ok_or_else(|| bad("a link is malformed"))?;
            if !link_stays_inside(&relative, &link) {
                return Err(bad("a link points outside the folder"));
            }
            std::os::unix::fs::symlink(&link, &target)?;
            continue;
        }
        let budget = MAX_UNCOMPRESSED_BYTES - written;
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&target)?;
        let copied = io::copy(&mut (&mut entry).take(budget + 1), &mut out)?;
        if copied > budget {
            return Err(bad("it unpacks too large"));
        }
        written += copied;
        #[cfg(unix)]
        if let Some(mode) = entry.unix_mode() {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&target, fs::Permissions::from_mode((mode & 0o777) | 0o600))?;
        }
        if reported.elapsed() >= PROGRESS_EVERY {
            reported = Instant::now();
            on_progress(Progress {
                phase: Phase::Extract,
                received: index as u64 + 1,
                total: total as u64,
            });
        }
    }
    on_progress(Progress {
        phase: Phase::Extract,
        received: total as u64,
        total: total as u64,
    });
    Ok(())
}

/// Plain folder and file names only: no `..`, root or drive.
fn is_plain_relative(path: &Path) -> bool {
    path.components().next().is_some()
        && path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// A folder above the entry that is already a link would carry the write somewhere else.
fn passes_through_link(dest: &Path, relative: &Path) -> bool {
    let mut current = dest.to_path_buf();
    let parts: Vec<_> = relative.components().collect();
    for part in &parts[..parts.len().saturating_sub(1)] {
        current.push(part);
        if fs::symlink_metadata(&current).is_ok_and(|meta| meta.file_type().is_symlink()) {
            return true;
        }
    }
    false
}

#[cfg(unix)]
fn read_link_target(entry: &mut impl Read) -> Option<String> {
    let mut raw = Vec::new();
    entry.take(MAX_LINK_TARGET + 1).read_to_end(&mut raw).ok()?;
    if raw.is_empty() || raw.len() as u64 > MAX_LINK_TARGET {
        return None;
    }
    String::from_utf8(raw).ok()
}

/// A relative link of `..` steps then names, resolved from its own folder, that ends inside the archive.
/// Names after a `..` could cross another link first, so that shape is refused.
#[cfg(any(unix, test))]
fn link_stays_inside(entry: &Path, link: &str) -> bool {
    let target = Path::new(link);
    let mut depth = entry.components().count().saturating_sub(1);
    let mut descending = false;
    for part in target.components() {
        match part {
            Component::ParentDir if !descending => {
                if depth == 0 {
                    return false;
                }
                depth -= 1;
            }
            Component::Normal(_) => descending = true,
            _ => return false,
        }
    }
    target.components().next().is_some()
}

/// Puts the unpacked folder at `<root>/<version>`, moving any broken copy aside first.
fn swap_in(root: &Path, version: &str, unpacked: &Path, staging: &Path) -> io::Result<()> {
    let live = root.join(version);
    if fs::symlink_metadata(&live).is_ok() {
        fs::rename(&live, staging.join("previous"))?;
    }
    fs::rename(unpacked, &live)
}

/// Deletes every other version and the staging folder.
fn prune(root: &Path, keep: &str) {
    let Ok(entries) = fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if entry.file_name() != keep {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
}

/// Puts the pinned build for this computer in place, as an install leaves it. False where there is no build.
#[cfg(test)]
pub(crate) fn fake_install(data_dir: &Path) -> bool {
    let Some(pin) = current_pin() else {
        return false;
    };
    let folder = install_root(data_dir).join(&pin.version);
    let binary = folder.join(&pin.binary);
    fs::create_dir_all(binary.parent().unwrap()).unwrap();
    fs::write(&binary, b"").unwrap();
    let marker = Marker {
        version: pin.version.clone(),
        platform: pin.platform.clone(),
        sha256: pin.sha256.clone(),
    };
    fs::write(folder.join(MARKER), serde_json::to_vec(&marker).unwrap()).unwrap();
    true
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;
    use std::pin::Pin;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use zip::ZipWriter;
    use zip::write::SimpleFileOptions;

    use super::*;

    #[cfg(unix)]
    type AddEntry = Box<dyn FnOnce(&mut ZipWriter<Cursor<Vec<u8>>>)>;

    fn hex(bytes: &[u8]) -> String {
        Sha256::digest(bytes)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    fn quiet() -> OnProgress {
        Arc::new(|_| {})
    }

    /// An archive shaped like the real one: a folder, an executable and, on Unix, a framework link.
    fn sample_zip(extra: impl FnOnce(&mut ZipWriter<Cursor<Vec<u8>>>)) -> Vec<u8> {
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        let options = SimpleFileOptions::default().unix_permissions(0o755);
        writer.add_directory("chrome-test/", options).unwrap();
        writer
            .start_file("chrome-test/Versions/1/chrome", options)
            .unwrap();
        writer.write_all(b"#!/bin/sh\n").unwrap();
        writer
            .add_symlink("chrome-test/Versions/Current", "1", options)
            .unwrap();
        extra(&mut writer);
        writer.finish().unwrap().into_inner()
    }

    fn pin_for(url: &str, bytes: &[u8]) -> PinnedArtifact {
        PinnedArtifact {
            version: "1.0.0".to_owned(),
            platform: "linux64".to_owned(),
            url: url.to_owned(),
            size: bytes.len() as u64,
            unpacked_size: 1,
            sha256: hex(bytes),
            binary: "chrome-test/Versions/1/chrome".to_owned(),
        }
    }

    /// Serves `body` once over plain http on loopback and returns its address.
    async fn serve(body: Vec<u8>) -> String {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", 0))
            .await
            .unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = [0u8; 2048];
            let _ = stream.read(&mut request).await;
            let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
            let _ = stream.write_all(head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
        });
        format!("http://127.0.0.1:{port}/chrome.zip")
    }

    async fn fetch_into(
        dir: &Path,
        body: Vec<u8>,
        size: u64,
        sha256: &str,
    ) -> Result<(), InstallError> {
        let url = serve(body).await;
        let client = reqwest::Client::new();
        let dest = dir.join("a.zip");
        fetch(
            &client,
            &url,
            size,
            sha256,
            &dest,
            &CancelToken::new(),
            &quiet(),
        )
        .await
    }

    #[tokio::test]
    async fn a_download_must_match_the_pinned_size_and_hash() {
        let dir = tempfile::tempdir().unwrap();
        let body = b"pinned bytes".to_vec();
        let good = hex(&body);
        assert_eq!(
            fetch_into(dir.path(), body.clone(), body.len() as u64, &good).await,
            Ok(())
        );
        assert_eq!(
            fetch_into(dir.path(), body.clone(), body.len() as u64, &hex(b"other")).await,
            Err(InstallError::ChecksumMismatch)
        );
        assert_eq!(
            fetch_into(dir.path(), body.clone(), body.len() as u64 - 1, &good).await,
            Err(InstallError::ChecksumMismatch),
            "more bytes than pinned stop the download"
        );
        assert_eq!(
            fetch_into(dir.path(), body.clone(), body.len() as u64 + 1, &good).await,
            Err(InstallError::ChecksumMismatch),
            "fewer bytes than pinned fail it"
        );
    }

    #[tokio::test]
    async fn a_refused_connection_reads_as_offline() {
        let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let dir = tempfile::tempdir().unwrap();
        let reply = fetch(
            &reqwest::Client::new(),
            &format!("http://127.0.0.1:{port}/a.zip"),
            1,
            &hex(b"x"),
            &dir.path().join("a.zip"),
            &CancelToken::new(),
            &quiet(),
        )
        .await;
        assert!(matches!(reply, Err(InstallError::Offline(_))), "{reply:?}");
    }

    #[tokio::test]
    async fn a_cancelled_download_stops() {
        let token = CancelToken::new();
        token.cancel();
        let dir = tempfile::tempdir().unwrap();
        let url = serve(b"x".to_vec()).await;
        let reply = fetch(
            &reqwest::Client::new(),
            &url,
            1,
            &hex(b"x"),
            &dir.path().join("a.zip"),
            &token,
            &quiet(),
        )
        .await;
        assert_eq!(reply, Err(InstallError::Cancelled));
    }

    #[test]
    fn a_sound_archive_unpacks_with_modes_and_links() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        fs::write(&archive, sample_zip(|_| {})).unwrap();
        let dest = dir.path().join("out");
        extract(&archive, &dest, &CancelToken::new(), &quiet()).unwrap();
        let binary = dest.join("chrome-test/Versions/1/chrome");
        assert_eq!(fs::read(&binary).unwrap(), b"#!/bin/sh\n");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&binary).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o755);
            let link = dest.join("chrome-test/Versions/Current");
            assert_eq!(fs::read_link(&link).unwrap(), Path::new("1"));
            assert!(link.join("chrome").is_file());
        }
    }

    #[test]
    fn entries_that_escape_the_folder_are_refused() {
        for name in [
            "../evil",
            "chrome-test/../../evil",
            "/tmp/evil",
            "chrome-test/../evil",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("a.zip");
            let options = SimpleFileOptions::default();
            fs::write(
                &archive,
                sample_zip(|writer| writer.start_file(name, options).unwrap()),
            )
            .unwrap();
            let reply = extract(
                &archive,
                &dir.path().join("out"),
                &CancelToken::new(),
                &quiet(),
            );
            assert!(
                matches!(reply, Err(InstallError::Failed(_))),
                "{name}: {reply:?}"
            );
            assert!(!dir.path().join("evil").exists());
        }
    }

    #[cfg(unix)]
    #[test]
    fn links_out_of_the_folder_or_through_a_link_are_refused() {
        let options = SimpleFileOptions::default();
        let cases: Vec<AddEntry> = vec![
            Box::new(move |writer| {
                writer
                    .add_symlink("chrome-test/out", "/etc", options)
                    .unwrap();
            }),
            Box::new(move |writer| {
                writer
                    .add_symlink("chrome-test/out", "../../etc", options)
                    .unwrap();
            }),
            Box::new(move |writer| {
                writer
                    .add_symlink("chrome-test/out", "Versions/../../..", options)
                    .unwrap();
            }),
            Box::new(move |writer| {
                writer
                    .start_file("chrome-test/Versions/Current/sneaky", options)
                    .unwrap();
            }),
        ];
        for add in cases {
            let dir = tempfile::tempdir().unwrap();
            let archive = dir.path().join("a.zip");
            fs::write(&archive, sample_zip(add)).unwrap();
            let reply = extract(
                &archive,
                &dir.path().join("out"),
                &CancelToken::new(),
                &quiet(),
            );
            assert!(matches!(reply, Err(InstallError::Failed(_))), "{reply:?}");
        }
    }

    #[test]
    fn link_targets_must_resolve_inside_from_their_own_folder() {
        let at = |entry: &str, link: &str| link_stays_inside(Path::new(entry), link);
        assert!(at("a/b/Current", "1"));
        assert!(at("a/b/Resources", "Versions/Current/Resources"));
        assert!(at("a/b/link", "../c"));
        assert!(at("a/b/link", "../../c"));
        assert!(!at("a/b/link", "../../../c"));
        assert!(!at("a/b/link", "/etc/passwd"));
        assert!(!at("a/b/link", "c/../d"));
        assert!(!at("a/b/link", "./c"));
        assert!(!at("a/b/link", ""));
    }

    #[test]
    fn a_cancelled_extract_stops_between_entries() {
        let dir = tempfile::tempdir().unwrap();
        let archive = dir.path().join("a.zip");
        fs::write(&archive, sample_zip(|_| {})).unwrap();
        let token = CancelToken::new();
        token.cancel();
        let reply = extract(&archive, &dir.path().join("out"), &token, &quiet());
        assert_eq!(reply, Err(InstallError::Cancelled));
    }

    #[tokio::test]
    async fn an_install_lands_the_verified_build_and_clears_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cft");
        fs::create_dir_all(root.join("0.9.0")).unwrap();
        fs::create_dir_all(root.join(STAGING_DIR).join("left-over")).unwrap();
        let bytes = sample_zip(|_| {});
        let pin = pin_for(&serve(bytes.clone()).await, &bytes);
        let seen = Arc::new(Mutex::new(Vec::new()));
        let record = seen.clone();
        let installer = ChromeInstaller::default();
        let binary = installer
            .install_pin(&root, &pin, Arc::new(move |step| lock(&record).push(step)))
            .await
            .unwrap();
        assert_eq!(binary, root.join("1.0.0/chrome-test/Versions/1/chrome"));
        assert_eq!(installed_for(&root, &pin), Some(binary));
        assert!(!root.join("0.9.0").exists());
        assert!(!root.join(STAGING_DIR).exists());
        assert!(!installer.installing());
        let steps = lock(&seen).clone();
        assert!(
            steps
                .iter()
                .any(|step| step.phase == Phase::Download && step.received == bytes.len() as u64)
        );
        assert!(steps.iter().any(|step| step.phase == Phase::Extract));
    }

    #[tokio::test]
    async fn a_tampered_archive_is_never_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("cft");
        let bytes = sample_zip(|_| {});
        let mut pin = pin_for(&serve(bytes.clone()).await, &bytes);
        pin.sha256 = hex(b"something else");
        let installer = ChromeInstaller::default();
        let reply = installer.install_pin(&root, &pin, quiet()).await;
        assert_eq!(reply, Err(InstallError::ChecksumMismatch));
        assert_eq!(installed_for(&root, &pin), None);
        assert!(!root.join("1.0.0").exists());
        assert!(
            fs::read_dir(root.join(STAGING_DIR))
                .map(|entries| entries.count() == 0)
                .unwrap_or(true)
        );
    }

    #[tokio::test]
    async fn a_second_install_waits_for_none_and_is_refused() {
        let installer = ChromeInstaller::default();
        *lock(&installer.in_flight) = Some(CancelToken::new());
        let dir = tempfile::tempdir().unwrap();
        let pin = pin_for("http://127.0.0.1:1/a.zip", b"x");
        let reply = installer.install_pin(dir.path(), &pin, quiet()).await;
        assert_eq!(reply, Err(InstallError::AlreadyInstalling));
        assert!(installer.cancel());
        assert!(installer.remove(dir.path()).is_err());
    }

    #[test]
    fn a_build_without_its_marker_or_binary_is_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let pin = pin_for("https://example.com/a.zip", b"x");
        let folder = dir.path().join("1.0.0");
        fs::create_dir_all(folder.join("chrome-test/Versions/1")).unwrap();
        fs::write(folder.join("chrome-test/Versions/1/chrome"), b"x").unwrap();
        assert_eq!(installed_for(dir.path(), &pin), None);
        let mut marker = Marker {
            version: pin.version.clone(),
            platform: pin.platform.clone(),
            sha256: hex(b"older"),
        };
        fs::write(folder.join(MARKER), serde_json::to_vec(&marker).unwrap()).unwrap();
        assert_eq!(installed_for(dir.path(), &pin), None);
        marker.sha256 = pin.sha256.clone();
        fs::write(folder.join(MARKER), serde_json::to_vec(&marker).unwrap()).unwrap();
        assert!(installed_for(dir.path(), &pin).is_some());
    }

    #[test]
    fn status_reads_the_platform_and_the_install() {
        let dir = tempfile::tempdir().unwrap();
        let installer = ChromeInstaller::default();
        let status = installer.status(dir.path());
        assert_eq!(
            status.awaits_setup(),
            !cfg!(windows) && chrome_pin::current_platform_key().is_some()
        );
        if cfg!(windows) {
            assert_eq!(
                status,
                DriverStatus::Ready {
                    engine: "webview2",
                    version: None
                }
            );
        } else if chrome_pin::current_platform_key().is_none() {
            assert_eq!(status, DriverStatus::Unavailable(Unavailable::Arch));
        } else {
            let DriverStatus::Missing(setup) = status else {
                panic!("{status:?}");
            };
            assert!(setup.disk_bytes > setup.bytes);
            assert_eq!(
                setup.folder,
                dir.path().join("browser").join("chrome-for-testing")
            );
            *lock(&installer.in_flight) = Some(CancelToken::new());
            assert_eq!(
                installer.status(dir.path()),
                DriverStatus::Installing(setup)
            );
            assert!(installer.status(dir.path()).awaits_setup());
        }
    }

    /// A probe that answers `blocked` after yielding once, so other reads can arrive while it runs, and counts its runs.
    fn counted<'a>(
        runs: &'a AtomicUsize,
        blocked: Option<Blocked>,
    ) -> impl FnOnce() -> Pin<Box<dyn Future<Output = Option<Blocked>> + Send + 'a>> + 'a {
        move || {
            Box::pin(async move {
                runs.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                blocked
            })
        }
    }

    fn blocked(installed: bool) -> DriverStatus {
        DriverStatus::Unavailable(Unavailable::Sandbox {
            cause: Blocked::AppArmor,
            installed,
        })
    }

    #[tokio::test]
    async fn without_chrome_each_read_probes_again() {
        if current_pin().is_none() || cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let installer = ChromeInstaller::default();
        let runs = AtomicUsize::new(0);

        let status = installer
            .checked_status_with(dir.path(), counted(&runs, Some(Blocked::AppArmor)))
            .await;
        assert_eq!(status, blocked(false));
        assert!(!status.awaits_setup());
        assert_eq!(installer.status(dir.path()), blocked(false));

        // The person fixed their system: the next read sees it without a restart.
        let status = installer
            .checked_status_with(dir.path(), counted(&runs, None))
            .await;
        assert!(matches!(status, DriverStatus::Missing(_)), "{status:?}");
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn a_burst_of_reads_starts_one_probe() {
        if current_pin().is_none() || cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let installer = ChromeInstaller::default();
        let runs = AtomicUsize::new(0);
        let read =
            || installer.checked_status_with(dir.path(), counted(&runs, Some(Blocked::AppArmor)));
        let (first, second, third) = tokio::join!(read(), read(), read());
        assert_eq!(
            [first, second, third],
            [blocked(false), blocked(false), blocked(false)]
        );
        assert_eq!(runs.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn an_installed_chrome_is_never_started_to_check_it() {
        if current_pin().is_none() || cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let installer = ChromeInstaller::default();
        let runs = AtomicUsize::new(0);
        installer
            .checked_status_with(dir.path(), counted(&runs, Some(Blocked::AppArmor)))
            .await;
        assert!(fake_install(dir.path()));

        let status = installer
            .checked_status_with(dir.path(), counted(&runs, Some(Blocked::AppArmor)))
            .await;
        assert!(matches!(status, DriverStatus::Ready { .. }), "{status:?}");
        assert_eq!(
            runs.load(Ordering::SeqCst),
            1,
            "only the read before the install probed"
        );
    }

    #[tokio::test]
    async fn a_launch_that_finds_no_sandbox_holds_until_a_probe_passes() {
        if cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let installer = ChromeInstaller::default();
        if !fake_install(dir.path()) {
            return;
        }
        installer.sandbox_failed_at_launch();
        let runs = AtomicUsize::new(0);

        let status = installer
            .checked_status_with(dir.path(), counted(&runs, Some(Blocked::AppArmor)))
            .await;
        assert!(
            matches!(
                status,
                DriverStatus::Unavailable(Unavailable::Sandbox {
                    installed: true,
                    ..
                })
            ),
            "{status:?}"
        );

        // The person fixed their system mid-run: the next read lets the agent launch Chrome again.
        let status = installer
            .checked_status_with(dir.path(), counted(&runs, None))
            .await;
        assert!(matches!(status, DriverStatus::Ready { .. }), "{status:?}");
        assert_eq!(runs.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_fresh_download_after_remove_is_ready() {
        if cfg!(windows) {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let installer = ChromeInstaller::default();
        if !fake_install(dir.path()) {
            return;
        }
        installer.sandbox_failed_at_launch();
        installer.remove(dir.path()).unwrap();
        assert!(fake_install(dir.path()));
        let status = installer.status(dir.path());
        assert!(matches!(status, DriverStatus::Ready { .. }), "{status:?}");
    }

    #[test]
    fn a_ready_or_unavailable_browser_awaits_no_setup() {
        let ready = DriverStatus::Ready {
            engine: "chrome-for-testing",
            version: None,
        };
        assert!(!ready.awaits_setup());
        assert!(!DriverStatus::Unavailable(Unavailable::Arch).awaits_setup());
    }

    #[test]
    fn the_status_serialises_as_the_renderer_reads_it() {
        let ready = DriverStatus::Ready {
            engine: "chrome-for-testing",
            version: Some("1".to_owned()),
        };
        assert_eq!(
            serde_json::to_value(ready).unwrap(),
            serde_json::json!({ "state": "ready", "engine": "chrome-for-testing", "version": "1" })
        );
        assert_eq!(
            serde_json::to_value(DriverStatus::Unavailable(Unavailable::Arch)).unwrap(),
            serde_json::json!({ "state": "unavailable", "reason": "arch" })
        );
        let sandbox = DriverStatus::Unavailable(Unavailable::Sandbox {
            cause: Blocked::UsernsOff,
            installed: true,
        });
        assert_eq!(
            serde_json::to_value(sandbox).unwrap(),
            serde_json::json!({ "state": "unavailable", "reason": "sandbox", "cause": "usernsOff", "installed": true })
        );
        let setup = Setup {
            version: "1".to_owned(),
            bytes: 2,
            disk_bytes: 3,
            platform: "linux64".to_owned(),
            sha256: "ab".to_owned(),
            folder: PathBuf::from("/data/browser/chrome-for-testing"),
        };
        assert_eq!(
            serde_json::to_value(DriverStatus::Installing(setup)).unwrap(),
            serde_json::json!({ "state": "installing", "version": "1", "bytes": 2, "diskBytes": 3,
                "platform": "linux64", "sha256": "ab", "folder": "/data/browser/chrome-for-testing" })
        );
    }

    #[test]
    fn remove_deletes_the_browser_and_the_profile() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(install_root(dir.path()).join("1")).unwrap();
        fs::create_dir_all(profile_dir(dir.path()).join("Default")).unwrap();
        ChromeInstaller::default().remove(dir.path()).unwrap();
        assert!(!install_root(dir.path()).exists());
        assert!(!profile_dir(dir.path()).exists());
        ChromeInstaller::default().remove(dir.path()).unwrap();
    }

    #[test]
    fn sweep_clears_staging_only() {
        let dir = tempfile::tempdir().unwrap();
        let root = install_root(dir.path());
        fs::create_dir_all(root.join(STAGING_DIR).join("1-ab")).unwrap();
        fs::create_dir_all(root.join("1")).unwrap();
        sweep_staging(dir.path());
        assert!(!root.join(STAGING_DIR).exists());
        assert!(root.join("1").exists());
    }
}
