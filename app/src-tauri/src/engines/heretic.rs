//! Builds a model with its refusals removed, using Heretic, when no prebuilt variant exists.
//!
//! Everything lives in `heretic/` under the data folder: a pinned uv, the Python it manages, a venv with Heretic and
//! a pinned llama.cpp converter. The result lands in the models folder as a GGUF.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, PoisonError};

use draggy_engine::binary_manager::{Downloader, Extractor, read_engine_meta};
use draggy_tools::spawn::{hidden_command, kill_tree, spawn_command};
use regex::Regex;
use serde_json::{Value, json};
use tokio::io::{AsyncRead, AsyncReadExt};

use super::colibri::download_verified;
use super::host_platform;

pub const HERETIC_VERSION: &str = "2.1.0";
const UV_VERSION: &str = "0.13.17";
const PYTHON_VERSION: &str = "3.12";
/// The llama.cpp build the converter comes from, and the SHA-256 of GitHub's source archive for its tag. The two change
/// together, and a model family newer than this build needs a newer pin.
const CONVERTER_TAG: &str = "b13665";
const CONVERTER_SHA256: &str = "9027122252ad2776cae16922313b1fb538e5f1ad364a173a1508e0ed20a18254";
const READY_FILE: &str = ".draggy-ready";

static REPO: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,95}/[A-Za-z0-9][A-Za-z0-9._-]{0,95}$").unwrap()
});
static NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^[A-Za-z0-9][A-Za-z0-9._-]{0,119}$").unwrap());
static QUANT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^[A-Z0-9_]{2,16}$").unwrap());
static TAG: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^b\d{1,6}$").unwrap());
static TRIAL: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Running trial (\d+) of (\d+)").unwrap());

/// The uv release asset for this machine: file name, SHA-256 and size.
fn uv_asset() -> Option<(&'static str, &'static str, u64)> {
    let arm = cfg!(target_arch = "aarch64");
    if cfg!(windows) {
        Some(if arm {
            (
                "uv-aarch64-pc-windows-msvc.zip",
                "7f95115162af9e345304e9b4e3c7a24e0d0e1601220103b4fbffb7c1dd6adfe9",
                16_357_402,
            )
        } else {
            (
                "uv-x86_64-pc-windows-msvc.zip",
                "36f0b1614657755db8782842a627bc56f293a6275cfc5d14fa2d62b215646a55",
                16_144_625,
            )
        })
    } else if cfg!(target_os = "macos") {
        Some(if arm {
            (
                "uv-aarch64-apple-darwin.tar.gz",
                "12d7e5283a4107716389940d8b7b9eff3e5e8152edf3cf51b26d3a7b6736b4ab",
                15_030_232,
            )
        } else {
            (
                "uv-x86_64-apple-darwin.tar.gz",
                "eb37547e938896bcaa35fb0d7e52b41cb5f62cf4e41f5ea5cc676216e8ef25ff",
                17_971_446,
            )
        })
    } else if cfg!(target_os = "linux") {
        Some(if arm {
            (
                "uv-aarch64-unknown-linux-gnu.tar.gz",
                "2eefc2d3869caf3d37b709ac7c06b5edf41fedae286a0c0d98f62ee20f8980b4",
                16_788_505,
            )
        } else {
            (
                "uv-x86_64-unknown-linux-gnu.tar.gz",
                "aed32e5d7f83da8d91dc5cd266791282eb2c4d0393ae825d26786d1cf72ac55c",
                17_621_584,
            )
        })
    } else {
        None
    }
}

fn exe(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    }
}

/// A file inside the venv: `Scripts` on Windows, `bin` elsewhere.
fn venv_bin(env: &Path, name: &str) -> PathBuf {
    env.join(if cfg!(windows) { "Scripts" } else { "bin" })
        .join(exe(name))
}

/// What to build: the Hugging Face repo with the full weights, the quant to ship and the file's base name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Request {
    pub repo: String,
    pub quant: String,
    pub name: String,
}

impl Request {
    /// Checks every field, since each one ends up as a process argument or a file name.
    pub fn parse(repo: &str, quant: &str, name: &str) -> Result<Self, String> {
        let repo = repo.trim();
        if !REPO.is_match(repo) || repo.contains("..") {
            return Err("Enter a Hugging Face repository as owner/name".into());
        }
        let quant = quant.trim().to_ascii_uppercase();
        let quant = if QUANT.is_match(&quant) {
            quant
        } else {
            "Q4_K_M".to_string()
        };
        let leaf = repo.rsplit('/').next().unwrap_or(repo);
        let name = name.trim();
        let name = if NAME.is_match(name) && !name.contains("..") {
            name
        } else {
            leaf
        };
        Ok(Self {
            repo: repo.to_string(),
            quant,
            name: name.to_string(),
        })
    }

    pub fn filename(&self, quant: &str) -> String {
        format!("{}-heretic-{quant}.gguf", self.name)
    }
}

/// The running build: cancelled flag and the child process it waits on.
#[derive(Default)]
pub struct Job {
    cancelled: AtomicBool,
    pid: Mutex<Option<u32>>,
}

impl Job {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stops the build and kills the step that runs now.
    pub async fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let pid = *self.pid.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(pid) = pid {
            kill_tree(pid, false).await;
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.cancelled.load(Ordering::SeqCst) {
            Err("Cancelled".into())
        } else {
            Ok(())
        }
    }

    fn set_pid(&self, pid: Option<u32>) {
        *self.pid.lock().unwrap_or_else(PoisonError::into_inner) = pid;
    }
}

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}

/// The `n` and `N` of Heretic's "Running trial n of N" line.
pub fn parse_trial(line: &str) -> Option<(u64, u64)> {
    let caps = TRIAL.captures(line)?;
    Some((caps[1].parse().ok()?, caps[2].parse().ok()?))
}

/// The llama.cpp converter writes these straight; the rest go through llama-quantize.
pub fn direct_outtype(quant: &str) -> Option<&'static str> {
    match quant {
        "F16" => Some("f16"),
        "BF16" => Some("bf16"),
        "Q8_0" => Some("q8_0"),
        _ => None,
    }
}

/// Finds a file by name anywhere under `dir`.
fn find_file(dir: &Path, name: &str) -> Option<PathBuf> {
    for entry in fs::read_dir(dir).ok()?.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_file(&path, name) {
                return Some(found);
            }
        } else if entry.file_name().to_string_lossy() == name {
            return Some(path);
        }
    }
    None
}

/// The one folder inside an archive, when it holds only one.
fn unwrap_dir(dir: &Path) -> Result<PathBuf, String> {
    let entries: Vec<_> = fs::read_dir(dir)
        .map_err(text)?
        .filter_map(Result::ok)
        .collect();
    if entries.len() == 1 && entries[0].path().is_dir() {
        Ok(entries[0].path())
    } else {
        Ok(dir.to_path_buf())
    }
}

fn fresh_dir(dir: &Path) -> Result<(), String> {
    if dir.exists() {
        fs::remove_dir_all(dir).map_err(text)?;
    }
    fs::create_dir_all(dir).map_err(text)
}

/// Moves a file, copying when the two folders sit on different drives.
fn move_file(from: &Path, to: &Path) -> io::Result<()> {
    if fs::rename(from, to).is_ok() {
        return Ok(());
    }
    fs::copy(from, to)?;
    fs::remove_file(from)
}

/// Reads a pipe into lines, splitting on carriage returns too so progress bars come through.
async fn read_lines(mut pipe: impl AsyncRead + Unpin, on_line: &(dyn Fn(&str) + Sync)) {
    let mut buffer = [0_u8; 8192];
    let mut line = Vec::new();
    while let Ok(read) = pipe.read(&mut buffer).await {
        if read == 0 {
            break;
        }
        for &byte in &buffer[..read] {
            if byte == b'\n' || byte == b'\r' {
                if !line.is_empty() {
                    on_line(String::from_utf8_lossy(&line).trim());
                    line.clear();
                }
            } else {
                line.push(byte);
            }
        }
    }
    if !line.is_empty() {
        on_line(String::from_utf8_lossy(&line).trim());
    }
}

/// The folders and environment every step shares.
struct Layout {
    root: PathBuf,
    uv: PathBuf,
    env: PathBuf,
    work: PathBuf,
    vars: Vec<(String, OsString)>,
}

impl Layout {
    fn new(user_data: &Path) -> Self {
        let root = user_data.join("heretic");
        let vars = vec![
            (
                "UV_PYTHON_INSTALL_DIR".into(),
                root.join("python").into_os_string(),
            ),
            ("UV_CACHE_DIR".into(), root.join("cache").into_os_string()),
            ("UV_PYTHON_PREFERENCE".into(), "only-managed".into()),
            ("UV_NO_CONFIG".into(), "1".into()),
            ("HF_HOME".into(), root.join("hf").into_os_string()),
            ("PYTHONUNBUFFERED".into(), "1".into()),
            ("PYTHONIOENCODING".into(), "utf-8".into()),
            ("NO_COLOR".into(), "1".into()),
            ("VIRTUAL_ENV".into(), root.join("env").into_os_string()),
        ];
        Self {
            uv: root.join("uv").join(exe("uv")),
            env: root.join("env"),
            work: root.join("work"),
            root,
            vars,
        }
    }

    /// Where Heretic notes the trials of a repository. Another version of it may read them differently.
    fn trials(&self, repo: &str) -> PathBuf {
        self.root.join("trials").join(HERETIC_VERSION).join(repo)
    }

    /// Runs one step to its end. Keeps the last lines of output for the error message.
    async fn run(
        &self,
        job: &Job,
        program: &Path,
        args: &[OsString],
        cwd: &Path,
        on_line: &(dyn Fn(&str) + Sync),
    ) -> Result<(), String> {
        job.check()?;
        let tail = Mutex::new(Vec::<String>::new());
        let keep = |line: &str| {
            let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
            tail.push(line.to_string());
            if tail.len() > 12 {
                tail.remove(0);
            }
            drop(tail);
            on_line(line);
        };
        let command = hidden_command(program, args, |command| {
            command.current_dir(cwd).stdin(Stdio::null());
            for (key, value) in &self.vars {
                command.env(key, value);
            }
        });
        let mut child =
            spawn_command(command).map_err(|error| format!("{}: {error}", program.display()))?;
        job.set_pid(child.id());
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let out = async {
            if let Some(pipe) = stdout {
                read_lines(pipe, &keep).await;
            }
        };
        let err = async {
            if let Some(pipe) = stderr {
                read_lines(pipe, &keep).await;
            }
        };
        tokio::join!(out, err);
        let status = child.wait().await.map_err(text);
        job.set_pid(None);
        job.check()?;
        let status = status?;
        if status.success() {
            return Ok(());
        }
        let tail = tail
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .join("\n");
        let name = program
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        Err(format!("{name} stopped ({status})\n{tail}"))
    }
}

fn args<I: IntoIterator<Item = S>, S: Into<OsString>>(items: I) -> Vec<OsString> {
    items.into_iter().map(Into::into).collect()
}

/// Downloads the pinned uv once.
async fn ensure_uv<D: Downloader, X: Extractor>(
    layout: &Layout,
    net: &D,
    extractor: &X,
    progress: &(dyn Fn(Value) + Sync),
) -> Result<(), String> {
    if layout.uv.exists() {
        return Ok(());
    }
    let (asset, sha, size) = uv_asset().ok_or("This system has no uv build")?;
    let url = format!("https://github.com/astral-sh/uv/releases/download/{UV_VERSION}/{asset}");
    let downloads = layout.root.join("downloads");
    fs::create_dir_all(&downloads).map_err(text)?;
    let archive = downloads.join(asset);
    let done = std::sync::atomic::AtomicU64::new(0);
    let on_bytes = |bytes: u64| {
        let before = done.fetch_add(bytes, Ordering::Relaxed);
        let after = before + bytes;
        if before * 50 / size != after * 50 / size {
            progress(json!({ "stage": "tools", "done": after, "total": size }));
        }
    };
    download_verified(net, &url, &archive, sha, &on_bytes).await?;
    let staging = layout.root.join("uv-staging");
    fresh_dir(&staging)?;
    extractor.extract(&archive, &staging).await.map_err(text)?;
    let found = find_file(&staging, &exe("uv")).ok_or("The uv archive has no uv binary")?;
    let target = layout.uv.parent().ok_or("No uv folder")?;
    fs::create_dir_all(target).map_err(text)?;
    fs::copy(&found, &layout.uv).map_err(text)?;
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_file(&archive);
    Ok(())
}

/// Where the converter lives. Older versions kept an unchecked copy in `llama-<tag>`, which is not used again.
fn converter_dir(root: &Path) -> PathBuf {
    root.join(format!("converter-{CONVERTER_TAG}"))
}

/// Downloads the pinned llama.cpp sources for the converter, and removes the copies of other builds.
async fn ensure_sources<D: Downloader, X: Extractor>(
    layout: &Layout,
    net: &D,
    extractor: &X,
) -> Result<PathBuf, String> {
    let src = converter_dir(&layout.root);
    if src.join("convert_hf_to_gguf.py").exists() {
        return Ok(src);
    }
    let url =
        format!("https://github.com/ggml-org/llama.cpp/archive/refs/tags/{CONVERTER_TAG}.tar.gz");
    let archive = layout
        .root
        .join("downloads")
        .join(format!("llama-{CONVERTER_TAG}.tar.gz"));
    download_verified(net, &url, &archive, CONVERTER_SHA256, &|_| {}).await?;
    let staging = layout.root.join("llama-staging");
    fresh_dir(&staging)?;
    extractor.extract(&archive, &staging).await.map_err(text)?;
    let inner = unwrap_dir(&staging)?;
    if !inner.join("convert_hf_to_gguf.py").exists() {
        return Err("The llama.cpp sources have no converter".into());
    }
    for entry in fs::read_dir(&layout.root)
        .map_err(text)?
        .filter_map(Result::ok)
    {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("llama-b") || name.starts_with("converter-") {
            let _ = fs::remove_dir_all(entry.path());
        }
    }
    fs::rename(&inner, &src).map_err(text)?;
    let _ = fs::remove_dir_all(&staging);
    let _ = fs::remove_file(&archive);
    Ok(src)
}

/// Sets up uv, Python, Heretic and the converter, once per Heretic version and converter build.
async fn ensure_env<D: Downloader, X: Extractor>(
    layout: &Layout,
    net: &D,
    extractor: &X,
    job: &Job,
    progress: &(dyn Fn(Value) + Sync),
) -> Result<PathBuf, String> {
    let marker = layout.env.join(READY_FILE);
    let stamp = format!("{HERETIC_VERSION} converter-{CONVERTER_TAG}");
    let src = converter_dir(&layout.root);
    if fs::read_to_string(&marker).is_ok_and(|text| text.trim() == stamp) && src.exists() {
        return Ok(src);
    }
    progress(json!({ "stage": "tools" }));
    ensure_uv(layout, net, extractor, progress).await?;
    job.check()?;
    let quiet = |_: &str| {};
    progress(json!({ "stage": "python" }));
    let mut venv = args(["venv", "--allow-existing", "--python", PYTHON_VERSION]);
    venv.push(layout.env.clone().into_os_string());
    layout
        .run(job, &layout.uv, &venv, &layout.root, &quiet)
        .await?;
    progress(json!({ "stage": "packages" }));
    let detail = |line: &str| progress(json!({ "stage": "packages", "detail": line }));
    let mut install = args(["pip", "install", "--python"]);
    install.push(layout.env.clone().into_os_string());
    install.extend(args([
        "--torch-backend".to_string(),
        "auto".to_string(),
        format!("heretic-llm=={HERETIC_VERSION}"),
        "sentencepiece".to_string(),
        "protobuf".to_string(),
    ]));
    layout
        .run(job, &layout.uv, &install, &layout.root, &detail)
        .await?;
    progress(json!({ "stage": "converter" }));
    let src = ensure_sources(layout, net, extractor).await?;
    job.check()?;
    let mut gguf = args(["pip", "install", "--python"]);
    gguf.push(layout.env.clone().into_os_string());
    gguf.push(src.join("gguf-py").into_os_string());
    layout
        .run(job, &layout.uv, &gguf, &layout.root, &quiet)
        .await?;
    fs::write(&marker, stamp).map_err(text)?;
    Ok(src)
}

/// Makes the trials of a stopped build readable again. Heretic can go on neither after half a line, which a full
/// disk leaves, nor from a study that was stopped before its first note.
fn mend_trials(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        if path.extension().is_none_or(|ext| ext != "jsonl") {
            continue;
        }
        let study = fs::read(&path)?;
        let whole = study
            .iter()
            .rposition(|&byte| byte == b'\n')
            .map_or(0, |at| at + 1);
        if !String::from_utf8_lossy(&study[..whole]).contains(r#"{"finished":"#) {
            fs::remove_file(&path)?;
        } else if whole < study.len() {
            let file = fs::OpenOptions::new().write(true).open(&path)?;
            file.set_len(whole as u64)?;
        }
    }
    Ok(())
}

/// Runs the whole build and returns the GGUF's file name in `models_dir`. After a failure or a cancel the finished
/// trials stay, and the next build of the same repository goes on from them.
pub async fn build<D: Downloader, X: Extractor>(
    user_data: &Path,
    models_dir: &Path,
    net: &D,
    extractor: &X,
    request: &Request,
    job: &Job,
    progress: &(dyn Fn(Value) + Sync),
) -> Result<String, String> {
    let platform = host_platform();
    let engine_dir = platform.engine_dir(user_data);
    let meta = read_engine_meta(&engine_dir);
    let tag = meta.get("tag").and_then(Value::as_str).unwrap_or_default();
    if !TAG.is_match(tag) {
        return Err("Install the local engine first".into());
    }
    let layout = Layout::new(user_data);
    fs::create_dir_all(&layout.root).map_err(text)?;
    let src = ensure_env(&layout, net, extractor, job, progress).await?;

    let trials = layout.trials(&request.repo);
    mend_trials(&trials).map_err(text)?;
    fresh_dir(&layout.work)?;
    let result = make(
        &layout,
        &src,
        &engine_dir,
        models_dir,
        request,
        job,
        progress,
    )
    .await;
    // The weights at full size take tens of gigabytes, so they go after a failure too.
    let _ = fs::remove_dir_all(&layout.work);
    let filename = result?;
    let _ = fs::remove_dir_all(trials);
    let _ = fs::remove_dir_all(layout.root.join("hf").join("hub"));
    progress(json!({ "stage": "done" }));
    Ok(filename)
}

/// Runs the trials, then converts the best one into the GGUF.
async fn make(
    layout: &Layout,
    src: &Path,
    engine_dir: &Path,
    models_dir: &Path,
    request: &Request,
    job: &Job,
    progress: &(dyn Fn(Value) + Sync),
) -> Result<String, String> {
    let model_dir = layout.work.join("model");
    progress(json!({ "stage": "abliterate" }));
    let on_trial = |line: &str| match parse_trial(line) {
        Some((done, total)) => {
            progress(json!({ "stage": "abliterate", "done": done, "total": total }))
        }
        None => progress(json!({ "stage": "abliterate", "detail": line })),
    };
    let mut heretic = args(["--model", request.repo.as_str()]);
    heretic.extend(args([
        "--export-strategy",
        "merge",
        "--checkpoint-action",
        "continue",
        "--trial-index",
        "0",
        "--model-action",
        "save",
        "--save-directory",
    ]));
    heretic.push(model_dir.clone().into_os_string());
    heretic.push("--study-checkpoint-dir".into());
    heretic.push(layout.trials(&request.repo).into_os_string());
    layout
        .run(
            job,
            &venv_bin(&layout.env, "heretic"),
            &heretic,
            &layout.work,
            &on_trial,
        )
        .await?;
    if !model_dir.join("config.json").exists() {
        return Err("Heretic finished without saving a model".into());
    }

    progress(json!({ "stage": "convert" }));
    let quantize = engine_dir.join(exe("llama-quantize"));
    let (outtype, quant) = match direct_outtype(&request.quant) {
        Some(outtype) => (outtype, request.quant.clone()),
        None if quantize.exists() => ("f16", request.quant.clone()),
        None => ("q8_0", "Q8_0".to_string()),
    };
    let filename = request.filename(&quant);
    let converted = layout.work.join(format!("converted-{outtype}.gguf"));
    let mut convert = vec![
        src.join("convert_hf_to_gguf.py").into_os_string(),
        model_dir.into_os_string(),
    ];
    convert.push("--outfile".into());
    convert.push(converted.clone().into_os_string());
    convert.extend(args(["--outtype", outtype]));
    let detail = |line: &str| progress(json!({ "stage": "convert", "detail": line }));
    layout
        .run(
            job,
            &venv_bin(&layout.env, "python"),
            &convert,
            src,
            &detail,
        )
        .await?;

    let built = if outtype == "f16" && quant != "F16" {
        progress(json!({ "stage": "quantize" }));
        let out = layout.work.join(&filename);
        let mut quantize_args = vec![converted.into_os_string(), out.clone().into_os_string()];
        quantize_args.push(quant.clone().into());
        let detail = |line: &str| progress(json!({ "stage": "quantize", "detail": line }));
        layout
            .run(job, &quantize, &quantize_args, engine_dir, &detail)
            .await?;
        out
    } else {
        converted
    };
    job.check()?;
    fs::create_dir_all(models_dir).map_err(text)?;
    move_file(&built, &models_dir.join(&filename)).map_err(text)?;
    Ok(filename)
}

#[cfg(test)]
mod tests {
    use draggy_engine::binary_manager::BinaryError;

    use super::*;

    /// Answers every download with the same bytes, and notes what was asked for.
    struct FakeNet {
        body: &'static [u8],
        asked: Mutex<Vec<String>>,
    }

    impl Downloader for FakeNet {
        async fn get_text(&self, _url: &str, _accept: Option<&str>) -> Result<String, BinaryError> {
            unreachable!("the converter reads no text")
        }

        async fn download(
            &self,
            url: &str,
            dest: &Path,
            _on_bytes: &(dyn Fn(u64) + Sync),
        ) -> Result<(), BinaryError> {
            self.asked.lock().unwrap().push(url.to_owned());
            fs::create_dir_all(dest.parent().unwrap()).unwrap();
            fs::write(dest, self.body).unwrap();
            Ok(())
        }
    }

    /// Unpacks anything into a folder with a converter in it.
    struct FakeExtract;

    impl Extractor for FakeExtract {
        async fn extract(&self, _archive: &Path, dest: &Path) -> Result<(), BinaryError> {
            let inner = dest.join("llama.cpp");
            fs::create_dir_all(&inner).unwrap();
            fs::write(inner.join("convert_hf_to_gguf.py"), "unpacked").unwrap();
            Ok(())
        }
    }

    #[tokio::test]
    async fn a_converter_that_does_not_match_its_checksum_is_not_unpacked() {
        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        // What a version before the checksum left behind.
        let unchecked = layout.root.join(format!("llama-{CONVERTER_TAG}"));
        fs::create_dir_all(&unchecked).unwrap();
        fs::write(unchecked.join("convert_hf_to_gguf.py"), "unchecked").unwrap();
        let net = FakeNet {
            body: b"something else",
            asked: Mutex::default(),
        };

        let error = ensure_sources(&layout, &net, &FakeExtract)
            .await
            .unwrap_err();

        assert!(error.starts_with("Checksum mismatch"), "{error}");
        assert!(net.asked.lock().unwrap()[0].ends_with(&format!("/{CONVERTER_TAG}.tar.gz")));
        assert!(!converter_dir(&layout.root).exists());
        assert!(!layout.root.join("llama-staging").exists());
    }

    /// A user folder with everything a build needs, where `heretic` and `python` are shell scripts.
    #[cfg(unix)]
    fn ready_to_build(heretic: &str) -> (tempfile::TempDir, Layout) {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let layout = Layout::new(dir.path());
        let engine = host_platform().engine_dir(dir.path());
        fs::create_dir_all(&engine).unwrap();
        fs::write(engine.join("engine.json"), r#"{"tag":"b1"}"#).unwrap();
        fs::create_dir_all(converter_dir(&layout.root)).unwrap();
        fs::create_dir_all(layout.env.join("bin")).unwrap();
        let stamp = format!("{HERETIC_VERSION} converter-{CONVERTER_TAG}");
        fs::write(layout.env.join(READY_FILE), stamp).unwrap();
        for (name, script) in [
            ("heretic", heretic),
            // convert_hf_to_gguf.py <model> --outfile <file>
            (
                "python",
                r#"[ ! -e "$HOME_OF_TEST/no-converter" ] && echo gguf > "$4""#,
            ),
        ] {
            let path = venv_bin(&layout.env, name);
            let script = script.replace("$HOME_OF_TEST", &dir.path().to_string_lossy());
            fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        }
        (dir, layout)
    }

    /// Does one trial per run and stops, until the third one saves the model. Its arguments are looked up by name.
    #[cfg(unix)]
    const ONE_TRIAL_A_RUN: &str = r#"
while [ $# -gt 0 ]; do
  case "$1" in
    --model) name=$(echo "$2" | sed 's#/#--#') ;;
    --save-directory) save=$2 ;;
    --study-checkpoint-dir) dir=$2 ;;
  esac
  shift
done
mkdir -p "$dir" "$save"
study=$dir/$name.jsonl
[ -e "$study" ] || echo '{"op_code":2,"user_attr":{"finished":false}}' > "$study"
echo '{"op_code":4}' >> "$study"
done=$(grep -c '"op_code":4' "$study")
echo "Running trial $done of 3..."
echo weights > "$save/model.safetensors"
[ "$done" -ge 3 ] || exit 1
echo '{}' > "$save/config.json"
"#;

    #[cfg(unix)]
    async fn build_once(dir: &Path, repo: &str, seen: &Mutex<Vec<u64>>) -> Result<String, String> {
        let net = FakeNet {
            body: b"",
            asked: Mutex::default(),
        };
        let request = Request::parse(repo, "Q8_0", "").unwrap();
        let progress = |value: Value| {
            if let Some(done) = value["done"].as_u64() {
                seen.lock().unwrap().push(done);
            }
        };
        let models = dir.join("models");
        build(
            dir,
            &models,
            &net,
            &FakeExtract,
            &request,
            &Job::new(),
            &progress,
        )
        .await
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_build_that_stopped_goes_on_with_the_next_trial() {
        let (dir, layout) = ready_to_build(ONE_TRIAL_A_RUN);
        let seen = Mutex::default();
        build_once(dir.path(), "Qwen/Qwen3-8B", &seen)
            .await
            .unwrap_err();
        assert!(
            !layout.work.exists(),
            "the weights of a failed build are gone"
        );
        build_once(dir.path(), "Qwen/Qwen3-8B", &seen)
            .await
            .unwrap_err();
        // Another repository starts with its own first trial.
        build_once(dir.path(), "Qwen/Qwen3-4B", &seen)
            .await
            .unwrap_err();
        let built = build_once(dir.path(), "Qwen/Qwen3-8B", &seen)
            .await
            .unwrap();

        assert_eq!(*seen.lock().unwrap(), [1, 2, 1, 3]);
        assert!(dir.path().join("models").join(built).exists());
        assert!(!layout.work.exists());
        assert!(
            !layout.trials("Qwen/Qwen3-8B").exists(),
            "a finished build starts over"
        );
        assert!(layout.trials("Qwen/Qwen3-4B").exists());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_failed_conversion_keeps_the_trials_and_not_the_weights() {
        let (dir, layout) = ready_to_build(ONE_TRIAL_A_RUN);
        let seen = Mutex::default();
        fs::write(dir.path().join("no-converter"), "").unwrap();
        for _ in 0..3 {
            build_once(dir.path(), "Qwen/Qwen3-8B", &seen)
                .await
                .unwrap_err();
        }
        assert!(!layout.work.exists());
        fs::remove_file(dir.path().join("no-converter")).unwrap();
        build_once(dir.path(), "Qwen/Qwen3-8B", &seen)
            .await
            .unwrap();
        assert_eq!(*seen.lock().unwrap(), [1, 2, 3, 4]);
    }

    #[test]
    fn trials_that_were_cut_short_are_mended() {
        let dir = tempfile::tempdir().unwrap();
        let study = dir.path().join("Qwen--Qwen3-8B.jsonl");
        let whole = "{\"op_code\":0}\n{\"op_code\":2,\"user_attr\":{\"finished\":false}}\n";
        for (left, kept) in [
            (whole.to_owned(), Some(whole)),
            (format!("{whole}{{\"op_co"), Some(whole)),
            // Stopped before Heretic had noted what it would look for when going on.
            ("{\"op_code\":0}\n".to_owned(), None),
            (String::new(), None),
        ] {
            fs::write(&study, &left).unwrap();
            mend_trials(dir.path()).unwrap();
            assert_eq!(fs::read_to_string(&study).ok().as_deref(), kept, "{left}");
        }
    }

    #[test]
    fn a_request_keeps_only_safe_names() {
        let request = Request::parse(" Qwen/Qwen3-8B ", "q5_k_m", "Qwen3-8B").unwrap();
        assert_eq!(request.repo, "Qwen/Qwen3-8B");
        assert_eq!(request.quant, "Q5_K_M");
        assert_eq!(request.filename("Q5_K_M"), "Qwen3-8B-heretic-Q5_K_M.gguf");
        assert!(Request::parse("--model/x", "Q4_K_M", "").is_err());
        assert!(Request::parse("owner/../x", "Q4_K_M", "").is_err());
        assert!(Request::parse("no-slash", "Q4_K_M", "").is_err());
        let fallback = Request::parse("a/b-c", "bad quant!", "../evil").unwrap();
        assert_eq!(fallback.quant, "Q4_K_M");
        assert_eq!(fallback.name, "b-c");
    }

    #[test]
    fn trial_lines_give_progress() {
        assert_eq!(parse_trial("Running trial 7 of 100..."), Some((7, 100)));
        assert_eq!(parse_trial("Loading model"), None);
    }

    #[test]
    fn converter_writes_float_and_q8_directly() {
        assert_eq!(direct_outtype("BF16"), Some("bf16"));
        assert_eq!(direct_outtype("Q8_0"), Some("q8_0"));
        assert_eq!(direct_outtype("Q4_K_M"), None);
    }

    #[test]
    fn every_desktop_target_has_a_uv_build() {
        let (name, sha, size) = uv_asset().unwrap();
        assert!(name.starts_with("uv-"));
        assert_eq!(sha.len(), 64);
        assert!(size > 1_000_000);
    }
}
