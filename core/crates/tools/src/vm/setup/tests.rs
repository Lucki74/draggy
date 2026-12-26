use super::*;

const BASE: &str = "https://github.com/Lucki74/draggy/releases";

#[test]
fn both_image_files_come_from_this_builds_release_then_the_others() {
    let version = serde_json::from_str::<Package>(PACKAGE)
        .expect("version")
        .version;
    let snapshot = serde_json::from_str::<ImagePin>(IMAGE_PIN)
        .expect("pin")
        .snapshot;
    for (kind, end) in [
        (ImageKind::Disk, ".ext4.zst"),
        (ImageKind::Tarball, ".tar.zst"),
    ] {
        let image = Catalog::pinned(kind)
            .download(SandboxTier::Minimal)
            .expect("pinned");
        assert!(image.file.ends_with(end), "{}", image.file);
        assert!(!image.file.ends_with(".ext4.zst") || kind == ImageKind::Disk);
        let mut urls = vec![image.url];
        urls.extend(image.fallbacks);
        let legacy_release = format!("sandbox-image-{snapshot}");
        assert_eq!(urls, sources(&version, &image.file, &legacy_release));
        assert_eq!(image.sha256.len(), 64);
    }
}

#[test]
fn a_numbered_build_tries_its_own_release_first() {
    assert_eq!(
        sources("3.0.19", "Image", "sandbox-vz-1"),
        [
            format!("{BASE}/download/b-19/Image"),
            format!("{BASE}/latest/download/Image"),
            format!("{BASE}/download/sandbox-vz-1/Image"),
        ]
    );
}

#[test]
fn a_build_without_a_number_starts_at_the_newest_build_then_the_dev_release() {
    for version in ["3.0.0", "dev", ""] {
        assert_eq!(
            sources(version, "Image", "sandbox-vz-1"),
            [
                format!("{BASE}/latest/download/Image"),
                format!("{BASE}/download/build-latest-dev/Image"),
                format!("{BASE}/download/sandbox-vz-1/Image"),
            ],
            "{version}"
        );
    }
}

#[test]
fn a_dev_channel_build_tries_the_dev_release_first() {
    assert_eq!(
        sources("3.0.6-dev.12", "Image", "sandbox-vz-1"),
        [
            format!("{BASE}/download/build-latest-dev/Image"),
            format!("{BASE}/latest/download/Image"),
            format!("{BASE}/download/sandbox-vz-1/Image"),
        ]
    );
}

fn sourced(urls: &[&str], body: &[u8]) -> Download {
    Download {
        url: urls[0].to_owned(),
        fallbacks: urls[1..].iter().map(|url| (*url).to_owned()).collect(),
        file: "disk".to_owned(),
        size: body.len() as u64,
        sha256: hex::encode(Sha256::digest(body)),
    }
}

async fn fetch_from(
    download: &Download,
    right: &'static [u8],
) -> (Result<PathBuf, SetupError>, Vec<String>, tempfile::TempDir) {
    let dir = tempfile::tempdir().expect("dir");
    let asked = std::sync::Mutex::new(Vec::new());
    let fetch = |source: Download, dest: PathBuf| {
        asked.lock().expect("asked").push(source.url.clone());
        async move {
            match source.url.as_str() {
                "good" => Ok(std::fs::write(&dest, right)?),
                "wrong" => Ok(std::fs::write(&dest, b"other")?),
                "cut" => {
                    std::fs::write(&dest, b"di")?;
                    Err(SetupError::Interrupted {
                        detail: "cut: reset".into(),
                    })
                }
                "full" => Err(io::Error::from(io::ErrorKind::StorageFull).into()),
                "stopped" => {
                    std::fs::write(&dest, b"half")?;
                    Err(SetupError::Cancelled)
                }
                _ => Err(SetupError::NotPublished { tier: None }),
            }
        }
    };
    let result = fetch_checked(dir.path(), &fetch, download).await;
    (result, asked.into_inner().expect("asked"), dir)
}

#[tokio::test]
async fn a_missing_or_different_file_moves_on_to_the_next_source() {
    let download = sourced(&["own", "wrong", "good", "never"], b"disk");
    let (result, asked, _dir) = fetch_from(&download, b"disk").await;
    let part = result.expect("fetched");
    assert_eq!(std::fs::read(part).expect("read"), b"disk");
    assert_eq!(asked, ["own", "wrong", "good"]);
}

#[tokio::test]
async fn when_every_source_fails_a_mismatch_is_reported_over_a_404_and_nothing_is_kept() {
    let download = sourced(&["own", "wrong", "gone"], b"disk");
    let (result, asked, dir) = fetch_from(&download, b"disk").await;
    assert_eq!(
        result.expect_err("fails").to_string(),
        "disk does not match its pinned SHA-256, so it was deleted."
    );
    assert_eq!(asked, ["own", "wrong", "gone"]);
    assert!(!dir.path().join("disk.part").exists());
}

#[tokio::test]
async fn a_download_the_user_stopped_tries_no_other_source_and_leaves_no_part() {
    let download = sourced(&["stopped", "good"], b"disk");
    let (result, asked, dir) = fetch_from(&download, b"disk").await;
    assert_eq!(result.expect_err("stops"), SetupError::Cancelled);
    assert_eq!(asked, ["stopped"]);
    assert!(!dir.path().join("disk.part").exists());
}

#[tokio::test]
async fn a_file_no_source_has_is_not_published() {
    let download = sourced(&["own", "gone"], b"disk");
    let (result, _, _dir) = fetch_from(&download, b"disk").await;
    assert_eq!(
        result.expect_err("fails"),
        SetupError::NotPublished { tier: None }
    );
}

#[tokio::test]
async fn a_source_that_failed_is_reported_over_ones_that_lack_the_file_and_leaves_no_part() {
    let download = sourced(&["own", "cut", "gone"], b"disk");
    let (result, asked, dir) = fetch_from(&download, b"disk").await;
    assert_eq!(
        result.expect_err("fails"),
        SetupError::Interrupted {
            detail: "cut: reset".into()
        }
    );
    assert_eq!(asked, ["own", "cut", "gone"], "the next sources are asked");
    assert!(!dir.path().join("disk.part").exists());
}

#[tokio::test]
async fn a_full_disk_ends_the_download_at_once() {
    let download = sourced(&["full", "good"], b"disk");
    let (result, asked, _dir) = fetch_from(&download, b"disk").await;
    assert!(matches!(result, Err(SetupError::DiskFull { .. })));
    assert_eq!(asked, ["full"]);
}

/// The renderer words each reason from this fixture's JSON; settings tests on the TypeScript side read the same.
#[test]
fn each_reason_reaches_the_renderer_as_the_shared_fixture_says() {
    let reasons = [
        SetupError::NotPublished {
            tier: Some(SandboxTier::Standard),
        },
        SetupError::NotPublished { tier: None },
        SetupError::Offline {
            detail: "dns".into(),
        },
        SetupError::Interrupted {
            detail: "reset".into(),
        },
        SetupError::Server {
            status: 503,
            detail: "busy".into(),
        },
        SetupError::Mismatch {
            file: "disk".into(),
        },
        SetupError::DiskFull {
            needed: 6_000_000_000,
            free: 1_000_000_000,
        },
        SetupError::DiskFull { needed: 0, free: 0 },
        SetupError::from("zstd broke"),
    ];
    let raw = include_str!("../../../../../../shared/fixtures/sandbox/setup-failures.json");
    let fixture: serde_json::Value = serde_json::from_str(raw).expect("parses");
    let cases = fixture["cases"].as_array().expect("cases");
    assert_eq!(cases.len(), reasons.len());
    for (case, reason) in cases.iter().zip(reasons) {
        assert_eq!(
            serde_json::to_value(reason).expect("json"),
            case["failure"],
            "{}",
            case["name"]
        );
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
#[test]
fn removal_deletes_only_the_setups_own_files() {
    let dir = tempfile::tempdir().expect("dir");
    let own = [
        "draggy-sandbox-standard-trixie-20261130-arm64.ext4",
        "draggy-sandbox-trixie-20261130-arm64.ext4.zst.part",
        "root.unpacking",
    ];
    for name in own
        .iter()
        .chain(&["install.lock", "notes.txt", "tier.json"])
    {
        std::fs::write(dir.path().join(name), "x").expect("writes");
    }
    let boot = dir.path().join("sandbox-vz-20261130T000000Z-1");
    std::fs::create_dir(&boot).expect("mkdir");
    std::fs::write(boot.join("Image"), vec![1u8; 1 << 20]).expect("writes");
    std::fs::create_dir(dir.path().join("run")).expect("mkdir");
    std::fs::write(dir.path().join("run/1-0.ext4"), vec![1u8; 4 << 20]).expect("writes");
    let stored = stored_bytes(dir.path());
    assert!((1 << 20..3 << 20).contains(&stored), "{stored}");
    remove_installed(dir.path()).expect("removes");
    let mut left: Vec<String> = std::fs::read_dir(dir.path())
        .expect("reads")
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    left.sort();
    assert_eq!(left, ["install.lock", "notes.txt", "run", "tier.json"]);
    std::fs::remove_file(dir.path().join("install.lock")).expect("removes");
    std::fs::remove_file(dir.path().join("notes.txt")).expect("removes");
    assert_eq!(stored_bytes(dir.path()), 0, "the saved tier is not counted");
    remove_installed(dir.path()).expect("nothing left is fine");
    remove_installed(&dir.path().join("none")).expect("no folder is fine");
}

#[test]
fn the_image_is_named_after_its_suite_and_snapshot_day() {
    let (name, suite) = image_name().expect("pinned");
    assert!(name.starts_with(&format!("{suite}-")), "{name}");
    assert!(
        Catalog::pinned(ImageKind::Disk)
            .download(SandboxTier::Minimal)
            .expect("pinned")
            .file
            .contains(&name),
        "{name}"
    );
}

#[test]
fn the_boot_files_fall_back_to_the_release_the_vz_pin_names() {
    assert_eq!(boot_files().is_some(), std::env::consts::ARCH == "aarch64");
    let boot = vz_pin().expect("pinned");
    assert!(boot.release.starts_with("sandbox-vz-"), "{}", boot.release);
    for (download, file) in [
        (&boot.kernel, "Image"),
        (&boot.initramfs, "initramfs.cpio.gz"),
    ] {
        assert_eq!(
            download.fallbacks.last().expect("legacy release"),
            &format!("{BASE}/download/{}/{file}", boot.release)
        );
        assert_eq!(download.file, file);
        assert_eq!(download.sha256.len(), 64);
        assert!(download.size > 0);
    }
}

fn real_pin() -> ImagePin {
    serde_json::from_str(IMAGE_PIN).expect("pin")
}

fn made_up(tier: SandboxTier, size: u64) -> Download {
    Download {
        url: format!("https://example.invalid/{}.ext4.zst", tier.as_str()),
        fallbacks: Vec::new(),
        file: format!(
            "draggy-sandbox-{}-trixie-20261130-amd64.ext4.zst",
            tier.as_str()
        ),
        size,
        sha256: "b".repeat(64),
    }
}

#[test]
fn minimal_keeps_the_files_published_before_tiers() {
    for kind in [ImageKind::Disk, ImageKind::Tarball] {
        let image = Catalog::pinned(kind)
            .download(SandboxTier::Minimal)
            .expect("pinned");
        assert!(
            image.file.starts_with("draggy-sandbox-trixie-"),
            "{}",
            image.file
        );
    }
    let pin = real_pin();
    let minimal = &pin.tiers.minimal;
    for (file, sha256) in [
        (
            &minimal.amd64.tarball,
            "e9b2fb11b4ce168cc51289fdbabe814cb6046a0e7ec86f95b17b1b4109683768",
        ),
        (
            &minimal.amd64.disk,
            "35b18453ec0510a4c6f8a4c6e0ad670a6fdf5b1e59d83c2ac9dfdc9e1f7a6407",
        ),
        (
            &minimal.arm64.tarball,
            "f96c063c082e1ffc04ffa32c057a85ab9bd0f0aa66c1914f82376860fab19383",
        ),
        (
            &minimal.arm64.disk,
            "3c26be4858e9b0abd04573ca94ae7f55a69a5eab9609b8261e350767f82505e6",
        ),
    ] {
        assert_eq!(file.sha256, sha256, "{}", file.file);
    }
}

#[test]
fn each_tier_lists_its_packages_and_only_a_published_one_has_a_size() {
    for arch in ["amd64", "arm64"] {
        for kind in [ImageKind::Disk, ImageKind::Tarball] {
            let tiers = Catalog::from_pin(&real_pin(), Some(arch), kind).tiers();
            assert_eq!(
                tiers.iter().map(|tier| tier.id).collect::<Vec<_>>(),
                SandboxTier::ALL
            );
            for tier in &tiers {
                assert_eq!(tier.download_bytes.is_some(), tier.pinned, "{:?}", tier.id);
                assert!(
                    tier.packages.iter().any(|name| name == "git"),
                    "{:?}",
                    tier.id
                );
            }
            assert!(tiers[0].pinned);
            let has = |index: usize, name: &str| tiers[index].packages.iter().any(|p| p == name);
            assert!(!has(0, "ffmpeg") && has(1, "ffmpeg") && has(2, "ffmpeg"));
            assert!(has(1, "pandoc") && has(1, "python3-pandas"));
            assert!(!has(1, "libreoffice-writer-nogui") && has(2, "libreoffice-writer-nogui"));
            // Node comes from the pinned tarball in /usr/local, which would hide Debian's on PATH.
            for name in ["nodejs", "npm"] {
                assert!(!has(1, name) && !has(2, name), "{name}");
            }
        }
    }
    let nowhere = Catalog::from_pin(&real_pin(), None, ImageKind::Disk);
    assert!(nowhere.tiers().iter().all(|tier| !tier.pinned));
    assert_eq!(nowhere.default_tier(), SandboxTier::Minimal);
}

#[test]
fn standard_is_the_default_once_published_and_full_never_is() {
    let pin = real_pin();
    let catalog = Catalog::from_pin(&pin, Some("amd64"), ImageKind::Disk)
        .with(SandboxTier::Standard, None)
        .with(SandboxTier::Full, None);
    assert_eq!(catalog.default_tier(), SandboxTier::Minimal);
    let full = catalog
        .clone()
        .with(SandboxTier::Full, Some(made_up(SandboxTier::Full, 900)));
    assert_eq!(full.default_tier(), SandboxTier::Minimal);
    let standard = full.with(
        SandboxTier::Standard,
        Some(made_up(SandboxTier::Standard, 400)),
    );
    assert_eq!(standard.default_tier(), SandboxTier::Standard);
    assert_eq!(standard.tiers()[1].download_bytes, Some(400));
    let only_full = Catalog::from_pin(&pin, Some("amd64"), ImageKind::Disk)
        .with(SandboxTier::Minimal, None)
        .with(SandboxTier::Standard, None)
        .with(SandboxTier::Full, Some(made_up(SandboxTier::Full, 900)));
    assert_eq!(
        only_full.default_tier(),
        SandboxTier::Full,
        "the first published one"
    );
}

#[test]
fn the_real_pin_publishes_every_tier_and_a_new_sandbox_gets_standard() {
    for arch in ["amd64", "arm64"] {
        for kind in [ImageKind::Disk, ImageKind::Tarball] {
            let catalog = Catalog::from_pin(&real_pin(), Some(arch), kind);
            assert!(catalog.tiers().iter().all(|tier| tier.pinned), "{arch}");
            assert_eq!(catalog.default_tier(), SandboxTier::Standard, "{arch}");
        }
    }
}

#[test]
fn a_published_tier_has_its_own_files_and_the_same_fallbacks() {
    let mut pin = real_pin();
    pin.tiers.full.arm64.disk = Pinned {
        file: "draggy-sandbox-full-trixie-20261209-arm64.ext4.zst".into(),
        size: 400,
        sha256: "b".repeat(64),
    };
    let full = Catalog::from_pin(&pin, Some("arm64"), ImageKind::Disk)
        .download(SandboxTier::Full)
        .expect("pinned");
    assert_eq!(
        full.file,
        "draggy-sandbox-full-trixie-20261209-arm64.ext4.zst"
    );
    assert_eq!(
        full.fallbacks.last().expect("legacy release"),
        &format!(
            "{BASE}/download/sandbox-image-20261209T000000Z/{}",
            full.file
        )
    );
    // A tier named for one architecture only is not published for the other.
    assert!(
        Catalog::from_pin(&pin, Some("amd64"), ImageKind::Disk)
            .download(SandboxTier::Full)
            .is_none_or(|download| download.sha256 != "b".repeat(64))
    );
    // A file with no hash yet is not published.
    pin.tiers.full.arm64.disk.sha256.clear();
    assert!(
        Catalog::from_pin(&pin, Some("arm64"), ImageKind::Disk)
            .download(SandboxTier::Full)
            .is_none()
    );
}

#[test]
fn a_minimal_disk_of_any_pin_is_found_and_other_tiers_are_not() {
    let dir = tempfile::tempdir().expect("dir");
    assert!(!has_minimal_disk(dir.path()));
    assert!(!has_minimal_disk(&dir.path().join("none")));
    for name in [
        "draggy-sandbox-standard-trixie-20261130-amd64.ext4",
        "draggy-sandbox-full-forky-20270601-arm64.ext4",
        "draggy-sandbox-trixie-20261130-amd64.ext4.zst",
        "root.unpacking",
        "tier.json",
    ] {
        std::fs::write(dir.path().join(name), "").expect("writes");
    }
    std::fs::create_dir(dir.path().join("draggy-sandbox-trixie-20250101-amd64.ext4"))
        .expect("mkdir");
    assert!(!has_minimal_disk(dir.path()));
    std::fs::write(
        dir.path().join("draggy-sandbox-forky-20270601-arm64.ext4"),
        "",
    )
    .expect("writes");
    assert!(
        has_minimal_disk(dir.path()),
        "an older or newer pin's Minimal"
    );
    assert!(names_minimal("trixie-20261130-amd64"));
    assert!(!names_minimal("standard-trixie-20261130-amd64"));
    assert!(!names_minimal(""));
}

#[test]
fn a_tier_is_parsed_by_name_only() {
    assert_eq!(
        SandboxTier::parse(" Standard "),
        Some(SandboxTier::Standard)
    );
    assert_eq!(SandboxTier::parse("full"), Some(SandboxTier::Full));
    assert_eq!(SandboxTier::parse("office"), None);
    assert_eq!(
        serde_json::to_value(SandboxTier::Minimal).expect("json"),
        serde_json::json!("minimal")
    );
}

#[test]
fn the_choice_is_saved_and_an_unpublished_tier_is_refused() {
    let dir = tempfile::tempdir().expect("dir");
    let catalog = Catalog::pinned(ImageKind::Disk)
        .with(
            SandboxTier::Standard,
            Some(made_up(SandboxTier::Standard, 400)),
        )
        .with(SandboxTier::Full, None);
    assert_eq!(catalog.saved(dir.path()), None);
    assert_eq!(catalog.chosen(dir.path(), |_| false), SandboxTier::Standard);
    catalog
        .save(dir.path(), SandboxTier::Minimal)
        .expect("saves");
    assert_eq!(catalog.chosen(dir.path(), |_| false), SandboxTier::Minimal);
    assert!(!dir.path().join("tier.json.part").exists());

    let refused = catalog
        .save(dir.path(), SandboxTier::Full)
        .expect_err("refused")
        .to_string();
    assert!(
        refused.contains("full sandbox is not published yet"),
        "{refused}"
    );
    assert_eq!(
        catalog.saved(dir.path()),
        Some(SandboxTier::Minimal),
        "the choice stays"
    );

    // Saved by a build that published Full: this one has no image for it, so the default boots instead.
    std::fs::write(dir.path().join("tier.json"), r#"{"tier":"full"}"#).expect("writes");
    assert_eq!(catalog.saved(dir.path()), None);
    assert_eq!(catalog.chosen(dir.path(), |_| false), SandboxTier::Standard);
    std::fs::write(dir.path().join("tier.json"), "not json").expect("writes");
    assert_eq!(catalog.saved(dir.path()), None);
}

#[test]
fn an_image_from_before_tiers_stays_minimal_only_when_nothing_was_saved() {
    let dir = tempfile::tempdir().expect("dir");
    let catalog = Catalog::pinned(ImageKind::Disk).with(
        SandboxTier::Standard,
        Some(made_up(SandboxTier::Standard, 400)),
    );
    let chosen = catalog.chosen(dir.path(), |minimal| {
        minimal.file.starts_with("draggy-sandbox-trixie-")
    });
    assert_eq!(chosen, SandboxTier::Minimal);
    catalog
        .save(dir.path(), SandboxTier::Standard)
        .expect("saves");
    assert_eq!(
        catalog.chosen(dir.path(), |_| panic!(
            "a saved choice is not second-guessed"
        )),
        SandboxTier::Standard
    );
    // With only Minimal published there is nothing to keep it from, so nothing is looked at.
    let fresh = tempfile::tempdir().expect("dir");
    let only_minimal = catalog
        .with(SandboxTier::Standard, None)
        .with(SandboxTier::Full, None);
    assert_eq!(
        only_minimal.chosen(fresh.path(), |_| panic!("not asked")),
        SandboxTier::Minimal
    );
}
