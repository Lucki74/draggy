use super::*;

fn asset(name: &str) -> Asset {
    Asset {
        name: name.to_owned(),
        ..Asset::default()
    }
}

#[test]
fn the_engine_keeps_the_windows_path_after_its_own_folders() {
    use crate::platform::Env;
    let platform = Platform::new(
        Os::Windows,
        Arch::X64,
        Env::new([("Path", r"C:\AMD\ROCm\bin")]),
    );
    let engine = engine_environment(&platform, Path::new(r"C:\data"), 0.0, None, false);
    let path = engine.env.iter().find(|(key, _)| key == "PATH").unwrap();
    assert!(path.1.ends_with(r";C:\AMD\ROCm\bin"), "{}", path.1);
}

#[test]
fn variant_and_build_are_read_from_the_names() {
    assert_eq!(variant_of("llama-b9-bin-win-vulkan-x64.zip"), "vulkan");
    assert_eq!(variant_of("llama-b9-bin-ubuntu-x64.tar.gz"), "cpu");
    assert_eq!(variant_of("llama-b9-bin-macos-arm64.tar.gz"), "metal");
    assert_eq!(
        variant_of("llama-b9-bin-ubuntu-cuda-12.8-x64.tar.gz"),
        "cuda-12.8"
    );
    assert_eq!(build_number("b11146"), 11146);
    assert_eq!(build_number("v0.5.0"), 0);
}

#[test]
fn a_build_is_explained_in_a_few_words() {
    let cpu = GpuProfile {
        vram_gb: 0.0,
        nvidia: false,
        cuda13: false,
    };
    assert!(why_picked(&cpu, Some("cpu")).contains("no gpu memory"));
    let blackwell = GpuProfile {
        vram_gb: 8.0,
        nvidia: true,
        cuda13: true,
    };
    assert!(why_picked(&blackwell, Some("cuda-13.1")).contains("cuda 13"));
    let old = GpuProfile {
        vram_gb: 8.0,
        nvidia: true,
        cuda13: false,
    };
    assert!(why_picked(&old, Some("cuda-12.4")).contains("cuda 12"));
    let amd = GpuProfile {
        vram_gb: 8.0,
        nvidia: false,
        cuda13: false,
    };
    assert!(why_picked(&amd, Some("vulkan")).contains("vulkan"));
}

#[test]
fn gpu_rocm_takes_the_rocm_archive_only_when_on() {
    let assets: Vec<Asset> = [
        "llama-b1-bin-ubuntu-vulkan-x64.tar.gz",
        "llama-b1-bin-ubuntu-rocm-10.0-x64.tar.gz",
    ]
    .into_iter()
    .map(asset)
    .collect();
    let amd = GpuProfile {
        vram_gb: 16.0,
        nvidia: false,
        cuda13: false,
    };
    let name = |options| {
        pick_release_assets_with(Os::Linux, Arch::X64, &assets, &amd, options)
            .main
            .map(|a| a.name.as_str())
    };
    assert_eq!(
        name(RunnerOptions::default()),
        Some("llama-b1-bin-ubuntu-vulkan-x64.tar.gz")
    );
    assert_eq!(
        name(RunnerOptions { rocm: true }),
        Some("llama-b1-bin-ubuntu-rocm-10.0-x64.tar.gz")
    );
}

#[test]
fn the_rocm_archive_is_picked_only_where_one_exists() {
    let assets: Vec<Asset> = [
        "llama-b1-bin-win-cpu-x64.zip",
        "llama-b1-bin-win-rocm-10.0-x64.zip",
        "llama-b1-bin-ubuntu-rocm-10.0-x64.tar.gz",
    ]
    .into_iter()
    .map(asset)
    .collect();
    let name = |os, arch| pick_rocm_asset(os, arch, &assets).map(|a| a.name.as_str());
    assert_eq!(
        name(Os::Windows, Arch::X64),
        Some("llama-b1-bin-win-rocm-10.0-x64.zip")
    );
    assert_eq!(
        name(Os::Linux, Arch::X64),
        Some("llama-b1-bin-ubuntu-rocm-10.0-x64.tar.gz")
    );
    assert_eq!(name(Os::Linux, Arch::Arm64), None);
    assert_eq!(name(Os::MacOs, Arch::Arm64), None);
}

#[test]
fn windows_takes_cuda_with_its_runtime_only_with_a_driver() {
    let assets: Vec<Asset> = [
        "llama-b1-bin-win-cpu-x64.zip",
        "llama-b1-bin-win-vulkan-x64.zip",
        "llama-b1-bin-win-cuda-12.4-x64.zip",
        "cudart-llama-bin-win-cuda-12.4-x64.zip",
    ]
    .into_iter()
    .map(asset)
    .collect();
    let with = GpuProfile {
        vram_gb: 8.0,
        nvidia: true,
        cuda13: false,
    };
    let picked = pick_release_assets(Os::Windows, Arch::X64, &assets, &with);
    assert_eq!(
        picked.main.map(|a| a.name.as_str()),
        Some("llama-b1-bin-win-cuda-12.4-x64.zip")
    );
    assert_eq!(
        picked.extra.map(|a| a.name.as_str()),
        Some("cudart-llama-bin-win-cuda-12.4-x64.zip")
    );
    assert_eq!(picked.variant.as_deref(), Some("cuda-12.4"));
    let without = GpuProfile {
        vram_gb: 8.0,
        nvidia: false,
        cuda13: false,
    };
    let picked = pick_release_assets(Os::Windows, Arch::X64, &assets, &without);
    assert!(picked.main.is_some_and(|a| a.name.contains("vulkan")));
}

#[test]
fn a_card_without_an_nvidia_driver_takes_vulkan_over_rocm() {
    let assets: Vec<Asset> = [
        "llama-b1-bin-win-vulkan-x64.zip",
        "llama-b1-bin-win-rocm-10.0-x64.zip",
        "llama-b1-bin-ubuntu-vulkan-x64.tar.gz",
        "llama-b1-bin-ubuntu-rocm-10.0-x64.tar.gz",
    ]
    .into_iter()
    .map(asset)
    .collect();
    let amd = GpuProfile {
        vram_gb: 20.0,
        nvidia: false,
        cuda13: false,
    };
    let name = |os| {
        pick_release_assets(os, Arch::X64, &assets, &amd)
            .main
            .map(|a| a.name.as_str())
    };
    assert_eq!(name(Os::Windows), Some("llama-b1-bin-win-vulkan-x64.zip"));
    assert_eq!(
        name(Os::Linux),
        Some("llama-b1-bin-ubuntu-vulkan-x64.tar.gz")
    );
}

#[test]
fn a_missing_archive_gives_no_variant() {
    let picked = pick_release_assets(
        Os::MacOs,
        Arch::X64,
        &[],
        &GpuProfile {
            vram_gb: 0.0,
            nvidia: false,
            cuda13: false,
        },
    );
    assert_eq!(picked, Picked::default());
}

#[test]
fn iso_times_round_trip_in_the_reference_format() {
    assert_eq!(iso_from_ms(1_000), "1970-01-01T00:00:01.000Z");
    assert_eq!(ms_from_iso("1970-01-01T00:00:01.000Z"), Some(1_000));
    assert_eq!(ms_from_iso("not a date"), None);
}

#[tokio::test]
async fn a_model_start_rewrites_a_cpu_record_only_under_the_install_lock() {
    // An update's swap replaces the folder and its record under INSTALL; a rewrite outside it could land in the new folder.
    let user_data = tempfile::tempdir().expect("temp dir");
    let platform = Platform::new(
        Os::Linux,
        Arch::X64,
        crate::platform::Env::new([("PATH", "")]),
    );
    let llama = platform.engine_dir(user_data.path());
    fs::create_dir_all(&llama).expect("engine folder");
    fs::write(llama.join("llama-server"), "x").expect("server");
    fs::write(llama.join("libggml-vulkan.so"), "x").expect("backend");
    fs::write(llama.join(META_FILE), r#"{"tag":"b100","variant":"cpu"}"#).expect("record");
    let record = || {
        let meta = read_engine_meta(&llama);
        let field = |key: &str| meta.get(key).and_then(Value::as_str).map(str::to_owned);
        (field("tag"), field("variant"))
    };
    let some = |text: &str| Some(text.to_owned());

    let swap = INSTALL.lock().await;
    let start = repair_reason(
        &crate::command::ProcessRunner,
        &platform,
        user_data.path(),
        8.0,
        false,
    );
    let mut start = std::pin::pin!(start);
    let mut context = std::task::Context::from_waker(std::task::Waker::noop());
    assert!(start.as_mut().poll(&mut context).is_pending());
    assert_eq!(record(), (some("b100"), some("cpu")));
    fs::write(
        llama.join(META_FILE),
        r#"{"tag":"b200","variant":"vulkan"}"#,
    )
    .expect("record");
    drop(swap);

    assert_eq!(start.await, None);
    assert_eq!(record(), (some("b200"), some("vulkan")));
}

#[test]
fn the_known_release_has_a_checked_build_for_every_machine_draggy_installs_on() {
    let known = known_release().expect("known release");
    let published = known.published_at.as_deref().and_then(ms_from_iso);
    let later = published.expect("a time") + 2 * SETTLE_MS;
    let gpu = |vram_gb: f64, nvidia: bool, cuda13: bool| GpuProfile {
        vram_gb,
        nvidia,
        cuda13,
    };
    let machines = [
        (Os::MacOs, Arch::Arm64, gpu(0.0, false, false), ""),
        (Os::Linux, Arch::X64, gpu(0.0, false, false), "cpu"),
        (Os::Linux, Arch::X64, gpu(8.0, false, false), "vulkan"),
        (Os::Linux, Arch::X64, gpu(8.0, true, false), "cuda-12"),
        (Os::Linux, Arch::X64, gpu(8.0, true, true), "cuda-13"),
        (Os::Linux, Arch::Arm64, gpu(0.0, false, false), "cpu"),
        (Os::Linux, Arch::Arm64, gpu(8.0, false, false), "vulkan"),
        (Os::Windows, Arch::X64, gpu(0.0, false, false), "cpu"),
        (Os::Windows, Arch::X64, gpu(8.0, false, false), "vulkan"),
        (Os::Windows, Arch::X64, gpu(8.0, true, false), "cuda-12"),
        (Os::Windows, Arch::X64, gpu(8.0, true, true), "cuda-13"),
        (Os::Windows, Arch::Arm64, gpu(0.0, false, false), "cpu"),
    ];
    for (os, arch, profile, wanted) in machines {
        let options = RunnerOptions { rocm: false };
        let picked = pick_release_assets_with(os, arch, &known.assets, &profile, options);
        assert!(verifiable(&picked, later), "{os:?} {arch:?} {profile:?}");
        let variant = picked.variant.unwrap_or_default();
        assert!(variant.starts_with(wanted), "{variant} for {wanted}");
        assert_eq!(picked.extra.is_some(), wanted.starts_with("cuda"));
    }
}

#[test]
fn the_known_release_is_the_build_the_flag_tests_read() {
    let tag = known_release().expect("known release").tag_name;
    let help = format!("tests/help/llama-server-{tag}.txt");
    let help = Path::new(env!("CARGO_MANIFEST_DIR")).join(help);
    assert!(help.exists(), "{}", help.display());
}
