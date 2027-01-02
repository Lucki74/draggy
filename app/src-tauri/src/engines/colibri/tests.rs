use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A network stand-in: text for every GET, one body for every download.
struct FakeNet {
    text: String,
    body: Vec<u8>,
    calls: AtomicUsize,
}

impl Downloader for FakeNet {
    async fn get_text(&self, _url: &str, _accept: Option<&str>) -> Result<String, BinaryError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(self.text.clone())
    }
    async fn download(
        &self,
        _url: &str,
        dest: &Path,
        on_bytes: &(dyn Fn(u64) + Sync),
    ) -> Result<(), BinaryError> {
        on_bytes(self.body.len() as u64);
        fs::write(dest, &self.body)?;
        Ok(())
    }
}

/// Unpacks into `dest/<folder>/openai_server.py`, the shape of a colibri archive.
struct FakeExtract;

impl Extractor for FakeExtract {
    async fn extract(&self, _archive: &Path, dest: &Path) -> Result<(), BinaryError> {
        let inner = dest.join("colibri-v9");
        fs::create_dir_all(&inner)?;
        fs::write(inner.join("openai_server.py"), "# gateway")?;
        Ok(())
    }
}

fn sha(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn release(name: &str) -> Release {
    Release {
        tag_name: "v9".into(),
        draft: false,
        prerelease: false,
        assets: vec![
            Asset {
                name: name.into(),
                browser_download_url: format!("https://github.com/x/{name}"),
                size: 0,
            },
            Asset {
                name: "SHA256SUMS.txt".into(),
                browser_download_url: "https://github.com/x/SHA256SUMS.txt".into(),
                size: 0,
            },
        ],
    }
}

fn noop(_: Value) {}

#[test]
fn urls_are_https_and_allow_listed_hosts_only() {
    assert!(allowed_url("https://github.com/a/b.zip"));
    assert!(allowed_url("https://objects.githubusercontent.com/x"));
    assert!(allowed_url("https://www.python.org/ftp/x.zip"));
    assert!(!allowed_url("http://github.com/a"));
    assert!(!allowed_url("https://github.com.evil.example/a"));
    assert!(!allowed_url("https://evil.example/github.com"));
}

#[test]
fn picks_cuda_only_when_capable_and_present() {
    let assets = vec![
        Asset {
            name: "colibri-v9-windows-x86_64.zip".into(),
            browser_download_url: String::new(),
            size: 0,
        },
        Asset {
            name: "colibri-v9-windows-x86_64-cuda.zip".into(),
            browser_download_url: String::new(),
            size: 0,
        },
        Asset {
            name: "SHA256SUMS.txt".into(),
            browser_download_url: String::new(),
            size: 0,
        },
    ];
    let cuda = pick_assets(&assets, true, true);
    assert_eq!(cuda.variant, "cuda");
    assert!(cuda.main.unwrap().name.ends_with("x86_64.zip"));
    assert_eq!(pick_assets(&assets, true, false).variant, "vulkan");
    assert!(pick_assets(&assets, false, true).main.is_none());
    assert!(cuda.sums.is_some());
}

#[test]
fn compute_capability_is_the_highest_card() {
    assert_eq!(parse_compute_capability("8.9\n7.5\n"), 8.9);
    assert_eq!(parse_compute_capability(""), 0.0);
    assert_eq!(parse_compute_capability("junk\n"), 0.0);
}

#[tokio::test]
async fn install_verifies_then_switches_current() {
    let dir = tempfile::tempdir().unwrap();
    let body = b"archive bytes".to_vec();
    let name = "colibri-v9-windows-x86_64.zip";
    let net = FakeNet {
        text: format!("{}  {name}\n", sha(&body)),
        body,
        calls: AtomicUsize::new(0),
    };
    let done = install(
        dir.path(),
        &net,
        &FakeExtract,
        Some(release(name)),
        false,
        &noop,
    )
    .await
    .unwrap();
    assert_eq!(done.tag, "v9");
    assert_eq!(done.variant, "vulkan");
    let state = read_state(dir.path());
    assert_eq!(state.current.as_deref(), Some("v9"));
    assert_eq!(state.variant.as_deref(), Some("vulkan"));
    assert!(
        version_dir(dir.path(), "v9")
            .join("openai_server.py")
            .exists()
    );
    assert!(!root(dir.path()).join(".stage-v9").exists());
}

#[tokio::test]
async fn install_refuses_a_checksum_mismatch() {
    let dir = tempfile::tempdir().unwrap();
    let name = "colibri-v9-windows-x86_64.zip";
    let net = FakeNet {
        text: format!("{}  {name}\n", "0".repeat(64)),
        body: b"x".to_vec(),
        calls: AtomicUsize::new(0),
    };
    let err = install(
        dir.path(),
        &net,
        &FakeExtract,
        Some(release(name)),
        false,
        &noop,
    )
    .await
    .unwrap_err();
    assert_eq!(err, format!("Checksum mismatch for {name}"));
    assert!(read_state(dir.path()).current.is_none());
}

#[tokio::test]
async fn install_fails_without_a_matching_asset() {
    let dir = tempfile::tempdir().unwrap();
    let net = FakeNet {
        text: String::new(),
        body: vec![],
        calls: AtomicUsize::new(0),
    };
    let mut empty = release("other.zip");
    empty.assets.clear();
    let err = install(dir.path(), &net, &FakeExtract, Some(empty), false, &noop)
        .await
        .unwrap_err();
    assert_eq!(err, "No colibri release matches this platform");
    assert_eq!(net.calls.load(Ordering::SeqCst), 0);
}

fn make_version(dir: &Path, tag: &str) {
    fs::create_dir_all(version_dir(dir, tag)).unwrap();
    fs::write(version_dir(dir, tag).join("openai_server.py"), "").unwrap();
}

#[test]
fn rollback_swaps_current_and_previous() {
    let dir = tempfile::tempdir().unwrap();
    make_version(dir.path(), "v1");
    make_version(dir.path(), "v2");
    write_state(
        dir.path(),
        &State {
            current: Some("v2".into()),
            previous: Some("v1".into()),
            variant: Some("cuda".into()),
        },
    )
    .unwrap();
    assert_eq!(rollback(dir.path()).as_deref(), Some("v1"));
    let state = read_state(dir.path());
    assert_eq!(state.current.as_deref(), Some("v1"));
    assert_eq!(state.previous.as_deref(), Some("v2"));
    assert_eq!(state.variant.as_deref(), Some("cuda"));
}

#[test]
fn rollback_without_an_installed_previous_is_none() {
    let dir = tempfile::tempdir().unwrap();
    make_version(dir.path(), "v2");
    write_state(
        dir.path(),
        &State {
            current: Some("v2".into()),
            previous: Some("v1".into()),
            variant: None,
        },
    )
    .unwrap();
    assert_eq!(rollback(dir.path()), None);
    assert_eq!(read_state(dir.path()).current.as_deref(), Some("v2"));
}

#[test]
fn prune_keeps_current_previous_python_and_stage() {
    let dir = tempfile::tempdir().unwrap();
    for tag in ["v0", "v1", "v2"] {
        make_version(dir.path(), tag);
    }
    fs::create_dir_all(python_dir(dir.path())).unwrap();
    fs::create_dir_all(root(dir.path()).join(".stage-v3")).unwrap();
    write_state(
        dir.path(),
        &State {
            current: Some("v2".into()),
            previous: Some("v1".into()),
            variant: None,
        },
    )
    .unwrap();
    prune(dir.path());
    assert!(!version_dir(dir.path(), "v0").exists());
    assert!(version_dir(dir.path(), "v1").exists());
    assert!(version_dir(dir.path(), "v2").exists());
    assert!(python_dir(dir.path()).exists());
    assert!(root(dir.path()).join(".stage-v3").exists());
}

#[test]
fn plan_environment_follows_the_plan() {
    let plan = json!({
        "ram": { "denseGB": 3.5, "expertCacheGB": 4.2 },
        "vram": { "expertGB": 2.7 },
        "disk": { "coldGB": 10, "mirrors": ["a", "b"] },
    });
    let env: std::collections::HashMap<_, _> = plan_environment(&plan, true, 6, true, true)
        .into_iter()
        .collect();
    assert_eq!(env["RAM_GB"], "7");
    assert_eq!(env["CUDA_EXPERT_GB"], "2");
    assert_eq!(env["PILOT"], "1");
    assert_eq!(env["DIRECT"], "1");
    assert_eq!(env["CACHE_ROUTE"], "1");
    assert_eq!(env["TOPP"], "0.7");
    assert_eq!(env["COLI_MODEL_MIRROR"], "a;b");
    assert_eq!(env["OMP_NUM_THREADS"], "6");
    assert_eq!(env["PYTHONUTF8"], "1");
}

#[test]
fn load_failures_map_to_renderer_kinds() {
    let failed = load_failure("nomem", "need 9 GB", "m");
    assert_eq!(failed["kind"], "colibri-nomem");
    assert_eq!(failed["error"], "colibri could not load m: nomem need 9 GB");
    assert_eq!(load_failure("oom", "", "m")["kind"], "stopped-loading");
    assert_eq!(blocked_failure("m")["kind"], "colibri-blocked");
}

#[test]
fn exit_failure_names_code_and_last_lines() {
    let lines: Vec<String> = ["a", "b", "c", "d"].iter().map(|s| s.to_string()).collect();
    let failed = exit_failure("m", "3221225477", &lines);
    assert_eq!(
        failed["error"],
        "colibri stopped while loading m (exit code 3221225477): b | c | d"
    );
    assert_eq!(failed["params"]["code"], "3221225477");
    assert_eq!(
        exit_failure("m", "signal", &[])["error"],
        "colibri stopped while loading m (exit code signal)"
    );
}

#[test]
fn output_failure_reads_load_fail_and_block() {
    let mut progress = Progress::new();
    progress.absorb("junk");
    assert!(output_failure(&progress, "m").is_none());
    progress.absorb("engine load failed: kind=nomem need 9 GB");
    assert_eq!(
        output_failure(&progress, "m").unwrap()["kind"],
        "colibri-nomem"
    );
    let mut blocked = Progress::new();
    blocked.absorb("blocked by Application Control policy");
    assert_eq!(
        output_failure(&blocked, "m").unwrap()["kind"],
        "colibri-blocked"
    );
}

#[test]
fn load_phase_moves_forward_only() {
    assert_eq!(load_phase("loading dense weights", "engine"), "dense");
    assert_eq!(load_phase("pinned hot set 40%", "dense"), "experts");
    assert_eq!(load_phase("loading dense weights", "experts"), "experts");
    assert_eq!(load_phase("listening", "engine"), "engine");
    assert_eq!(load_phase("loads dense shards", "engine"), "engine");
    assert_eq!(load_phase("Warming the experts", "dense"), "experts");
}

#[test]
fn telemetry_defaults_and_null_without_health() {
    assert!(telemetry_from(&Value::Null).is_null());
    let record = telemetry_from(
        &json!({ "status": "ok", "tiers": { "vram": 1, "ram": 2, "disk": 3, "vram_gb": 4.0, "ram_gb": 5.0 } }),
    );
    assert_eq!(record["tiers"]["ramExperts"], 2);
    assert_eq!(record["scheduler"]["capacity"], 1);
    assert_eq!(record["scheduler"]["active"], 0);
}

#[test]
fn runtime_needs_the_gateway_and_python() {
    let dir = tempfile::tempdir().unwrap();
    make_version(dir.path(), "v2");
    write_state(
        dir.path(),
        &State {
            current: Some("v2".into()),
            previous: None,
            variant: None,
        },
    )
    .unwrap();
    assert!(runtime(dir.path()).is_none());
    fs::create_dir_all(python_dir(dir.path())).unwrap();
    fs::write(python_dir(dir.path()).join("python.exe"), "").unwrap();
    let found = prepare_runtime(dir.path()).unwrap();
    assert_eq!(found.variant, "vulkan");
    let pth = fs::read_to_string(python_dir(dir.path()).join(PY_PTH)).unwrap();
    assert!(pth.starts_with("python314.zip\r\n.\r\n"));
}
