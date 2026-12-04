//! Stateful and asynchronous behaviour of the engine, run against fakes: the network, the archive extractor and the
//! helper programs. Covers the parts that need a file system, a clock or a process, without touching the network or starting a real program.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use draggy_engine::binary_manager::find_llama_binary;
use draggy_engine::binary_manager::{
    BinaryError, Downloader, Extractor, RunnerOptions, SetupFailure, SetupOutcome, Toolkit,
    download_engine, ensure_engine_ready, ms_from_iso, read_engine_meta, server_for_start,
};
use draggy_engine::command::{CommandOutput, CommandRunner, ProcessSpec};
use draggy_engine::cpu_topology::{CpuTopology, detect, mac_topology};
use draggy_engine::engine_updater::{UpdateStatus, check_for_update, probe_engine};
use draggy_engine::hardware_probe::{
    Bench, BenchContext, BenchError, BenchRun, BenchSummary, HardwareProbe, Progress,
};
use draggy_engine::platform::{Arch, Env, Files, Os, Platform};
use draggy_engine::vram_probe::{VideoHost, detect_video_memory_gb};
use draggy_tools::spawn::CancelToken;
use draggy_web::policy::UrlPolicy;

/// A process runner that answers from a table: the first entry whose key is in the command line wins.
struct ScriptedRunner {
    table: Vec<(&'static str, bool, &'static str)>,
    seen: Mutex<Vec<String>>,
}

impl ScriptedRunner {
    fn new(table: Vec<(&'static str, bool, &'static str)>) -> Self {
        Self {
            table,
            seen: Mutex::new(Vec::new()),
        }
    }
}

impl CommandRunner for ScriptedRunner {
    async fn run(&self, spec: ProcessSpec) -> Option<CommandOutput> {
        let line = format!("{} {}", spec.program.display(), spec.args.join(" "));
        self.seen
            .lock()
            .map(|mut seen| seen.push(line.clone()))
            .ok();
        let (_, success, stdout) = self.table.iter().find(|(key, _, _)| line.contains(key))?;
        Some(CommandOutput {
            success: *success,
            stdout: (*stdout).to_owned(),
            stderr: String::new(),
        })
    }
}

/// A network that serves one release list and writes a fixed body for every download.
struct FakeNet {
    releases: String,
    body: Vec<u8>,
    downloads: AtomicUsize,
    /// Runs while the release list is being fetched, as another writer would.
    on_list: Option<Box<dyn Fn() + Sync>>,
    texts: AtomicUsize,
    /// A download that never finishes after its first bytes, like one cut off when the app quits.
    hangs: bool,
}

impl FakeNet {
    fn new(releases: &str, body: &[u8]) -> Self {
        Self {
            releases: releases.to_owned(),
            body: body.to_vec(),
            downloads: AtomicUsize::new(0),
            on_list: None,
            texts: AtomicUsize::new(0),
            hangs: false,
        }
    }
}

impl Downloader for FakeNet {
    async fn get_text(&self, _url: &str, _accept: Option<&str>) -> Result<String, BinaryError> {
        self.texts.fetch_add(1, Ordering::Relaxed);
        if self.releases.is_empty() {
            return Err(BinaryError::Transfer("offline".to_owned()));
        }
        if let Some(hook) = &self.on_list {
            hook();
        }
        Ok(self.releases.clone())
    }

    async fn download(
        &self,
        _url: &str,
        dest: &Path,
        on_bytes: &(dyn Fn(u64) + Sync),
    ) -> Result<(), BinaryError> {
        self.downloads.fetch_add(1, Ordering::Relaxed);
        fs::write(dest, &self.body)?;
        on_bytes(self.body.len() as u64);
        // A real transfer gives way while it waits, which lets two installs overlap.
        tokio::task::yield_now().await;
        if self.hangs {
            std::future::pending::<()>().await;
        }
        Ok(())
    }
}

/// An extractor that unpacks the engine's files: the server and one GPU backend.
struct FakeExtract {
    files: Vec<&'static str>,
}

impl Extractor for FakeExtract {
    async fn extract(&self, _archive: &Path, dest: &Path) -> Result<(), BinaryError> {
        for file in &self.files {
            fs::write(dest.join(file), "x")?;
        }
        Ok(())
    }
}

fn linux() -> Platform {
    Platform::new(Os::Linux, Arch::X64, Env::new([("PATH", "")]))
}

fn windows_with(local: &Path, path: &str) -> Platform {
    Platform::new(
        Os::Windows,
        Arch::X64,
        Env::new([
            ("LOCALAPPDATA", local.to_string_lossy().into_owned()),
            ("PATH", path.to_owned()),
        ]),
    )
}

fn write(file: &Path, text: &str) {
    fs::create_dir_all(file.parent().unwrap_or(file)).expect("create folder");
    fs::write(file, text).expect("write file");
}

/// The sha256 of the fake download body `abc`.
const ABC_SHA256: &str = "sha256:ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";

fn release(tag: &str, age_days: i64, now: i64, assets: &[&str]) -> String {
    release_at(
        tag,
        now - age_days * 24 * 3600 * 1000,
        assets,
        Some(ABC_SHA256),
    )
}

fn release_at(tag: &str, published_ms: i64, assets: &[&str], digest: Option<&str>) -> String {
    let published = chrono_like(published_ms);
    let digest = digest.map_or_else(String::new, |d| format!(r#","digest":"{d}""#));
    let list: Vec<String> = assets
        .iter()
        .map(|name| format!(r#"{{"name":"{name}","browser_download_url":"https://github.com/ggml-org/llama.cpp/releases/download/{tag}/{name}"{digest},"updated_at":"{published}","size":3}}"#))
        .collect();
    format!(
        r#"{{"tag_name":"{tag}","draft":false,"published_at":"{published}","assets":[{}]}}"#,
        list.join(",")
    )
}

/// A release list with one entry, as a JSON array.
fn releases(entries: &[String]) -> String {
    format!("[{}]", entries.join(","))
}

/// The UTC time of a millisecond count in the format GitHub uses.
fn chrono_like(ms: i64) -> String {
    draggy_engine::binary_manager::iso_from_ms(ms)
}

/// Runs a closure with the toolkit built from the fakes and a fixed clock.
fn toolkit<'a>(
    runner: &'a ScriptedRunner,
    net: &'a FakeNet,
    extract: &'a FakeExtract,
    policy: &'a Mutex<UrlPolicy>,
    clock: &'a (dyn Fn() -> i64 + Sync),
) -> Toolkit<'a, ScriptedRunner, FakeNet, FakeExtract> {
    Toolkit {
        runner,
        downloader: net,
        extractor: extract,
        policy,
        clock,
    }
}

fn now() -> i64 {
    ms_from_iso("2026-09-24T12:00:00Z").unwrap_or(0)
}

fn no_progress(_: draggy_engine::binary_manager::DownloadProgress) {}

#[tokio::test]
async fn an_engine_already_inside_is_ready_without_a_download() {
    let root = tempfile::tempdir().expect("temp dir");
    let platform = windows_with(root.path(), "");
    let llama = platform.engine_dir(root.path());
    write(&llama.join("llama-server.exe"), "x");
    fs::create_dir_all(llama.join("vulkan")).expect("vulkan folder");

    let runner = ScriptedRunner::new(vec![]);
    let net = FakeNet::new("", b"");
    let extract = FakeExtract { files: vec![] };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, &net, &extract, &policy, &clock);
    let outcome = ensure_engine_ready(&kit, &platform, root.path(), 4.0, false, &no_progress).await;

    assert_eq!(
        outcome,
        SetupOutcome::Ready {
            binary_path: llama.join("llama-server.exe"),
            runner_type: "vulkan",
        }
    );
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_release_is_downloaded_checked_and_unpacked_when_nothing_is_local() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = platform.engine_dir(user_data.path());
    let listing = releases(&[release(
        "b500",
        10,
        now(),
        &["llama-b500-bin-ubuntu-x64.tar.gz"],
    )]);

    let runner = ScriptedRunner::new(vec![]);
    let net = FakeNet::new(&listing, b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, &net, &extract, &policy, &clock);
    let outcome =
        ensure_engine_ready(&kit, &platform, user_data.path(), 0.0, false, &no_progress).await;

    assert_eq!(
        outcome,
        SetupOutcome::Ready {
            binary_path: llama.join("llama-server"),
            runner_type: "cpu",
        }
    );
    let meta = draggy_engine::binary_manager::read_engine_meta(&llama);
    assert_eq!(meta.get("tag").and_then(|v| v.as_str()), Some("b500"));
    assert_eq!(meta.get("variant").and_then(|v| v.as_str()), Some("cpu"));
}

/// Runs a first install on Linux without a GPU against `listing` and returns the outcome and the tag it recorded.
async fn first_install(listing: &str) -> (SetupOutcome, Option<String>, usize) {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let runner = ScriptedRunner::new(vec![]);
    let net = FakeNet::new(listing, b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, &net, &extract, &policy, &clock);
    let outcome =
        ensure_engine_ready(&kit, &platform, user_data.path(), 0.0, false, &no_progress).await;
    let meta =
        draggy_engine::binary_manager::read_engine_meta(&platform.engine_dir(user_data.path()));
    let tag = meta.get("tag").and_then(|v| v.as_str()).map(str::to_owned);
    (outcome, tag, net.downloads.load(Ordering::Relaxed))
}

const HOUR_MS: i64 = 3600 * 1000;
const LINUX_CPU: &str = "-bin-ubuntu-x64.tar.gz";

#[tokio::test]
async fn a_first_install_waits_three_days_after_a_release_is_published() {
    let listing = releases(&[
        release_at(
            "b600",
            now() - HOUR_MS,
            &[&format!("llama-b600{LINUX_CPU}")],
            Some(ABC_SHA256),
        ),
        release_at(
            "b550",
            now() - 71 * HOUR_MS,
            &[&format!("llama-b550{LINUX_CPU}")],
            Some(ABC_SHA256),
        ),
        release("b500", 3, now(), &[&format!("llama-b500{LINUX_CPU}")]),
    ]);
    let (outcome, tag, _) = first_install(&listing).await;
    assert!(
        matches!(outcome, SetupOutcome::Ready { .. }),
        "got {outcome:?}"
    );
    assert_eq!(tag.as_deref(), Some("b500"));
}

#[tokio::test]
async fn a_first_install_takes_an_older_release_when_the_newest_settled_file_has_no_checksum() {
    let listing = releases(&[
        release_at(
            "b600",
            now() - 10 * 24 * HOUR_MS,
            &[&format!("llama-b600{LINUX_CPU}")],
            None,
        ),
        release("b500", 20, now(), &[&format!("llama-b500{LINUX_CPU}")]),
    ]);
    let (_, tag, _) = first_install(&listing).await;
    assert_eq!(tag.as_deref(), Some("b500"));
}

#[tokio::test]
async fn a_first_install_with_no_settled_checked_release_downloads_nothing() {
    let listing = releases(&[
        release_at(
            "b600",
            now() - HOUR_MS,
            &[&format!("llama-b600{LINUX_CPU}")],
            Some(ABC_SHA256),
        ),
        release_at(
            "b500",
            now() - 10 * 24 * HOUR_MS,
            &[&format!("llama-b500{LINUX_CPU}")],
            None,
        ),
    ]);
    let (outcome, tag, downloads) = first_install(&listing).await;
    assert_eq!(
        outcome,
        SetupOutcome::NotReady(SetupFailure {
            error: BinaryError::NoRelease.to_string(),
            cause: "no-release",
        })
    );
    assert_eq!((tag, downloads), (None, 0));
}

#[tokio::test]
async fn a_first_install_passes_over_a_settled_release_without_a_file_for_this_machine() {
    let listing = releases(&[
        release("b600", 5, now(), &["llama-b600-bin-win-cpu-x64.zip"]),
        release("b500", 6, now(), &[&format!("llama-b500{LINUX_CPU}")]),
    ]);
    let (_, tag, _) = first_install(&listing).await;
    assert_eq!(tag.as_deref(), Some("b500"));
}

#[tokio::test]
async fn a_first_install_follows_the_same_file_rules_as_an_update() {
    // A file replaced on an old release waits three days too, and a file from outside llama.cpp's releases is never taken.
    let replaced = release("b600", 9, now(), &[&format!("llama-b600{LINUX_CPU}")]).replace(
        r#""updated_at":"#,
        &format!(
            r#""updated_at":"{}","old_updated_at":"#,
            chrono_like(now() - HOUR_MS)
        ),
    );
    let elsewhere = release("b550", 9, now(), &[&format!("llama-b550{LINUX_CPU}")]).replace(
        "github.com/ggml-org/llama.cpp/",
        "github.com/someone/llama.cpp/",
    );
    let listing = releases(&[
        replaced,
        elsewhere,
        release("b500", 9, now(), &[&format!("llama-b500{LINUX_CPU}")]),
    ]);
    let (_, tag, downloads) = first_install(&listing).await;
    assert_eq!((tag.as_deref(), downloads), (Some("b500"), 1));
}

#[tokio::test]
async fn an_update_skips_a_settled_build_whose_file_has_no_checksum() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let listing = releases(&[
        release_at(
            "b300",
            now() - 5 * 24 * HOUR_MS,
            &["llama-b300-bin-ubuntu-vulkan-x64.tar.gz"],
            None,
        ),
        release(
            "b200",
            6,
            now(),
            &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
        ),
    ]);
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&listing, b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server", "libggml-vulkan.so"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);
    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        now(),
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "vulkan".to_owned()
        })
    );
}

#[tokio::test]
async fn a_file_without_a_checksum_is_never_unpacked() {
    let stage = tempfile::tempdir().expect("temp dir");
    let entry: draggy_engine::binary_manager::Release = serde_json::from_str(&release_at(
        "b1",
        now() - 10 * 24 * HOUR_MS,
        &[&format!("llama-b1{LINUX_CPU}")],
        None,
    ))
    .expect("release");
    let runner = ScriptedRunner::new(vec![]);
    let net = FakeNet::new("", b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, &net, &extract, &policy, &clock);
    let profile = draggy_engine::binary_manager::GpuProfile {
        vram_gb: 0.0,
        nvidia: false,
        cuda13: false,
    };
    let result = download_engine(
        &kit,
        &linux(),
        stage.path(),
        profile,
        RunnerOptions::current(),
        Some(&entry),
        &no_progress,
    )
    .await;
    assert!(
        matches!(result, Err(BinaryError::Checksum(_))),
        "got {result:?}"
    );
    assert!(!stage.path().join("engine").join("llama-server").exists());
}

#[tokio::test]
async fn a_checksum_that_does_not_match_stops_the_download() {
    let stage = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let asset = format!(
        r#"{{"name":"llama-b1-bin-ubuntu-x64.tar.gz","browser_download_url":"https://github.com/a/b","digest":"sha256:{}","size":3}}"#,
        "0".repeat(64)
    );
    let entry: draggy_engine::binary_manager::Release = serde_json::from_str(&format!(
        r#"{{"tag_name":"b1","draft":false,"assets":[{asset}]}}"#
    ))
    .expect("release");

    let runner = ScriptedRunner::new(vec![]);
    let net = FakeNet::new("", b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, &net, &extract, &policy, &clock);
    let profile = draggy_engine::binary_manager::GpuProfile {
        vram_gb: 0.0,
        nvidia: false,
        cuda13: false,
    };
    let result = download_engine(
        &kit,
        &platform,
        stage.path(),
        profile,
        RunnerOptions::current(),
        Some(&entry),
        &no_progress,
    )
    .await;

    assert!(
        matches!(result, Err(BinaryError::Checksum(ref name)) if name == "llama-b1-bin-ubuntu-x64.tar.gz"),
        "got {result:?}"
    );
}

#[tokio::test]
async fn a_download_from_an_untrusted_address_is_refused_before_it_starts() {
    let stage = tempfile::tempdir().expect("temp dir");
    let entry: draggy_engine::binary_manager::Release = serde_json::from_str(
        r#"{"tag_name":"b1","draft":false,"assets":[{"name":"llama-b1-bin-ubuntu-x64.tar.gz","browser_download_url":"http://192.168.1.2/a.tar.gz","size":3}]}"#,
    )
    .expect("release");
    let runner = ScriptedRunner::new(vec![]);
    let net = FakeNet::new("", b"abc");
    let extract = FakeExtract { files: vec![] };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, &net, &extract, &policy, &clock);
    let profile = draggy_engine::binary_manager::GpuProfile {
        vram_gb: 0.0,
        nvidia: false,
        cuda13: false,
    };
    let result = download_engine(
        &kit,
        &linux(),
        stage.path(),
        profile,
        RunnerOptions::current(),
        Some(&entry),
        &no_progress,
    )
    .await;

    assert!(
        matches!(result, Err(BinaryError::UrlRefused)),
        "got {result:?}"
    );
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

/// An installed engine at build 100 on Linux, with its vulkan runner.
fn installed_engine(platform: &Platform, user_data: &Path, meta: &str) -> PathBuf {
    let llama = platform.engine_dir(user_data);
    write(&llama.join("llama-server"), "x");
    write(&llama.join("libggml-vulkan.so"), "x");
    write(&llama.join("engine.json"), meta);
    llama
}

/// The build tag recorded in a folder's engine.json.
fn tag_in(llama: &Path) -> Option<String> {
    draggy_engine::binary_manager::read_engine_meta(llama)
        .get("tag")
        .and_then(|v| v.as_str())
        .map(str::to_owned)
}

/// The engine folder's siblings, by suffix: what a swap or a download left beside it.
fn left_beside(llama: &Path) -> Vec<String> {
    let name = llama.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let mut left: Vec<String> = fs::read_dir(llama.parent().expect("parent"))
        .expect("read parent")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
        .filter(|entry| entry != name && entry.starts_with(name))
        .collect();
    left.sort();
    left
}

fn update_kit<'a>(
    runner: &'a ScriptedRunner,
    net: &'a FakeNet,
    extract: &'a FakeExtract,
    policy: &'a Mutex<UrlPolicy>,
    clock: &'a (dyn Fn() -> i64 + Sync),
) -> Toolkit<'a, ScriptedRunner, FakeNet, FakeExtract> {
    toolkit(runner, net, extract, policy, clock)
}

/// The shell's answer to "may this check install": the switch is on and no server runs from the engine folder.
fn may() -> std::future::Ready<bool> {
    std::future::ready(true)
}

/// The switch is off, or a server runs from the engine folder.
fn may_not() -> std::future::Ready<bool> {
    std::future::ready(false)
}

const STARTS: &[(&str, bool, &str)] = &[(
    "--version",
    true,
    "version: 0.25.1 (build 200, commit abc)\n",
)];

#[tokio::test]
async fn an_update_swaps_the_newest_settled_build_in_and_deletes_the_old_one() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let listing = releases(&[
        release(
            "b300",
            1,
            now(),
            &["llama-b300-bin-ubuntu-vulkan-x64.tar.gz"],
        ),
        release(
            "b200",
            4,
            now(),
            &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
        ),
        release(
            "b150",
            9,
            now(),
            &["llama-b150-bin-ubuntu-vulkan-x64.tar.gz"],
        ),
    ]);
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&listing, b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server", "libggml-vulkan.so"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        now(),
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "vulkan".to_owned()
        })
    );
    assert_eq!(tag_in(&llama).as_deref(), Some("b200"));
    assert!(llama.join("llama-server").exists());
    assert_eq!(left_beside(&llama), Vec::<String>::new());
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);

    let again = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        true,
        may,
        now(),
    )
    .await;
    assert_eq!(
        again.ok(),
        Some(UpdateStatus::Current {
            tag: Some("b200".to_owned())
        })
    );
    let fresh = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        now(),
    )
    .await;
    assert_eq!(fresh.ok(), Some(UpdateStatus::Recent));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
}

/// An engine at b100 on Linux and a release list whose newest settled Vulkan build is b200.
fn b200_waits(user_data: &Path) -> (Platform, PathBuf, FakeNet) {
    let platform = linux();
    let llama = installed_engine(&platform, user_data, r#"{"tag":"b100","variant":"vulkan"}"#);
    let listing = releases(&[release(
        "b200",
        4,
        now(),
        &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
    )]);
    (platform, llama, FakeNet::new(&listing, b"abc"))
}

const VULKAN_FILES: &[&str] = &["llama-server", "libggml-vulkan.so"];

#[tokio::test]
async fn with_the_switch_off_ten_launches_in_a_day_make_one_list_request() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let (platform, llama, net) = b200_waits(user_data.path());
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let extract = FakeExtract {
        files: VULKAN_FILES.to_vec(),
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    for launch in 0..10 {
        let at = now() + launch * 2 * HOUR_MS;
        let status = check_for_update(
            &kit,
            &platform,
            user_data.path(),
            8.0,
            false,
            false,
            may_not,
            at,
        )
        .await;
        assert_eq!(
            status.ok(),
            Some(UpdateStatus::Available {
                tag: "b200".to_owned()
            }),
            "launch {launch}"
        );
    }
    assert_eq!(net.texts.load(Ordering::Relaxed), 1);
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
    assert_eq!(tag_in(&llama).as_deref(), Some("b100"));
    assert_eq!(left_beside(&llama), Vec::<String>::new());

    // Three days on, the list is asked for again.
    let later = now() + 3 * 24 * HOUR_MS;
    check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may_not,
        later,
    )
    .await
    .expect("check");
    assert_eq!(net.texts.load(Ordering::Relaxed), 2);
}

#[tokio::test]
async fn with_a_server_running_ten_checks_make_one_list_request_and_the_first_free_one_installs() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let (platform, llama, net) = b200_waits(user_data.path());
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let extract = FakeExtract {
        files: VULKAN_FILES.to_vec(),
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    for check in 0..10 {
        let at = now() + check * 2 * HOUR_MS;
        let status = check_for_update(
            &kit,
            &platform,
            user_data.path(),
            8.0,
            false,
            false,
            may_not,
            at,
        )
        .await;
        assert_eq!(
            status.ok(),
            Some(UpdateStatus::Available {
                tag: "b200".to_owned()
            })
        );
    }
    assert_eq!(net.texts.load(Ordering::Relaxed), 1);
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);

    // The server stopped: the recorded build is installed without fetching the list again.
    let free = now() + 21 * HOUR_MS;
    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        free,
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "vulkan".to_owned()
        })
    );
    assert_eq!(net.texts.load(Ordering::Relaxed), 1);
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
    assert_eq!(tag_in(&llama).as_deref(), Some("b200"));
    assert_eq!(left_beside(&llama), Vec::<String>::new());
    let meta = draggy_engine::binary_manager::read_engine_meta(&llama);
    assert!(meta.get("available").is_none());
}

#[tokio::test]
async fn a_server_started_during_the_download_keeps_the_build_for_the_next_check() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let (platform, llama, net) = b200_waits(user_data.path());
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let extract = FakeExtract {
        files: VULKAN_FILES.to_vec(),
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    // Free when the check starts, a model running by the time the download is done.
    let asked = AtomicUsize::new(0);
    let started_meanwhile = || std::future::ready(asked.fetch_add(1, Ordering::Relaxed) == 0);
    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        started_meanwhile,
        now(),
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Available {
            tag: "b200".to_owned()
        })
    );
    assert_eq!(asked.load(Ordering::Relaxed), 2);
    assert_eq!(tag_in(&llama).as_deref(), Some("b100"));
    let stage = PathBuf::from(format!("{}.update-staging", llama.display()));
    assert!(stage.join("engine").join("llama-server").exists());
    assert!(!stage.join("_work").exists());
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);

    // The next check with no server swaps the kept build in, with no download and no list.
    let later = now() + HOUR_MS;
    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        later,
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "vulkan".to_owned()
        })
    );
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
    assert_eq!(net.texts.load(Ordering::Relaxed), 1);
    assert_eq!(tag_in(&llama).as_deref(), Some("b200"));
    assert_eq!(left_beside(&llama), Vec::<String>::new());
}

/// Write-protects the engine folder, so the swap moves it aside but cannot delete the files in it, as a held file does.
#[cfg(unix)]
fn hold_files(dir: &Path, held: bool) {
    use std::os::unix::fs::PermissionsExt;
    let mode = if held { 0o555 } else { 0o755 };
    fs::set_permissions(dir, fs::Permissions::from_mode(mode)).expect("set mode");
}

#[cfg(unix)]
#[tokio::test]
async fn an_old_engine_that_cannot_be_deleted_yet_does_not_fail_the_update() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let (platform, llama, net) = b200_waits(user_data.path());
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let extract = FakeExtract {
        files: VULKAN_FILES.to_vec(),
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);
    hold_files(&llama, true);

    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        now(),
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "vulkan".to_owned()
        })
    );
    let old = PathBuf::from(format!("{}.old", llama.display()));
    assert_eq!(tag_in(&llama).as_deref(), Some("b200"));
    assert!(old.exists());

    // Once the file is let go, the next check removes it.
    hold_files(&old, false);
    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        now(),
    )
    .await;
    assert_eq!(status.ok(), Some(UpdateStatus::Recent));
    assert_eq!(left_beside(&llama), Vec::<String>::new());
}

#[tokio::test]
async fn a_check_puts_back_an_engine_a_swap_left_in_the_old_folder_and_clears_a_cut_download() {
    // A quit between the swap's two renames leaves the engine in `llama.old`; one mid-download leaves the staging folder.
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = platform.engine_dir(user_data.path());
    let old = PathBuf::from(format!("{}.old", llama.display()));
    installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    fs::rename(&llama, &old).expect("move aside");
    write(
        &PathBuf::from(format!("{}.update-staging", llama.display())).join("partial.tar.gz"),
        "ab",
    );
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&releases(&[]), b"abc");
    let extract = FakeExtract { files: vec![] };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        true,
        may_not,
        now(),
    )
    .await;
    assert_eq!(status.ok(), Some(UpdateStatus::Current { tag: None }));
    assert_eq!(tag_in(&llama).as_deref(), Some("b100"));
    assert_eq!(left_beside(&llama), Vec::<String>::new());
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn an_update_without_a_published_checksum_is_never_downloaded() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let unchecked = release(
        "b200",
        4,
        now(),
        &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
    )
    .replace(&format!(r#","digest":"{ABC_SHA256}""#), "");
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&releases(&[unchecked]), b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server", "libggml-vulkan.so"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        true,
        may,
        now(),
    )
    .await;
    assert_eq!(status.ok(), Some(UpdateStatus::Current { tag: None }));
    assert_eq!(tag_in(&llama).as_deref(), Some("b100"));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_recent_check_is_not_repeated_unless_forced() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let listing = releases(&[release(
        "b100",
        5,
        now(),
        &["llama-b100-bin-ubuntu-vulkan-x64.tar.gz"],
    )]);
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&listing, b"abc");
    let extract = FakeExtract { files: vec![] };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    assert_eq!(
        check_for_update(
            &kit,
            &platform,
            user_data.path(),
            8.0,
            false,
            false,
            may,
            now()
        )
        .await
        .ok(),
        Some(UpdateStatus::Current {
            tag: Some("b100".to_owned())
        })
    );
    assert_eq!(
        check_for_update(
            &kit,
            &platform,
            user_data.path(),
            8.0,
            false,
            false,
            may,
            now()
        )
        .await
        .ok(),
        Some(UpdateStatus::Recent)
    );
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_build_that_will_not_start_is_never_staged_and_is_remembered() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let listing = releases(&[release(
        "b200",
        4,
        now(),
        &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
    )]);
    // The staged server is the only one under the staging folder, so only it fails.
    let runner = ScriptedRunner::new(vec![
        ("update-staging", false, ""),
        (
            "--version",
            true,
            "version: 0.25.1 (build 100, commit abc)\n",
        ),
    ]);
    let net = FakeNet::new(&listing, b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server", "libggml-vulkan.so"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);

    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        false,
        may,
        now(),
    )
    .await;
    assert!(
        matches!(status, Ok(UpdateStatus::Failed { ref error, .. }) if error.contains("does not start")),
        "got {status:?}"
    );
    assert_eq!(tag_in(&llama).as_deref(), Some("b100"));
    let meta = draggy_engine::binary_manager::read_engine_meta(&llama);
    assert_eq!(
        meta.get("failedTags")
            .and_then(|v| v.as_array())
            .map(Vec::len),
        Some(1)
    );

    let again = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        true,
        may,
        now(),
    )
    .await;
    assert_eq!(again.ok(), Some(UpdateStatus::Current { tag: None }));
}

#[tokio::test]
async fn a_vulkan_engine_on_an_nvidia_card_gets_the_newer_vulkan_build_not_cuda() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let listing = releases(&[release(
        "b200",
        4,
        now(),
        &[
            "llama-b200-bin-ubuntu-cuda-12.4-x64.tar.gz",
            "cudart-llama-b200-bin-ubuntu-cuda-12.4-x64.tar.gz",
            "llama-b200-bin-ubuntu-vulkan-x64.tar.gz",
        ],
    )]);
    let runner = ScriptedRunner::new(vec![
        ("nvidia-smi", true, "8.6, 550.10\n"),
        (
            "--version",
            true,
            "version: 0.25.1 (build 200, commit abc)\n",
        ),
    ]);
    let net = FakeNet::new(&listing, b"abc");
    let status = check_once(&platform, user_data.path(), &runner, &net, true).await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "vulkan".to_owned()
        })
    );
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
    assert_eq!(tag_in(&llama).as_deref(), Some("b200"));
}

#[tokio::test]
async fn a_linux_rocm_engine_gets_the_newer_rocm_build() {
    // A new install on an AMD card gets Vulkan; a folder that already holds ROCm keeps it.
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = platform.engine_dir(user_data.path());
    write(&llama.join("llama-server"), "x");
    write(&llama.join("libggml-hip.so"), "x");
    write(
        &llama.join("engine.json"),
        r#"{"tag":"b100","variant":"rocm-7.1"}"#,
    );
    let listing = releases(&[release(
        "b200",
        4,
        now(),
        &[
            "llama-b200-bin-ubuntu-rocm-7.1-x64.tar.gz",
            "llama-b200-bin-ubuntu-vulkan-x64.tar.gz",
        ],
    )]);
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&listing, b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server", "libggml-hip.so"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);
    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        16.0,
        false,
        true,
        may,
        now(),
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "rocm-7.1".to_owned()
        })
    );
    assert!(llama.join("libggml-hip.so").exists());
    assert!(!llama.join("libggml-vulkan.so").exists());
}

/// A check against one release list with the vulkan files unpacked, at build 100 on Linux.
async fn check_once(
    platform: &Platform,
    user_data: &Path,
    runner: &ScriptedRunner,
    net: &FakeNet,
    nvidia: bool,
) -> Result<UpdateStatus, BinaryError> {
    let extract = FakeExtract {
        files: vec!["llama-server", "libggml-vulkan.so", "libggml-cuda.so"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(runner, net, &extract, &policy, &clock);
    check_for_update(&kit, platform, user_data, 8.0, nvidia, true, may, now()).await
}

#[tokio::test]
async fn a_release_without_the_installed_kind_of_build_is_skipped() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"cuda-12.4"}"#,
    );
    // b200's CUDA job failed upstream, so only its Vulkan build exists; b150 still has CUDA.
    let listing = releases(&[
        release(
            "b200",
            4,
            now(),
            &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
        ),
        release(
            "b150",
            5,
            now(),
            &[
                "llama-b150-bin-ubuntu-cuda-12.4-x64.tar.gz",
                "cudart-llama-b150-bin-ubuntu-cuda-12.4-x64.tar.gz",
            ],
        ),
    ]);
    let runner = ScriptedRunner::new(vec![
        ("nvidia-smi", true, "8.6, 550.10\n"),
        (
            "--version",
            true,
            "version: 0.25.1 (build 150, commit abc)\n",
        ),
    ]);
    let net = FakeNet::new(&listing, b"abc");
    let status = check_once(&platform, user_data.path(), &runner, &net, true).await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b150".to_owned(),
            variant: "cuda-12.4".to_owned()
        })
    );
}

#[tokio::test]
async fn a_file_replaced_on_a_settled_release_waits_three_days_too() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let yesterday = chrono_like(now() - 24 * 3600 * 1000);
    let entry = release(
        "b200",
        9,
        now(),
        &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
    );
    let replaced = entry.replace(
        r#""updated_at":"#,
        &format!(r#""updated_at":"{yesterday}","old_updated_at":"#),
    );
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&releases(&[replaced]), b"abc");
    let status = check_once(&platform, user_data.path(), &runner, &net, false).await;
    assert_eq!(status.ok(), Some(UpdateStatus::Current { tag: None }));
    assert_eq!(tag_in(&llama).as_deref(), Some("b100"));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_build_served_from_outside_the_llama_cpp_releases_is_never_downloaded() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let elsewhere = release(
        "b200",
        4,
        now(),
        &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
    )
    .replace(
        "github.com/ggml-org/llama.cpp/",
        "github.com/someone/llama.cpp/",
    );
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let net = FakeNet::new(&releases(&[elsewhere]), b"abc");
    let status = check_once(&platform, user_data.path(), &runner, &net, false).await;
    assert_eq!(status.ok(), Some(UpdateStatus::Current { tag: None }));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_change_to_engine_json_during_the_check_is_kept() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let listing = releases(&[release(
        "b200",
        4,
        now(),
        &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
    )]);
    let runner = ScriptedRunner::new(STARTS.to_vec());
    let mut net = FakeNet::new(&listing, b"abc");
    let meta_file = llama.join("engine.json");
    net.on_list = Some(Box::new(move || {
        write(
            &meta_file,
            r#"{"tag":"b100","variant":"vulkan","failedTags":["b200"]}"#,
        );
    }));
    let status = check_once(&platform, user_data.path(), &runner, &net, false).await;
    assert_eq!(status.ok(), Some(UpdateStatus::Current { tag: None }));
    let meta = draggy_engine::binary_manager::read_engine_meta(&llama);
    assert_eq!(meta.get("failedTags"), Some(&serde_json::json!(["b200"])));
    assert!(meta.get("lastCheck").is_some());
}

/// A runner that write-protects the engine's parent folder for a moment when the staged build is probed, as
/// antivirus holding the new files does on Windows.
#[cfg(unix)]
struct HeldFolderRunner {
    inner: ScriptedRunner,
    folder: PathBuf,
}

#[cfg(unix)]
impl CommandRunner for HeldFolderRunner {
    async fn run(&self, spec: ProcessSpec) -> Option<CommandOutput> {
        use std::os::unix::fs::PermissionsExt;
        if spec.program.to_string_lossy().contains("update-staging") {
            fs::set_permissions(&self.folder, fs::Permissions::from_mode(0o555)).expect("hold");
            let folder = self.folder.clone();
            thread::spawn(move || {
                thread::sleep(Duration::from_millis(60));
                fs::set_permissions(&folder, fs::Permissions::from_mode(0o755)).expect("release");
            });
        }
        self.inner.run(spec).await
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_build_still_moves_into_place_when_its_folder_is_briefly_held() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let llama = installed_engine(
        &platform,
        user_data.path(),
        r#"{"tag":"b100","variant":"vulkan"}"#,
    );
    let listing = releases(&[release(
        "b200",
        4,
        now(),
        &["llama-b200-bin-ubuntu-vulkan-x64.tar.gz"],
    )]);
    let runner = HeldFolderRunner {
        inner: ScriptedRunner::new(STARTS.to_vec()),
        folder: llama.parent().expect("parent").to_path_buf(),
    };
    let net = FakeNet::new(&listing, b"abc");
    let extract = FakeExtract {
        files: vec!["llama-server", "libggml-vulkan.so"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = Toolkit {
        runner: &runner,
        downloader: &net,
        extractor: &extract,
        policy: &policy,
        clock: &clock,
    };
    let status = check_for_update(
        &kit,
        &platform,
        user_data.path(),
        8.0,
        false,
        true,
        may,
        now(),
    )
    .await;
    assert_eq!(
        status.ok(),
        Some(UpdateStatus::Installed {
            tag: "b200".to_owned(),
            variant: "vulkan".to_owned()
        })
    );
}

#[tokio::test]
async fn an_update_check_without_an_engine_does_nothing() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = linux();
    let runner = ScriptedRunner::new(vec![]);
    let net = FakeNet::new("", b"");
    let extract = FakeExtract { files: vec![] };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = update_kit(&runner, &net, &extract, &policy, &clock);
    assert_eq!(
        check_for_update(
            &kit,
            &platform,
            user_data.path(),
            0.0,
            false,
            false,
            may,
            now()
        )
        .await
        .ok(),
        Some(UpdateStatus::NoEngine)
    );
}

#[tokio::test]
async fn the_version_probe_reads_the_build_and_reports_a_crash() {
    let runner = ScriptedRunner::new(vec![
        (
            "ok-engine",
            true,
            "version: 0.25.1 (build 42, commit abc)\n",
        ),
        ("bad-engine", false, ""),
    ]);
    let good = probe_engine(&runner, Path::new("/x/ok-engine"), &[]).await;
    assert!(good.ok);
    assert_eq!(good.build, 42);
    let bad = probe_engine(&runner, Path::new("/x/bad-engine"), &[]).await;
    assert!(!bad.ok);
    assert_eq!(bad.build, 0);
}

struct FakeBenchWriter;

impl Bench for FakeBenchWriter {
    fn write_temp(&self, _file: &Path, _size: u64, cancel: &CancelToken) -> Result<(), BenchError> {
        // Waits for the cancel, as a long write does.
        while !cancel.is_cancelled() {
            thread::sleep(Duration::from_millis(5));
        }
        Err(BenchError::Cancelled)
    }

    fn measure(
        &self,
        _file: &Path,
        _size: u64,
        _cancel: &CancelToken,
        _ctx: &BenchContext<'_>,
    ) -> Result<BenchSummary, BenchError> {
        Err(BenchError::Cancelled)
    }
}

struct Registry;

impl CommandRunner for Registry {
    async fn run(&self, spec: ProcessSpec) -> Option<CommandOutput> {
        let key = spec.args.get(1).cloned().unwrap_or_default();
        let stdout = if key.ends_with("MountedDevices") {
            "    \\DosDevices\\D:    REG_BINARY    0102030405060708090a\n".to_owned()
        } else if key.ends_with("disk\\Enum") {
            "    0    REG_SZ    SCSI\\Disk&Ven_NVMe&Prod_SAMSUNG_MZVL21T0\\4&abc\n".to_owned()
        } else {
            "    VerifiedAndReputablePolicyState    REG_DWORD    0x1\n".to_owned()
        };
        Some(CommandOutput {
            success: true,
            stdout,
            stderr: String::new(),
        })
    }
}

#[test]
fn a_second_benchmark_is_refused_while_one_runs_and_a_cancel_stops_the_first() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let runner = Registry;
    let volumes = |_: &str| {
        Some(draggy_engine::hardware_probe::Space {
            size_bytes: 1 << 40,
            free_bytes: 1 << 40,
        })
    };
    let probe = HardwareProbe::new(
        Os::Windows,
        "C:\\Users\\me",
        PathBuf::from("reg.exe"),
        user_data.path(),
        &runner,
        &volumes,
    );
    let writer = FakeBenchWriter;

    thread::scope(|scope| {
        let first = scope.spawn(|| {
            let clock = || 0.0_f64;
            let random = || 0.5;
            let progress = |_: Progress| {};
            let ctx = BenchContext {
                now: &clock,
                random: &random,
                progress: &progress,
            };
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("runtime");
            runtime.block_on(probe.run_benchmark(&writer, "D:\\", 1.0, "first", &ctx))
        });
        // Give the first run time to reach its long write.
        thread::sleep(Duration::from_millis(150));
        let clock = || 0.0_f64;
        let random = || 0.5;
        let progress = |_: Progress| {};
        let ctx = BenchContext {
            now: &clock,
            random: &random,
            progress: &progress,
        };
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("runtime");
        let second = runtime.block_on(probe.run_benchmark(&writer, "D:\\", 1.0, "second", &ctx));
        assert_eq!(second, BenchRun::Refused("busy"));
        assert!(probe.cancel_benchmark());
        assert_eq!(first.join().ok(), Some(BenchRun::Cancelled));
    });
    assert!(!probe.cancel_benchmark());
}

#[test]
fn an_expired_or_unknown_benchmark_is_not_listed() {
    let user_data = tempfile::tempdir().expect("temp dir");
    fs::write(
        user_data.path().join("disk-bench.json"),
        r#"{"volume:D":{"at":1000}}"#,
    )
    .expect("cache");
    let runner = Registry;
    let volumes = |_: &str| None;
    let probe = HardwareProbe::new(
        Os::Windows,
        "C:\\",
        PathBuf::from("reg.exe"),
        user_data.path(),
        &runner,
        &volumes,
    );
    assert!(probe.benchmarks(1000.0).contains_key("volume:D"));
    assert!(
        probe
            .benchmarks(1000.0 + 30.0 * 24.0 * 3600.0 * 1000.0 + 1.0)
            .is_empty()
    );
}

struct Files2(HashMap<String, String>);

impl Files2 {
    /// A path is the same entry whichever separator the platform wrote it with.
    fn find(&self, path: &Path) -> Option<&String> {
        let slashed = |p: &str| p.replace(std::path::MAIN_SEPARATOR, "/");
        let wanted = slashed(&path.to_string_lossy());
        self.0
            .iter()
            .find_map(|(key, value)| (slashed(key) == wanted).then_some(value))
    }
}

impl Files for Files2 {
    fn read_text(&self, path: &Path) -> Option<String> {
        self.find(path).cloned()
    }

    fn list_dir(&self, path: &Path) -> Option<Vec<String>> {
        if path == Path::new("/sys/class/drm") {
            return Some(vec!["card0".to_owned(), "renderD128".to_owned()]);
        }
        None
    }

    fn exists(&self, path: &Path) -> bool {
        self.find(path).is_some()
    }
}

#[tokio::test]
async fn video_memory_asks_nvidia_smi_first_then_the_platform() {
    let host = VideoHost {
        os: Os::Linux,
        arch: Arch::X64,
        total_memory_bytes: 0,
        system_root: PathBuf::from("/"),
    };
    let nvidia = ScriptedRunner::new(vec![("nvidia-smi", true, "8192\n")]);
    let no_files = Files2(HashMap::new());
    assert_eq!(detect_video_memory_gb(&host, &nvidia, &no_files).await, 8.0);

    let amd = Files2(HashMap::from([(
        "/sys/class/drm/card0/device/mem_info_vram_total".to_owned(),
        "17179869184\n".to_owned(),
    )]));
    let nothing = ScriptedRunner::new(vec![]);
    assert_eq!(detect_video_memory_gb(&host, &nothing, &amd).await, 16.0);

    let rocm = ScriptedRunner::new(vec![(
        "rocm-smi",
        true,
        "GPU[0] : VRAM Total (B): 8589934592\n",
    )]);
    assert_eq!(detect_video_memory_gb(&host, &rocm, &no_files).await, 8.0);
}

#[tokio::test]
async fn video_memory_on_windows_reads_the_display_class_when_nvidia_is_absent() {
    let host = VideoHost {
        os: Os::Windows,
        arch: Arch::X64,
        total_memory_bytes: 0,
        system_root: PathBuf::from("C:\\Windows"),
    };
    let runner = ScriptedRunner::new(vec![(
        "reg.exe",
        true,
        "    HardwareInformation.qwMemorySize    REG_QWORD    0x200000000\n",
    )]);
    assert_eq!(
        detect_video_memory_gb(&host, &runner, &Files2(HashMap::new())).await,
        8.0
    );
}

#[tokio::test]
async fn an_apple_silicon_mac_budgets_from_the_wired_limit() {
    let host = VideoHost {
        os: Os::MacOs,
        arch: Arch::Arm64,
        total_memory_bytes: 16 * 1024 * 1024 * 1024,
        system_root: PathBuf::from("/"),
    };
    let runner = ScriptedRunner::new(vec![("iogpu.wired_limit_mb", true, "12288\n")]);
    assert_eq!(
        detect_video_memory_gb(&host, &runner, &Files2(HashMap::new())).await,
        12.0
    );
    let unset = ScriptedRunner::new(vec![]);
    let budget = detect_video_memory_gb(&host, &unset, &Files2(HashMap::new())).await;
    assert!((budget - 10.72).abs() < 1e-9);
}

#[tokio::test]
async fn cpu_topology_reads_mac_counts_and_falls_back_on_linux_without_sysfs() {
    let mac = ScriptedRunner::new(vec![
        ("hw.physicalcpu", true, "8\n"),
        ("hw.logicalcpu", true, "8\n"),
        ("hw.perflevel0.physicalcpu", true, "4\n"),
    ]);
    assert_eq!(
        mac_topology(&mac).await,
        Some(CpuTopology {
            logical: 8,
            physical: 8,
            performance: 4
        })
    );
    let fallback = detect(
        Os::Linux,
        &ScriptedRunner::new(vec![]),
        &Files2(HashMap::new()),
        "",
        12,
    )
    .await;
    assert_eq!(
        fallback,
        CpuTopology {
            logical: 12,
            physical: 6,
            performance: 6
        }
    );
}

#[tokio::test]
async fn the_system_tar_unpacks_a_real_archive() {
    use draggy_engine::binary_manager::TarExtractor;
    use draggy_engine::command::ProcessRunner;

    let work = tempfile::tempdir().expect("temp dir");
    let source = work.path().join("src");
    write(&source.join("llama-server"), "server");
    let archive = work.path().join("engine.tar.gz");
    let runner = ProcessRunner;
    let made = runner
        .run(ProcessSpec::new(
            "tar",
            &[
                "-czf",
                &archive.to_string_lossy(),
                "-C",
                &source.to_string_lossy(),
                "llama-server",
            ],
            Duration::from_secs(60),
        ))
        .await;
    if !made.is_some_and(|output| output.success) {
        // Without a tar on this machine there is nothing to check.
        return;
    }
    let dest = work.path().join("out");
    let platform = linux();
    let extractor = TarExtractor::for_platform(&runner, &platform);
    extractor.extract(&archive, &dest).await.expect("extract");
    assert_eq!(
        fs::read_to_string(dest.join("llama-server")).expect("unpacked server"),
        "server"
    );
}

#[test]
fn only_the_engine_in_user_data_is_found() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let local = tempfile::tempdir().expect("temp dir");
    let on_path = tempfile::tempdir().expect("temp dir");
    let ollama = local
        .path()
        .join("Programs")
        .join("Ollama")
        .join("lib")
        .join("ollama");
    write(&ollama.join("llama-server.exe"), "x");
    write(
        &local
            .path()
            .join("Programs")
            .join("llama.cpp")
            .join("llama-server.exe"),
        "x",
    );
    write(&on_path.path().join("llama-server.exe"), "x");
    let platform = windows_with(local.path(), &on_path.path().to_string_lossy());
    assert_eq!(find_llama_binary(&platform, user_data.path()), None);

    let llama = platform.engine_dir(user_data.path());
    write(&llama.join("llama-server.exe"), "x");
    assert_eq!(
        find_llama_binary(&platform, user_data.path()),
        Some(llama.join("llama-server.exe"))
    );
}

/// A folder on PATH holding a llama-server beside its own libraries, as Homebrew or an unpacked release leaves one.
fn server_on_path(dir: &Path, library: &str) -> String {
    write(&dir.join("llama-server"), "x");
    write(&dir.join(library), "x");
    dir.to_string_lossy().into_owned()
}

/// A model start on Linux without a GPU, installing with `net` when no engine is found.
async fn start_with(net: &FakeNet, user_data: &Path) -> Result<PathBuf, SetupFailure> {
    start_on(&linux(), net, user_data).await
}

async fn start_on(
    platform: &Platform,
    net: &FakeNet,
    user_data: &Path,
) -> Result<PathBuf, SetupFailure> {
    let runner = ScriptedRunner::new(vec![]);
    let extract = FakeExtract {
        files: vec!["llama-server"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, net, &extract, &policy, &clock);
    server_for_start(platform, user_data, false, |_| {
        ensure_engine_ready(&kit, platform, user_data, 0.0, false, &no_progress)
    })
    .await
}

fn settled_listing() -> String {
    releases(&[release(
        "b500",
        10,
        now(),
        &[&format!("llama-b500{LINUX_CPU}")],
    )])
}

#[tokio::test]
async fn a_model_start_installs_a_missing_engine_then_starts_it() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = linux().engine_dir(user_data.path());
    let net = FakeNet::new(&settled_listing(), b"abc");

    let started = start_with(&net, user_data.path()).await;

    assert_eq!(started, Ok(llama.join("llama-server")));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
    let meta = read_engine_meta(&llama);
    assert_eq!(meta.get("tag").and_then(|v| v.as_str()), Some("b500"));
    assert!(!PathBuf::from(format!("{}.staging", llama.display())).exists());
}

#[tokio::test]
async fn a_model_start_with_the_engine_in_place_makes_no_request() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = linux().engine_dir(user_data.path());
    write(&llama.join("llama-server"), "x");
    let net = FakeNet::new(&settled_listing(), b"abc");

    let started = start_with(&net, user_data.path()).await;

    assert_eq!(started, Ok(llama.join("llama-server")));
    assert_eq!(net.texts.load(Ordering::Relaxed), 0);
    assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
}

#[tokio::test]
async fn a_model_start_that_cannot_install_says_why_and_leaves_no_engine() {
    let wrong_sum = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    let cases = [
        (String::new(), "unreachable"),
        (
            releases(&[release_at(
                "b500",
                now() - 10 * 24 * HOUR_MS,
                &[&format!("llama-b500{LINUX_CPU}")],
                Some(wrong_sum),
            )]),
            "checksum",
        ),
        (
            releases(&[release(
                "b500",
                1,
                now(),
                &[&format!("llama-b500{LINUX_CPU}")],
            )]),
            "no-release",
        ),
    ];
    for (listing, cause) in cases {
        let user_data = tempfile::tempdir().expect("temp dir");
        let net = FakeNet::new(&listing, b"abc");

        let started = start_with(&net, user_data.path()).await;

        assert_eq!(started.map_err(|f| f.cause), Err(cause));
        let llama = linux().engine_dir(user_data.path());
        assert!(!llama.join("llama-server").exists(), "{cause}");
    }
}

#[tokio::test]
async fn two_model_starts_at_once_share_one_download() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = linux().engine_dir(user_data.path());
    let net = FakeNet::new(&settled_listing(), b"abc");

    let (first, second) = tokio::join!(
        start_with(&net, user_data.path()),
        start_with(&net, user_data.path())
    );

    assert_eq!(first, Ok(llama.join("llama-server")));
    assert_eq!(second, Ok(llama.join("llama-server")));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_model_start_cut_off_mid_download_leaves_nothing_installed_and_the_next_one_works() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = linux().engine_dir(user_data.path());
    let mut stalled = FakeNet::new(&settled_listing(), b"abc");
    stalled.hangs = true;

    let cut = tokio::time::timeout(
        Duration::from_millis(200),
        start_with(&stalled, user_data.path()),
    )
    .await;

    assert!(cut.is_err(), "the stalled download should still be running");
    assert_eq!(stalled.downloads.load(Ordering::Relaxed), 1);
    assert!(!llama.exists());

    let net = FakeNet::new(&settled_listing(), b"abc");
    let started = start_with(&net, user_data.path()).await;

    assert_eq!(started, Ok(llama.join("llama-server")));
    assert_eq!(
        read_engine_meta(&llama).get("tag").and_then(|v| v.as_str()),
        Some("b500")
    );
    assert!(!PathBuf::from(format!("{}.staging", llama.display())).exists());
}

/// A model start on a Windows PC with an AMD card and no NVIDIA driver, as the app runs it, with no server running.
async fn start_on_windows(net: &FakeNet, user_data: &Path) -> Result<PathBuf, SetupFailure> {
    start_on_windows_with_path(net, user_data, "").await
}

async fn start_on_windows_with_path(
    net: &FakeNet,
    user_data: &Path,
    path: &str,
) -> Result<PathBuf, SetupFailure> {
    let local = tempfile::tempdir().expect("temp dir");
    let platform = windows_with(local.path(), path);
    let runner = ScriptedRunner::new(vec![]);
    let extract = FakeExtract {
        files: vec!["llama-server.exe", "ggml-vulkan.dll"],
    };
    let policy = Mutex::new(UrlPolicy::new());
    let clock = || now();
    let kit = toolkit(&runner, net, &extract, &policy, &clock);
    server_for_start(&platform, user_data, false, |_| {
        ensure_engine_ready(&kit, &platform, user_data, 20.0, false, &no_progress)
    })
    .await
}

/// The app's engine folder as an earlier install left it: the server, one backend and `engine.json`.
fn engine_left_by(llama: &Path, server: &str, backend: &str, variant: &str) {
    write(&llama.join(server), "x");
    write(&llama.join(backend), "x");
    write(
        &llama.join("engine.json"),
        &format!(r#"{{"tag":"b400","variant":"{variant}"}}"#),
    );
}

fn windows_listing(age_days: i64) -> String {
    releases(&[release(
        "b500",
        age_days,
        now(),
        &[
            "llama-b500-bin-win-rocm-10.0-x64.zip",
            "llama-b500-bin-win-vulkan-x64.zip",
        ],
    )])
}

#[tokio::test]
async fn a_model_start_replaces_a_rocm_engine_on_windows_with_vulkan() {
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = windows_with(user_data.path(), "").engine_dir(user_data.path());
    engine_left_by(&llama, "llama-server.exe", "ggml-hip.dll", "rocm-10.0");
    let net = FakeNet::new(&windows_listing(10), b"abc");

    let started = start_on_windows(&net, user_data.path()).await;

    assert_eq!(started, Ok(llama.join("llama-server.exe")));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
    let meta = read_engine_meta(&llama);
    assert_eq!(meta.get("variant").and_then(|v| v.as_str()), Some("vulkan"));
    assert!(llama.join("ggml-vulkan.dll").exists());
    assert!(!llama.join("ggml-hip.dll").exists());
}

#[tokio::test]
async fn a_model_start_keeps_the_rocm_engine_when_vulkan_cannot_be_fetched() {
    // Offline, then a release younger than three days.
    for listing in [String::new(), windows_listing(1)] {
        let user_data = tempfile::tempdir().expect("temp dir");
        let llama = windows_with(user_data.path(), "").engine_dir(user_data.path());
        engine_left_by(&llama, "llama-server.exe", "ggml-hip.dll", "rocm-10.0");
        let net = FakeNet::new(&listing, b"abc");

        let started = start_on_windows(&net, user_data.path()).await;

        assert_eq!(started, Ok(llama.join("llama-server.exe")));
        assert_eq!(net.downloads.load(Ordering::Relaxed), 0);
        assert!(llama.join("ggml-hip.dll").exists());
        let meta = read_engine_meta(&llama);
        assert_eq!(
            meta.get("variant").and_then(|v| v.as_str()),
            Some("rocm-10.0")
        );
    }
}

#[tokio::test]
async fn a_model_start_on_an_engine_the_repair_does_not_concern_makes_no_request() {
    let cases = [
        ("vulkan", "ggml-vulkan.dll"),
        ("cuda-12.4", "ggml-cuda.dll"),
        ("cpu", "ggml-cpu.dll"),
    ];
    for (variant, backend) in cases {
        let user_data = tempfile::tempdir().expect("temp dir");
        let llama = windows_with(user_data.path(), "").engine_dir(user_data.path());
        engine_left_by(&llama, "llama-server.exe", backend, variant);
        let net = FakeNet::new(&windows_listing(10), b"abc");

        let started = start_on_windows(&net, user_data.path()).await;

        assert_eq!(started, Ok(llama.join("llama-server.exe")), "{variant}");
        assert_eq!(net.texts.load(Ordering::Relaxed), 0, "{variant}");
    }

    // Linux ROCm builds use the card when AMD's runtime is installed, so they stay.
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = linux().engine_dir(user_data.path());
    engine_left_by(&llama, "llama-server", "libggml-hip.so", "rocm-10.0");

    let started = server_for_start(&linux(), user_data.path(), false, |_| async {
        panic!("a Linux ROCm engine was set up again")
    })
    .await;

    assert_eq!(started, Ok(llama.join("llama-server")));
}

#[tokio::test]
async fn a_rocm_engine_is_not_replaced_while_its_server_runs() {
    // Windows refuses to move a folder whose server is running, so a repair then would download for nothing.
    let user_data = tempfile::tempdir().expect("temp dir");
    let local = tempfile::tempdir().expect("temp dir");
    let platform = windows_with(local.path(), "");
    let llama = platform.engine_dir(user_data.path());
    engine_left_by(&llama, "llama-server.exe", "ggml-hip.dll", "rocm-10.0");

    let started = server_for_start(&platform, user_data.path(), true, |_| async {
        panic!("a repair started while the server runs")
    })
    .await;

    assert_eq!(started, Ok(llama.join("llama-server.exe")));
}

#[tokio::test]
async fn a_model_start_says_why_it_installs() {
    let local = tempfile::tempdir().expect("temp dir");
    let platform = windows_with(local.path(), "");
    let reason = |user_data: PathBuf| {
        let platform = &platform;
        async move {
            let seen = Mutex::new("");
            let _ = server_for_start(platform, &user_data, false, |why| {
                *seen.lock().expect("lock") = why;
                async {
                    SetupOutcome::NotReady(SetupFailure {
                        error: "offline".to_owned(),
                        cause: "unreachable",
                    })
                }
            })
            .await;
            seen.into_inner().expect("lock")
        }
    };

    let empty = tempfile::tempdir().expect("temp dir");
    assert_eq!(
        reason(empty.path().to_path_buf()).await,
        "found no engine; installing it"
    );
    let interrupted = tempfile::tempdir().expect("temp dir");
    let llama = platform.engine_dir(interrupted.path());
    write(
        &PathBuf::from(format!("{}.old", llama.display())).join("llama-server.exe"),
        "x",
    );
    assert_eq!(
        reason(interrupted.path().to_path_buf()).await,
        "found the engine an interrupted update left aside; putting it back"
    );
    let rocm = tempfile::tempdir().expect("temp dir");
    engine_left_by(
        &platform.engine_dir(rocm.path()),
        "llama-server.exe",
        "ggml-hip.dll",
        "rocm-10.0",
    );
    assert_eq!(
        reason(rocm.path().to_path_buf()).await,
        "replacing the Windows ROCm engine with the Vulkan build"
    );
}

#[tokio::test]
async fn a_model_start_downloads_draggys_engine_rather_than_use_one_on_path() {
    let on_path = tempfile::tempdir().expect("temp dir");
    let path = server_on_path(on_path.path(), "libggml-base.so");
    let platform = Platform::new(Os::Linux, Arch::X64, Env::new([("PATH", path.as_str())]));
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = platform.engine_dir(user_data.path());
    let net = FakeNet::new(&settled_listing(), b"abc");

    let started = start_on(&platform, &net, user_data.path()).await;

    assert_eq!(started, Ok(llama.join("llama-server")));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
    let meta = read_engine_meta(&llama);
    assert_eq!(meta.get("tag").and_then(|v| v.as_str()), Some("b500"));

    let texts = net.texts.load(Ordering::Relaxed);
    let again = start_on(&platform, &net, user_data.path()).await;
    assert_eq!(again, Ok(llama.join("llama-server")));
    assert_eq!(net.texts.load(Ordering::Relaxed), texts);
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
}

#[tokio::test]
async fn a_mac_that_ran_homebrews_llama_server_moves_to_draggys_engine() {
    let brew = tempfile::tempdir().expect("temp dir");
    let path = server_on_path(brew.path(), "libggml-base.dylib");
    let platform = Platform::new(Os::MacOs, Arch::Arm64, Env::new([("PATH", path.as_str())]));
    let user_data = tempfile::tempdir().expect("temp dir");
    let own = platform.engine_dir(user_data.path()).join("llama-server");
    let seen = Mutex::new("");

    let offline = server_for_start(&platform, user_data.path(), false, |why| {
        *seen.lock().expect("lock") = why;
        async {
            SetupOutcome::NotReady(SetupFailure {
                error: "offline".to_owned(),
                cause: "unreachable",
            })
        }
    })
    .await;
    assert_eq!(offline.map_err(|f| f.cause), Err("unreachable"));
    assert_eq!(
        *seen.lock().expect("lock"),
        "found no engine; installing it"
    );

    let online = server_for_start(&platform, user_data.path(), false, |_| async {
        write(&own, "x");
        SetupOutcome::Ready {
            binary_path: own.clone(),
            runner_type: "metal",
        }
    })
    .await;
    assert_eq!(online, Ok(own.clone()));
    assert!(brew.path().join("llama-server").exists());
}

#[tokio::test]
async fn a_rocm_repair_downloads_vulkan_and_never_adopts_a_server_on_path() {
    let on_path = tempfile::tempdir().expect("temp dir");
    write(&on_path.path().join("llama-server.exe"), "x");
    write(&on_path.path().join("ggml-base.dll"), "x");
    write(&on_path.path().join("vulkan").join("ggml-vulkan.dll"), "x");
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = windows_with(user_data.path(), "").engine_dir(user_data.path());
    engine_left_by(&llama, "llama-server.exe", "ggml-hip.dll", "rocm-10.0");
    let net = FakeNet::new(&windows_listing(10), b"abc");

    let path = on_path.path().to_string_lossy().into_owned();
    let started = start_on_windows_with_path(&net, user_data.path(), &path).await;

    assert_eq!(started, Ok(llama.join("llama-server.exe")));
    assert_eq!(net.downloads.load(Ordering::Relaxed), 1);
    let meta = read_engine_meta(&llama);
    assert_eq!(meta.get("variant").and_then(|v| v.as_str()), Some("vulkan"));
    assert_eq!(meta.get("tag").and_then(|v| v.as_str()), Some("b500"));
    assert!(!llama.join("ggml-base.dll").exists());
}

#[tokio::test]
async fn an_engine_left_only_in_the_old_folder_is_put_back() {
    // A kill between the two renames of a replacement leaves the engine in `llama.old` and none in `llama`.
    let user_data = tempfile::tempdir().expect("temp dir");
    let llama = linux().engine_dir(user_data.path());
    let old = PathBuf::from(format!("{}.old", llama.display()));
    write(&old.join("llama-server"), "x");
    let offline = FakeNet::new("", b"abc");

    let started = start_with(&offline, user_data.path()).await;

    assert_eq!(started, Ok(llama.join("llama-server")));
    assert_eq!(offline.downloads.load(Ordering::Relaxed), 0);
    assert!(!old.exists());
}
