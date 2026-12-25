use super::*;

/// A program in `dir` that prints `answer` as sysctl would.
fn sysctl(dir: &Path, answer: &str) -> PathBuf {
    let program = dir.join(format!("sysctl-{answer}"));
    spawn::write_program(&program, &format!("#!/bin/sh\necho {answer}\n"));
    program
}

/// A setup in `dir` on a Mac with the hypervisor, whose launcher exists when `installed` and runs as the real one
/// does without arguments.
fn setup(dir: &Path, installed: bool) -> Setup {
    let launcher = dir.join("draggy-sandbox");
    if installed {
        spawn::write_program(&launcher, "#!/bin/sh\nexit 64\n");
    }
    Setup::new(dir.join("vm"), Some(launcher)).with_sysctl(sysctl(dir, "1"))
}

#[test]
fn each_reason_a_vm_cannot_start_is_reported() {
    let unavailable = |reason| Status::Unavailable { reason };
    let bare = tempfile::tempdir().expect("temp dir");
    let no_launcher = setup(bare.path(), false);
    let installed = tempfile::tempdir().expect("temp dir");
    let in_a_vm = setup(installed.path(), true).with_sysctl(sysctl(installed.path(), "0"));
    let no_sysctl = setup(installed.path(), true).with_sysctl(installed.path().join("none"));
    if boot_files().is_none() {
        // An Intel Mac, which no kernel is pinned for, whatever else it lacks.
        assert!(no_launcher.download().is_none());
        for setup in [&no_launcher, &in_a_vm, &no_sysctl] {
            assert_eq!(setup.status(), unavailable(Unavailable::Arch));
        }
        return;
    }
    assert_eq!(no_launcher.status(), unavailable(Unavailable::NoLauncher));
    assert_eq!(
        Setup::new(bare.path().join("vm"), None)
            .with_sysctl(sysctl(bare.path(), "1"))
            .status(),
        unavailable(Unavailable::NoLauncher)
    );
    assert_eq!(in_a_vm.status(), unavailable(Unavailable::NoHypervisor));
    assert_eq!(no_sysctl.status(), unavailable(Unavailable::NoHypervisor));
    let neither = setup(bare.path(), false).with_sysctl(sysctl(bare.path(), "0"));
    assert_eq!(
        neither.status(),
        unavailable(Unavailable::NoHypervisor),
        "the hypervisor is named first"
    );
}

#[test]
fn the_hypervisor_is_asked_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let asked = dir.path().join("asked");
    let program = dir.path().join("sysctl-counted");
    let script = format!("#!/bin/sh\necho >> '{}'\necho 1\n", asked.display());
    spawn::write_program(&program, &script);
    let setup = setup(dir.path(), true).with_sysctl(program);
    for _ in 0..3 {
        setup.status();
    }
    let times = std::fs::read_to_string(&asked).map_or(0, |text| text.lines().count());
    assert_eq!(times, usize::from(boot_files().is_some()));
}

// Intel Macs have no pinned kernel, so the files below exist only on Apple silicon.
#[cfg(target_arch = "aarch64")]
#[test]
fn missing_counts_only_what_is_still_to_download() {
    let dir = tempfile::tempdir().expect("temp dir");
    let setup = setup(dir.path(), true);
    let [kernel, initramfs, disk] = setup.wanted().expect("pinned on Apple silicon");
    let all = kernel.download.size + initramfs.download.size + disk.download.size;
    assert_eq!(setup.status(), Status::Missing { bytes: all });
    for file in [&kernel, &initramfs] {
        std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
        std::fs::write(&file.path, "").expect("writes");
    }
    assert_eq!(
        setup.status(),
        Status::Missing {
            bytes: disk.download.size
        }
    );
    std::fs::write(&disk.path, "").expect("writes");
    assert_eq!(setup.status(), Status::Ready);
    let config = setup.config(VmConfig {
        project: dir.path().into(),
        network: false,
        vcpus: 1,
        ram_mib: 512,
    });
    assert_eq!(
        [config.vz.kernel, config.vz.initramfs, config.vz.root_disk],
        [kernel.path, initramfs.path, disk.path]
    );
}

/// Gatekeeper kills a blocked program before it runs. Commands then ask first instead of each trying the VM.
#[cfg(target_arch = "aarch64")]
#[test]
fn a_launcher_macos_does_not_let_run_is_reported_once() {
    let dir = tempfile::tempdir().expect("temp dir");
    let started = dir.path().join("started");
    let launcher = dir.path().join("blocked");
    let script = format!("#!/bin/sh\necho >> '{}'\nkill -9 $$\n", started.display());
    spawn::write_program(&launcher, &script);
    let setup =
        Setup::new(dir.path().join("vm"), Some(launcher)).with_sysctl(sysctl(dir.path(), "1"));
    assert!(
        matches!(setup.status(), Status::Missing { .. }),
        "not started before the download"
    );
    assert!(!started.exists());
    for file in setup.wanted().expect("pinned") {
        std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
        std::fs::write(&file.path, "").expect("writes");
    }
    for _ in 0..3 {
        assert_eq!(
            setup.status(),
            Status::Unavailable {
                reason: Unavailable::LauncherBlocked
            }
        );
    }
    let times = std::fs::read_to_string(&started)
        .expect("started")
        .lines()
        .count();
    assert_eq!(times, 1, "started once, not per status read");
}

/// After the user allows the launcher, the notice's Try again asks once more instead of waiting for a restart.
#[cfg(target_arch = "aarch64")]
#[test]
fn a_forgotten_launcher_check_is_asked_again() {
    let dir = tempfile::tempdir().expect("temp dir");
    let started = dir.path().join("started");
    let launcher = dir.path().join("allowed-later");
    let script = format!(
        "#!/bin/sh\necho >> '{0}'\n[ \"$(wc -l < '{0}')\" -gt 1 ] && exit 64\nkill -9 $$\n",
        started.display()
    );
    spawn::write_program(&launcher, &script);
    let setup =
        Setup::new(dir.path().join("vm"), Some(launcher)).with_sysctl(sysctl(dir.path(), "1"));
    for file in setup.wanted().expect("pinned") {
        std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
        std::fs::write(&file.path, "").expect("writes");
    }
    let blocked = Status::Unavailable {
        reason: Unavailable::LauncherBlocked,
    };
    assert_eq!(setup.status(), blocked);
    assert_eq!(setup.status(), blocked, "the first answer is kept");
    setup.forget();
    assert_eq!(setup.status(), Status::Ready);
    assert_eq!(setup.status(), Status::Ready);
    let times = std::fs::read_to_string(&started)
        .expect("started")
        .lines()
        .count();
    assert_eq!(times, 2, "started again only after forget");
}

#[cfg(target_arch = "aarch64")]
#[test]
fn a_new_kernel_release_is_a_new_download() {
    let dir = tempfile::tempdir().expect("temp dir");
    let setup = setup(dir.path(), true);
    let [kernel, ..] = setup.wanted().expect("pinned");
    let boot = boot_files().expect("pinned");
    assert_eq!(
        kernel.path,
        dir.path().join("vm").join(&boot.release).join("Image")
    );
}

#[cfg(target_arch = "aarch64")]
#[tokio::test]
async fn a_download_that_does_not_match_its_pin_is_deleted_and_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let setup = setup(dir.path(), true);
    let fetched = std::sync::Mutex::new(Vec::new());
    let error = setup
        .install(|download, dest| {
            fetched.lock().expect("log").push(dest.clone());
            async move { Ok(std::fs::write(&dest, format!("not {}", download.file))?) }
        })
        .await
        .expect_err("refused")
        .to_string();
    assert!(
        error.contains("does not match its pinned SHA-256"),
        "{error}"
    );
    let fetched = fetched.into_inner().expect("log");
    let sources = 1 + setup.download().expect("pinned").fallbacks.len();
    assert_eq!(
        fetched.len(),
        sources,
        "the install stops at the first bad file, after each of its sources"
    );
    assert!(!fetched[0].exists(), "the bad file is deleted");
    assert!(matches!(setup.status(), Status::Missing { .. }));
}

/// Two processes can install into the folder at once, so one install must not write over the other's files.
#[cfg(target_arch = "aarch64")]
#[tokio::test]
async fn two_installs_at_once_take_turns() {
    use std::sync::atomic::AtomicUsize;
    let dir = tempfile::tempdir().expect("temp dir");
    let setup = setup(dir.path(), true);
    let (busy, most) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let fetch = |download: Download, dest: PathBuf| {
        let (busy, most) = (&busy, &most);
        async move {
            most.fetch_max(busy.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            busy.fetch_sub(1, Ordering::SeqCst);
            Ok(std::fs::write(&dest, format!("not {}", download.file))?)
        }
    };
    let other = self::setup(dir.path(), true);
    let (first, second) = tokio::join!(setup.install(&fetch), other.install(&fetch));
    assert!(
        first.is_err() && second.is_err(),
        "both files fail their pin"
    );
    assert_eq!(most.load(Ordering::SeqCst), 1, "one download at a time");
}

/// A setup asked for while a switch runs, as after a page reload, must not bring the tier before back.
#[cfg(target_arch = "aarch64")]
#[tokio::test]
async fn an_install_that_waited_for_a_switch_keeps_the_new_tier() {
    use sha2::Digest;
    let dir = tempfile::tempdir().expect("temp dir");
    let packed = ruzstd::encoding::compress_to_vec(
        &b"standard disk"[..],
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let standard = Download {
        url: "https://example.invalid/standard".into(),
        fallbacks: Vec::new(),
        file: "draggy-sandbox-standard-trixie-20261130-arm64.ext4.zst".into(),
        size: packed.len() as u64,
        sha256: hex::encode(sha2::Sha256::digest(&packed)),
    };
    let setup = setup(dir.path(), true)
        .with_images(Catalog::pinned(ImageKind::Disk).with(SandboxTier::Standard, Some(standard)));
    setup.set_tier(SandboxTier::Minimal).expect("saves");
    for file in setup.wanted().expect("pinned") {
        std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
        std::fs::write(&file.path, "").expect("writes");
    }
    let switch = setup.install_tier(SandboxTier::Standard, |_, dest: PathBuf| {
        let packed = packed.clone();
        async move {
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            Ok(std::fs::write(dest, packed)?)
        }
    });
    let waiting = async {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        setup
            .install(|_, _| async { Err("the tier before was fetched".into()) })
            .await
    };
    let (switched, waited) = tokio::join!(switch, waiting);
    assert_eq!((switched, waited), (Ok(()), Ok(())));
    assert_eq!(setup.tier(), SandboxTier::Standard);
    assert_eq!(setup.status(), Status::Ready);
}

/// The default was pinned before any release carried it: the setup names that tier, and the one the user then picks
/// goes on with the files already here.
#[cfg(target_arch = "aarch64")]
#[tokio::test]
async fn an_unpublished_tier_is_named_and_another_can_be_set_up_then_removed() {
    use sha2::Digest;
    let dir = tempfile::tempdir().expect("temp dir");
    let packed = ruzstd::encoding::compress_to_vec(
        &b"minimal disk"[..],
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let minimal = Download {
        url: "https://example.invalid/minimal".into(),
        fallbacks: Vec::new(),
        file: "draggy-sandbox-trixie-20261130-arm64.ext4.zst".into(),
        size: packed.len() as u64,
        sha256: hex::encode(sha2::Sha256::digest(&packed)),
    };
    let setup = setup(dir.path(), true)
        .with_images(Catalog::pinned(ImageKind::Disk).with(SandboxTier::Minimal, Some(minimal)));
    let [kernel, initramfs, _] = setup.wanted().expect("pinned");
    for file in [&kernel, &initramfs] {
        std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
        std::fs::write(&file.path, "").expect("writes");
    }
    let vm = dir.path().join("vm");
    std::fs::write(vm.join("draggy-sandbox-full-old.ext4.zst.part"), "cut off").expect("writes");
    let missing = |_: Download, _: PathBuf| async { Err(SetupError::NotPublished { tier: None }) };
    let error = setup.install(missing).await.expect_err("not published");
    let standard = Some(SandboxTier::Standard);
    assert_eq!(error, SetupError::NotPublished { tier: standard });
    assert!(!vm.join("draggy-sandbox-full-old.ext4.zst.part").exists());
    assert_eq!(
        setup.tier(),
        SandboxTier::Standard,
        "nothing else was picked"
    );

    setup
        .install_tier(SandboxTier::Minimal, |_, dest: PathBuf| {
            let packed = packed.clone();
            async move { Ok(std::fs::write(dest, packed)?) }
        })
        .await
        .expect("installs");
    assert_eq!(setup.status(), Status::Ready);
    assert!(setup.stored().is_some_and(|bytes| bytes > 0));
    setup.remove().await.expect("removes");
    assert!(matches!(setup.status(), Status::Missing { .. }));
    assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice is kept");
}

/// Each pin names its own disk and kernel folder, so an install drops those of earlier pins and nothing else.
#[cfg(target_arch = "aarch64")]
#[tokio::test]
async fn an_install_deletes_the_files_of_earlier_pins() {
    let dir = tempfile::tempdir().expect("temp dir");
    let setup = setup(dir.path(), true);
    setup.set_tier(SandboxTier::Minimal).expect("saves");
    let wanted = setup.wanted().expect("pinned");
    for file in &wanted {
        std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
        std::fs::write(&file.path, "").expect("writes");
    }
    let vm = dir.path().join("vm");
    let old_disk = vm.join("draggy-sandbox-trixie-20250101-arm64.ext4");
    let old_boot = vm.join("sandbox-vz-20250101T000000Z-1");
    let others = [
        vm.join("notes.ext4"),
        vm.join("run"),
        vm.join("sandbox-vz-notes"),
    ];
    std::fs::create_dir_all(&old_boot).expect("mkdir");
    std::fs::write(old_boot.join("Image"), "").expect("writes");
    std::fs::write(&old_disk, "").expect("writes");
    std::fs::write(&others[0], "").expect("writes");
    std::fs::create_dir_all(&others[1]).expect("mkdir");
    std::fs::write(&others[2], "").expect("writes");
    setup
        .install(|_, _| async { Err("nothing is missing".into()) })
        .await
        .expect("installed");
    assert!(
        !old_disk.exists() && !old_boot.exists(),
        "earlier pins are deleted"
    );
    for file in wanted.iter().map(|file| &file.path).chain(&others) {
        assert!(file.exists(), "{} is kept", file.display());
    }
    assert_eq!(setup.status(), Status::Ready);
}

/// A switch to a published tier downloads only its disk, saves the choice and drops the other tier's disk.
#[cfg(target_arch = "aarch64")]
#[tokio::test]
async fn a_switch_downloads_the_chosen_tier_and_deletes_the_other_disk() {
    use sha2::Digest;
    let dir = tempfile::tempdir().expect("temp dir");
    let packed = ruzstd::encoding::compress_to_vec(
        &b"standard disk"[..],
        ruzstd::encoding::CompressionLevel::Fastest,
    );
    let standard = Download {
        url: "https://example.invalid/standard".into(),
        fallbacks: Vec::new(),
        file: "draggy-sandbox-standard-trixie-20261130-arm64.ext4.zst".into(),
        size: packed.len() as u64,
        sha256: hex::encode(sha2::Sha256::digest(&packed)),
    };
    let setup = setup(dir.path(), true).with_images(
        Catalog::pinned(ImageKind::Disk)
            .with(SandboxTier::Standard, Some(standard))
            .with(SandboxTier::Full, None),
    );
    assert_eq!(
        setup.tier(),
        SandboxTier::Standard,
        "the default once published"
    );
    setup.set_tier(SandboxTier::Minimal).expect("saves");
    let minimal = setup.wanted().expect("pinned");
    for file in &minimal {
        std::fs::create_dir_all(file.path.parent().expect("folder")).expect("mkdir");
        std::fs::write(&file.path, "").expect("writes");
    }
    assert_eq!(setup.status(), Status::Ready);

    let refused = setup
        .set_tier(SandboxTier::Full)
        .expect_err("unpublished")
        .to_string();
    assert!(
        refused.contains("full sandbox is not published yet"),
        "{refused}"
    );
    assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice stays");

    let failed = setup
        .install_tier(SandboxTier::Standard, |_, _| async {
            Err("cancelled".into())
        })
        .await
        .expect_err("fails")
        .to_string();
    assert!(failed.contains("cancelled"), "{failed}");
    assert_eq!(
        setup.tier(),
        SandboxTier::Minimal,
        "a failed switch keeps the tier"
    );
    assert_eq!(setup.status(), Status::Ready);

    let fetched = std::sync::Mutex::new(Vec::new());
    setup
        .install_tier(
            SandboxTier::Standard,
            |download: Download, dest: PathBuf| {
                fetched.lock().expect("log").push(download.file.clone());
                let packed = packed.clone();
                async move { Ok(std::fs::write(dest, packed)?) }
            },
        )
        .await
        .expect("installs");
    assert_eq!(
        fetched.into_inner().expect("log"),
        ["draggy-sandbox-standard-trixie-20261130-arm64.ext4.zst"],
        "the kernel and initramfs are not downloaded again"
    );
    assert_eq!(setup.tier(), SandboxTier::Standard);
    assert_eq!(setup.status(), Status::Ready);
    let [.., disk] = setup.wanted().expect("pinned");
    assert_eq!(
        std::fs::read(&disk.path).expect("unpacked"),
        b"standard disk"
    );
    assert!(!minimal[2].path.exists(), "the Minimal disk is deleted");
    assert!(minimal[0].path.exists(), "the kernel stays");
}

/// An Intel Mac has no guest kernel, so no tier is offered there, Minimal included.
#[cfg(not(target_arch = "aarch64"))]
#[test]
fn an_intel_mac_publishes_no_tier() {
    let dir = tempfile::tempdir().expect("temp dir");
    let setup = setup(dir.path(), true);
    assert!(
        setup
            .tiers()
            .iter()
            .all(|tier| !tier.pinned && tier.download_bytes.is_none())
    );
    let refused = setup
        .set_tier(SandboxTier::Minimal)
        .expect_err("refused")
        .to_string();
    assert!(refused.contains("not published yet"), "{refused}");
    assert!(!dir.path().join("vm/tier.json").exists());
}

#[test]
fn root_copies_of_a_gone_process_are_swept() {
    let dir = tempfile::tempdir().expect("temp dir");
    let setup = setup(dir.path(), true);
    std::fs::create_dir_all(setup.runs()).expect("mkdir");
    let ours = setup
        .runs()
        .join(format!("{}-0.ext4", spawn::current_pid()));
    let gone = setup.runs().join(format!("{}-0.ext4", i32::MAX));
    // launchd runs as root, so this user may not signal it, yet it is alive.
    let roots = setup.runs().join("1-0.ext4");
    for file in [&ours, &gone, &roots] {
        std::fs::write(file, "").expect("writes");
    }
    setup.sweep_runs();
    assert!(ours.exists());
    assert!(roots.exists(), "another user's process counts as alive");
    assert!(!gone.exists());
}

#[test]
fn the_disk_unpacks_whole_and_sparse() {
    use std::os::unix::fs::MetadataExt;
    let dir = tempfile::tempdir().expect("temp dir");
    // 64 MiB of zeros with data at the start, in the middle and in the last byte.
    let mut disk = vec![0u8; 64 << 20];
    disk[..5].copy_from_slice(b"start");
    disk[(32 << 20) + 7] = 1;
    *disk.last_mut().expect("bytes") = 2;
    let packed = dir.path().join("disk.zst");
    let frame = || {
        ruzstd::encoding::compress_to_vec(&disk[..], ruzstd::encoding::CompressionLevel::Fastest)
    };
    // Two frames back to back, as a multi-frame file has them.
    std::fs::write(&packed, [frame(), frame()].concat()).expect("writes");
    let unpacked = dir.path().join("disk.ext4");
    unpack_sparse(&packed, &unpacked).expect("unpacks");
    let bytes = std::fs::read(&unpacked).expect("reads");
    assert_eq!(bytes.len(), disk.len() * 2);
    assert!(
        bytes == [&disk[..], &disk[..]].concat(),
        "the bytes come back"
    );
    let stored = std::fs::metadata(&unpacked).expect("stat").blocks() * 512;
    assert!(stored < 1 << 20, "{stored} bytes stored for a sparse disk");
}

#[test]
fn a_disk_that_ends_in_zeros_keeps_its_length() {
    let dir = tempfile::tempdir().expect("temp dir");
    let mut disk = vec![0u8; 4 << 20];
    disk[..4].copy_from_slice(b"data");
    let packed = dir.path().join("disk.zst");
    let frame =
        ruzstd::encoding::compress_to_vec(&disk[..], ruzstd::encoding::CompressionLevel::Fastest);
    std::fs::write(&packed, frame).expect("writes");
    let unpacked = dir.path().join("disk.ext4");
    unpack_sparse(&packed, &unpacked).expect("unpacks");
    assert!(
        std::fs::read(&unpacked).expect("reads") == disk,
        "the bytes come back"
    );
}

#[test]
fn a_damaged_disk_is_refused() {
    let dir = tempfile::tempdir().expect("temp dir");
    let packed = dir.path().join("disk.zst");
    std::fs::write(&packed, b"not zstd at all").expect("writes");
    assert!(unpack_sparse(&packed, &dir.path().join("disk.ext4")).is_err());
}
