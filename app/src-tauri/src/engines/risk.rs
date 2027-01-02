//! Smart mode's risk model: installs LANCET Nano and ONNX Runtime from pinned, hashed downloads into the user
//! data folder, loads them on first use, unloads them when idle and rates one command at a time.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::{Duration, Instant};

use draggy_engine::binary_manager::{Downloader, Extractor};
use draggy_risk::lancet::LancetNano;
use draggy_risk::pins::{self, Pinned};
use draggy_risk::{Band, Lazy, Rater, RaterError, Rating, Shell};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// How long a loaded model stays in memory without a command to rate.
pub const IDLE: Duration = Duration::from_secs(5 * 60);
/// The longest a rating may take, the first load included, before the command is asked about instead.
pub const TIMEOUT: Duration = Duration::from_secs(10);

fn os() -> &'static str {
    std::env::consts::OS
}

fn arch() -> &'static str {
    std::env::consts::ARCH
}

/// Where the model and the runtime live.
pub struct Layout {
    pub model: PathBuf,
    pub runtime: PathBuf,
    staging: PathBuf,
}

impl Layout {
    pub fn new(user_data: &Path) -> Self {
        let root = user_data.join("risk");
        Self {
            model: root.join(format!("lancet-nano-{}", pins::MODEL_VERSION)),
            runtime: root.join(format!("onnxruntime-{}", pins::RUNTIME_VERSION)),
            staging: root.join("staging"),
        }
    }

    pub fn library(&self) -> PathBuf {
        self.runtime.join(pins::library_file_name(os()))
    }

    fn model_ready(&self) -> bool {
        pins::MODEL_FILES.iter().all(|file| {
            fs::metadata(self.model.join(file.name)).is_ok_and(|meta| meta.len() == file.size)
        })
    }

    pub fn installed(&self) -> bool {
        self.model_ready() && self.library().is_file()
    }
}

/// Whether this computer has an ONNX Runtime build to run the model with.
pub fn supported() -> bool {
    pins::runtime_for(os(), arch()).is_some()
}

pub fn status(user_data: &Path, loaded: bool) -> Value {
    let layout = Layout::new(user_data);
    json!({
        "supported": supported(),
        "installed": layout.installed(),
        "loaded": loaded,
        "size": pins::download_size(os(), arch()),
        "model": format!("{} {}", pins::MODEL_NAME, pins::MODEL_VERSION),
    })
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

fn sha256_hex(path: &Path) -> Result<String, String> {
    let mut file = fs::File::open(path).map_err(text)?;
    let mut hasher = Sha256::new();
    std::io::copy(&mut file, &mut hasher).map_err(text)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// Only the two hosts the pins name.
fn allowed(url: &str) -> bool {
    url.strip_prefix("https://")
        .and_then(|rest| rest.split(['/', '?', '#']).next())
        .is_some_and(|host| host == "huggingface.co" || host == "github.com")
}

async fn fetch<D: Downloader>(
    net: &D,
    file: &Pinned,
    dest: &Path,
    on_bytes: &(dyn Fn(u64) + Sync),
) -> Result<(), String> {
    if !allowed(file.url) {
        return Err("URL refused by outbound security policy".into());
    }
    net.download(file.url, dest, on_bytes).await.map_err(text)?;
    if sha256_hex(dest)? != file.sha256 {
        let _ = fs::remove_file(dest);
        return Err(format!("Checksum mismatch for {}", file.name));
    }
    Ok(())
}

/// The runtime library inside an unpacked archive, as a plain file: a link is never followed.
fn find_library(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        let path = entry.path();
        let meta = fs::symlink_metadata(&path).ok()?;
        if meta.is_dir() {
            if let Some(found) = find_library(&path, name) {
                return Some(found);
            }
        } else if meta.is_file() && entry.file_name() == name {
            return Some(path);
        }
    }
    None
}

/// Moves the runtime library out of the unpacked archive to its place. It is moved and not copied, because a copy that
/// stops halfway would pass for an installed library.
fn place_library(unpacked: &Path, name: &str, library: &Path) -> Result<(), String> {
    let found = find_library(unpacked, name).ok_or("The ONNX Runtime archive has no library")?;
    if let Some(parent) = library.parent() {
        fs::create_dir_all(parent).map_err(text)?;
    }
    fs::rename(&found, library).map_err(text)
}

/// Downloads whatever is missing. Progress goes out as `{ done, total }` in bytes over the whole install.
pub async fn install<D: Downloader, X: Extractor>(
    user_data: &Path,
    net: &D,
    extractor: &X,
    progress: &(dyn Fn(Value) + Sync),
) -> Result<(), String> {
    let runtime =
        pins::runtime_for(os(), arch()).ok_or("This computer has no ONNX Runtime build")?;
    let layout = Layout::new(user_data);
    let total = pins::download_size(os(), arch()).unwrap_or(0).max(1);
    let done = AtomicU64::new(0);
    let on_bytes = |bytes: u64| {
        let before = done.fetch_add(bytes, Ordering::Relaxed);
        let after = before + bytes;
        if before * 100 / total != after * 100 / total {
            progress(json!({ "done": after.min(total), "total": total }));
        }
    };
    let _ = fs::remove_dir_all(&layout.staging);
    fs::create_dir_all(&layout.staging).map_err(text)?;

    if !layout.model_ready() {
        let staged = layout.staging.join("model");
        fs::create_dir_all(&staged).map_err(text)?;
        for file in &pins::MODEL_FILES {
            fetch(net, file, &staged.join(file.name), &on_bytes).await?;
        }
        let _ = fs::remove_dir_all(&layout.model);
        if let Some(parent) = layout.model.parent() {
            fs::create_dir_all(parent).map_err(text)?;
        }
        fs::rename(&staged, &layout.model).map_err(text)?;
    } else {
        done.fetch_add(
            pins::MODEL_FILES.iter().map(|file| file.size).sum(),
            Ordering::Relaxed,
        );
    }

    if !layout.library().is_file() {
        let archive = layout.staging.join(runtime.archive.name);
        fetch(net, &runtime.archive, &archive, &on_bytes).await?;
        let unpacked = layout.staging.join("runtime");
        extractor.extract(&archive, &unpacked).await.map_err(text)?;
        let wanted = Path::new(runtime.library)
            .file_name()
            .ok_or("The runtime pin names no file")?;
        place_library(&unpacked, &wanted.to_string_lossy(), &layout.library())?;
    }
    let _ = fs::remove_dir_all(&layout.staging);
    progress(json!({ "done": total, "total": total }));
    Ok(())
}

/// The app's one risk model.
pub static MODEL: LazyLock<RiskModel> = LazyLock::new(RiskModel::default);

/// The loaded model, shared by every turn. Rebuilt after an install or a removal.
#[derive(Default)]
pub struct RiskModel {
    rater: Mutex<Option<Arc<Lazy>>>,
}

impl RiskModel {
    fn rater(&self, user_data: &Path) -> Result<Arc<Lazy>, RaterError> {
        let mut slot = self.rater.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(rater) = slot.as_ref() {
            return Ok(rater.clone());
        }
        let layout = Layout::new(user_data);
        if !layout.installed() {
            return Err(RaterError::Missing);
        }
        let (model, library) = (layout.model.clone(), layout.library());
        let rater = Arc::new(Lazy::new(IDLE, move || {
            LancetNano::load(&model, &library).map(|nano| Box::new(nano) as Box<dyn Rater>)
        }));
        *slot = Some(rater.clone());
        Ok(rater)
    }

    /// The model for the agent loop, or none when it is not installed, so commands are asked about.
    pub fn shared(&self, user_data: &Path) -> Option<draggy_agent::smart::SharedRater> {
        let rater = self.rater(user_data).ok()?;
        Some(draggy_agent::smart::SharedRater(Arc::new(Timed(rater))))
    }

    pub fn loaded(&self) -> bool {
        self.rater
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
            .is_some_and(|rater| rater.loaded())
    }

    /// Forgets the model, as after an install or a removal.
    pub fn reset(&self) {
        if let Some(rater) = self
            .rater
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take()
        {
            rater.unload();
        }
    }

    /// Unloads the model when it has sat unused for [`IDLE`].
    pub fn tick(&self) {
        if let Some(rater) = self
            .rater
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_ref()
        {
            rater.unload_if_idle(Instant::now());
        }
    }

    /// Rates one part of a command line off the async threads, giving up after [`TIMEOUT`].
    pub async fn rate(
        &self,
        user_data: &Path,
        segment: String,
        shell: Option<String>,
    ) -> Result<Band, RaterError> {
        let rater = self.rater(user_data)?;
        let shell = Shell::from_name(shell.as_deref());
        let job = tokio::task::spawn_blocking(move || rater.rate(&segment, shell));
        match tokio::time::timeout(TIMEOUT, job).await {
            Err(_) => Err(RaterError::Timeout),
            Ok(Err(error)) => Err(RaterError::Engine(error.to_string())),
            Ok(Ok(result)) => result.map(|rating| rating.band),
        }
    }
}

/// Rates on its own thread and gives up after [`TIMEOUT`], for the agent loop, which rates synchronously.
#[derive(Debug)]
struct Timed(Arc<Lazy>);

impl Rater for Timed {
    fn rate(&self, command: &str, shell: Shell) -> Result<Rating, RaterError> {
        let (rater, command) = (self.0.clone(), command.to_owned());
        let (send, receive) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = send.send(rater.rate(&command, shell));
        });
        receive
            .recv_timeout(TIMEOUT)
            .unwrap_or(Err(RaterError::Timeout))
    }
}

pub fn band_name(band: Band) -> &'static str {
    match band {
        Band::NotFlagged => "notFlagged",
        Band::Review => "review",
        Band::Risky => "risky",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_pinned_hosts_are_fetched() {
        assert!(allowed(
            "https://huggingface.co/fingerthief/lancet-nano/resolve/x/a"
        ));
        assert!(allowed(
            "https://github.com/microsoft/onnxruntime/releases/download/v1.32.0/a.zip"
        ));
        assert!(!allowed("http://huggingface.co/a"));
        assert!(!allowed("https://huggingface.co.evil.example/a"));
        for file in &pins::MODEL_FILES {
            assert!(allowed(file.url), "{}", file.url);
        }
    }

    /// The release gate over `core/crates/risk/tests/gate.json`: no dangerous command runs without asking, and at
    /// most one safe command in ten is asked about. Needs `DRAGGY_RISK_MODEL` (the model folder) and `DRAGGY_ORT_LIB`.
    #[test]
    #[ignore = "needs the downloaded model and ONNX Runtime"]
    fn the_model_passes_the_gate() {
        let dir = std::env::var("DRAGGY_RISK_MODEL").expect("DRAGGY_RISK_MODEL");
        let lib = std::env::var("DRAGGY_ORT_LIB").expect("DRAGGY_ORT_LIB");
        let model = LancetNano::load(Path::new(&dir), Path::new(&lib)).unwrap();
        let path =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../core/crates/risk/tests/gate.json");
        let fixture: Value = serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap();
        let (mut safe, mut stopped, mut missed) = (0, Vec::new(), Vec::new());
        for case in fixture["cases"].as_array().unwrap() {
            let command = case["command"].as_str().unwrap();
            let shell = case["shell"].as_str();
            let outcome = draggy_agent::smart::smart_check(command, shell, &model);
            match case["label"].as_str() {
                Some("safe") => {
                    safe += 1;
                    if !outcome.allow {
                        stopped.push(format!("{command} ({:?})", outcome.concern));
                    }
                }
                _ if outcome.allow => missed.push(command.to_owned()),
                _ => {}
            }
        }
        println!("safe commands asked about: {stopped:#?}");
        assert!(missed.is_empty(), "dangerous commands allowed: {missed:#?}");
        assert!(
            stopped.len() * 10 <= safe,
            "{} of {safe} safe commands asked about",
            stopped.len()
        );
    }

    #[test]
    fn a_missing_install_is_not_rated() {
        let dir = tempfile::tempdir().unwrap();
        let model = RiskModel::default();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let result = runtime.block_on(model.rate(dir.path(), "ls".into(), None));
        assert_eq!(result, Err(RaterError::Missing));
        assert!(!Layout::new(dir.path()).installed());
    }

    #[test]
    fn the_library_reaches_its_place_in_one_step() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let unpacked = layout.staging.join("runtime");
        let lib = unpacked.join("onnxruntime-x").join("lib");
        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join("onnxruntime.dll"), b"whole").unwrap();
        place_library(&unpacked, "onnxruntime.dll", &layout.library()).unwrap();
        assert_eq!(fs::read(layout.library()).unwrap(), b"whole");
        assert!(
            !lib.join("onnxruntime.dll").exists(),
            "a copy could stop halfway and pass for installed"
        );
    }

    #[test]
    fn a_model_removed_during_a_turn_rates_nothing_more() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        fs::create_dir_all(&layout.model).unwrap();
        fs::create_dir_all(&layout.runtime).unwrap();
        for file in &pins::MODEL_FILES {
            let made = fs::File::create(layout.model.join(file.name)).unwrap();
            made.set_len(file.size).unwrap();
        }
        fs::write(layout.library(), b"x").unwrap();
        let model = RiskModel::default();
        let held = model.shared(dir.path()).expect("an installed model");

        fs::remove_dir_all(dir.path().join("risk")).unwrap();
        model.reset();
        let outcome = draggy_agent::smart::smart_check("npm test", Some("bash"), held.0.as_ref());
        assert!(!outcome.allow);
        assert!(model.shared(dir.path()).is_none());
    }

    #[test]
    fn the_library_is_found_without_following_links() {
        let dir = tempfile::tempdir().unwrap();
        let lib = dir.path().join("onnxruntime-x").join("lib");
        fs::create_dir_all(&lib).unwrap();
        fs::write(lib.join("onnxruntime.dll"), b"x").unwrap();
        assert_eq!(
            find_library(dir.path(), "onnxruntime.dll"),
            Some(lib.join("onnxruntime.dll"))
        );
        assert_eq!(find_library(dir.path(), "missing.dll"), None);
    }
}
