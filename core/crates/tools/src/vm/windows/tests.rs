use super::*;

const BOGUS_ROOT: &str = "DRAGGY_BOGUS_SYSTEM_ROOT";

/// Reruns itself with SystemRoot pointing elsewhere, since this edition makes changing the environment unsafe.
#[tokio::test]
async fn system32_does_not_follow_system_root() {
    if let Some(bogus) = std::env::var_os(BOGUS_ROOT) {
        let system = Setup::new(PathBuf::new()).system;
        assert!(!system.starts_with(&bogus), "{system:?}");
        // Windows reports the folder in either case, "System32" or "system32".
        let name = system.to_string_lossy().to_lowercase();
        assert!(name.ends_with("system32"), "{system:?}");
        #[cfg(windows)]
        assert!(system.join("cmd.exe").is_file(), "{system:?}");
        return;
    }
    let bogus = tempfile::tempdir().expect("tempdir");
    let me = std::env::current_exe().expect("test binary");
    let args = [
        "vm::windows::tests::system32_does_not_follow_system_root",
        "--exact",
    ];
    let child = spawn::spawn_hidden(&me, &args, |command| {
        command
            .env(BOGUS_ROOT, bogus.path())
            .env("SystemRoot", bogus.path());
    })
    .expect("starts");
    let output = child.wait_with_output().await.expect("runs");
    assert!(output.status.success(), "{output:?}");
    assert!(
        String::from_utf8_lossy(&output.stdout).contains("1 passed"),
        "{output:?}"
    );
}

#[test]
fn the_image_is_named_after_the_pinned_tarball() {
    let setup = Setup::with_dirs(PathBuf::new(), PathBuf::new(), PathBuf::new());
    let image = setup.image().expect("pinned");
    let file = setup.download().expect("pinned").file;
    assert!(
        image.starts_with("draggy-sandbox:standard-trixie-"),
        "{image}"
    );
    assert!(file.ends_with(&format!("{}.tar.zst", &image["draggy-sandbox:".len()..])));
}

#[test]
fn only_containers_named_by_a_pid_are_found() {
    let listed = r#"{"ID":"83fa","Image":"draggy-sandbox:trixie","Names":"draggy-3084-0","State":"running"}
{"ID":"1978","Image":"draggy-sandbox:trixie","Names":"draggy-6988-12","State":"created"}
{"ID":"3e49","Image":"debian","Names":"draggy-net"}
{"ID":"4444","Image":"debian","Names":"draggy-1-2-3,mine,draggy-x-1"}
CONTAINER ID   IMAGE   NAMES draggy-5-5"#;
    assert_eq!(
        container_names(listed),
        [
            ("draggy-3084-0".to_string(), 3084),
            ("draggy-6988-12".to_string(), 6988)
        ]
    );
}

#[test]
fn a_declined_prompt_is_known_by_its_code_in_any_language() {
    let french = "Start-Process : L'opération a été annulée par l'utilisateur.";
    assert_eq!(
        install_failure(Some(DECLINED), french),
        WslSetupError::Declined
    );
    let english = "The operation was canceled by the user.";
    assert_eq!(
        install_failure(Some(1), english),
        WslSetupError::Failed(format!("WSL's installer failed: {english}"))
    );
    let script = elevate_script(Path::new("wsl.exe"), INSTALL_ARGS);
    assert!(
        script.contains("if ($e.NativeErrorCode -eq 1223) { exit 1223 }; throw"),
        "{script}"
    );
}

#[test]
fn the_install_is_elevated_by_full_path_and_an_old_wsl_is_updated() {
    let wsl = Path::new(r"C:\Windows\System32\wsl.exe");
    let install = elevate_script(wsl, INSTALL_ARGS);
    assert!(
        install.contains(r"FileName = 'C:\Windows\System32\wsl.exe'"),
        "{install}"
    );
    assert!(
        install.contains("Arguments = '--install --no-distribution'; Verb = 'runas'"),
        "{install}"
    );
    assert!(elevate_script(wsl, UPDATE_ARGS).contains("Arguments = '--update'; Verb = 'runas'"));
    assert!(install.contains("WindowStyle = 'Hidden'"), "{install}");
}

const HOOKS: &str = include_str!("../../../../../../app/src-tauri/nsis/hooks.nsi");

/// The app's button and the installer run one step: the same `wsl.exe`, arguments, elevation and marker.
#[test]
fn the_installer_runs_the_same_wsl_step() {
    for line in [
            // The gate that keeps updates and silent installs from ever asking for elevation.
            r#"${If} $UpdateMode <> 1"#.to_owned(),
            r#"${AndIf} $PassiveMode <> 1"#.to_owned(),
            r#"${AndIfNot} ${Silent}"#.to_owned(),
            r#"!insertmacro DRAGGY_SETUP_WSL "$PROGRAMFILES64\WSL" "$WINDIR\System32" "$APPDATA\Draggy""#.to_owned(),
            r#"${IfNot} ${FileExists} "${WSL_DIR}\wslc.exe""#.to_owned(),
            format!(r#"StrCpy $0 "{INSTALL_ARGS}""#),
            format!(
                r#"${{IfThen}} ${{FileExists}} "${{WSL_DIR}}\wsl.exe" ${{|}} StrCpy $0 "{UPDATE_ARGS}" ${{|}}"#
            ),
            r#"ExecShellWait "runas" "${SYSTEM_DIR}\wsl.exe" "$0""#.to_owned(),
            r#"${If} ${FileExists} "${WSL_DIR}\wslc.exe""#.to_owned(),
            format!(r#"FileOpen $1 "${{DATA_DIR}}\sandbox\wsl\{REQUESTED}" w"#),
            // Every install, updates and silent ones too, leaves the marker once WSL can run the sandbox.
            r#"!insertmacro DRAGGY_RESUME_SANDBOX "$PROGRAMFILES64\WSL" "$APPDATA\Draggy""#.to_owned(),
        ] {
            assert!(HOOKS.contains(&line), "hooks.nsi lacks {line}");
        }
}

/// Stand-ins for WSL's and Windows' programs: shell scripts under the `.exe` names, each logging its call.
#[cfg(unix)]
mod fake {
    use super::*;

    pub struct Machine {
        pub root: tempfile::TempDir,
    }

    impl Machine {
        pub fn new() -> Self {
            let machine = Self {
                root: tempfile::tempdir().expect("temp dir"),
            };
            for dir in ["wsl", "system/WindowsPowerShell/v1.0", "data"] {
                std::fs::create_dir_all(machine.root.path().join(dir)).expect("mkdir");
            }
            // No restart waiting.
            machine.program("system/reg.exe", "exit 1");
            machine
        }

        pub fn path(&self, name: &str) -> PathBuf {
            self.root.path().join(name)
        }

        /// Makes `name` a script that logs `name args` to `calls`, then runs `body`. The script is written once and
        /// sources the body, which can change.
        pub fn program(&self, name: &str, body: &str) {
            let path = self.path(name);
            let source = path.with_extension("body");
            std::fs::write(&source, body).expect("writes");
            if path.exists() {
                return;
            }
            let log = self.path("calls");
            let script = format!(
                "#!/bin/sh\necho \"$0 $*\" >> '{}'\n. '{}'\n",
                log.display(),
                source.display()
            );
            spawn::write_program(&path, &script);
        }

        pub fn calls(&self) -> String {
            std::fs::read_to_string(self.path("calls")).unwrap_or_default()
        }

        pub fn setup(&self) -> Setup {
            Setup::with_dirs(self.path("data"), self.path("wsl"), self.path("system"))
        }
    }
}

/// How long a check waits for a WSL that hangs. Only for one that never answers: a slow machine needs ANSWER.
#[cfg(unix)]
const HANG: Duration = Duration::from_millis(500);
/// How long a failed check stands once a test wants the next one.
#[cfg(unix)]
const PAUSE: Duration = Duration::from_millis(200);

#[cfg(unix)]
#[tokio::test]
async fn a_check_that_timed_out_is_looked_at_again_after_a_pause() {
    let machine = fake::Machine::new();
    machine.program("wsl/wslc.exe", "exec sleep 30");
    let setup = machine.setup().with_waits(HANG, RECHECK);
    let Status::Failed { error } = setup.status().await else {
        panic!("not failed");
    };
    assert!(error.contains("did not answer"), "{error}");
    machine.program("wsl/wslc.exe", "exit 0");
    assert!(
        matches!(setup.status().await, Status::Failed { .. }),
        "looked again at once"
    );
    let setup = setup.with_waits(wslc::ANSWER, PAUSE);
    tokio::time::sleep(PAUSE).await;
    assert_eq!(setup.status().await, Status::Ready);
    machine.program("wsl/wslc.exe", "exit 1");
    tokio::time::sleep(PAUSE).await;
    assert_eq!(setup.status().await, Status::Ready, "a ready sandbox stays");
}

#[cfg(unix)]
#[tokio::test]
async fn a_command_is_refused_at_once_while_wsl_still_hangs() {
    let machine = fake::Machine::new();
    machine.program("wsl/wslc.exe", "exec sleep 30");
    let setup = machine.setup().with_waits(HANG, RECHECK);
    assert!(matches!(setup.status().await, Status::Failed { .. }));
    // Another check would now wait ANSWER, far past the two seconds allowed below.
    let setup = setup.with_waits(wslc::ANSWER, PAUSE);
    tokio::time::sleep(PAUSE).await;
    let answer = tokio::time::timeout(Duration::from_secs(2), setup.last()).await;
    assert!(
        matches!(answer, Ok(Status::Failed { .. })),
        "waited for WSL again: {answer:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn checks_at_the_same_time_ask_wsl_once() {
    let machine = fake::Machine::new();
    machine.program("wsl/wslc.exe", "sleep 1; exit 0");
    let setup = machine.setup();
    let (first, second) = tokio::join!(setup.status(), setup.status());
    assert_eq!((first, second), (Status::Ready, Status::Ready));
    assert_eq!(
        machine.calls().matches("wslc").count(),
        1,
        "{}",
        machine.calls()
    );
}

#[cfg(unix)]
#[tokio::test]
async fn each_reason_wsl_cannot_run_a_container_is_reported() {
    let machine = fake::Machine::new();
    let bytes = machine.setup().download().expect("pinned").size;
    let status = || async { machine.setup().status().await };
    let needs = |reason| Status::NeedsWsl { reason, bytes };
    assert_eq!(status().await, needs(Unavailable::NoWsl));
    machine.program("wsl/wsl.exe", "exit 0");
    assert_eq!(status().await, needs(Unavailable::WslOld));
    machine.program(
        "wsl/wslc.exe",
        &french_wslc("echo '{\"Repository\":\"debian\",\"Tag\":\"13\"}'"),
    );
    assert_eq!(status().await, Status::Missing { bytes });
    machine.program("wsl/wslc.exe", "exit 0");
    assert_eq!(status().await, Status::Ready);
    machine.program(
        "wsl/wslc.exe",
        "echo 'Error code: HCS_E_SERVICE_NOT_AVAILABLE' >&2; exit 1",
    );
    let unavailable = |reason| Status::Unavailable { reason };
    assert_eq!(status().await, unavailable(Unavailable::NoVirtualization));
    machine.program("system/reg.exe", "exit 0");
    assert_eq!(status().await, unavailable(Unavailable::RestartPending));
    machine.program("system/reg.exe", "exit 1");
    machine.program("wsl/wslc.exe", "echo 'Catastrophic failure' >&2; exit 1");
    assert_eq!(
        status().await,
        Status::Failed {
            error: "Catastrophic failure".into()
        }
    );
    // Every check called wslc by its full path.
    let wslc = machine.path("wsl/wslc.exe");
    for line in machine.calls().lines().filter(|line| line.contains("wslc")) {
        assert!(
            line.starts_with(&format!("{} image ", wslc.display())),
            "{line}"
        );
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_first_call_whose_vm_failed_to_boot_still_finds_the_image() {
    let machine = fake::Machine::new();
    let first = machine.path("first");
    machine.program(
            "wsl/wslc.exe",
            &format!(
                "[ -f '{0}' ] && exit 0; : > '{0}'; echo 'Unspecified error' >&2; echo 'Error code: E_FAIL' >&2; exit 1",
                first.display()
            ),
        );
    assert_eq!(machine.setup().status().await, Status::Ready);
    assert_eq!(machine.calls().lines().count(), 2, "{}", machine.calls());
}

#[cfg(unix)]
#[tokio::test]
async fn a_vm_that_never_boots_fails_the_check_without_a_list() {
    let machine = fake::Machine::new();
    machine.program(
        "wsl/wslc.exe",
        "echo 'Unspecified error' >&2; echo 'Error code: E_FAIL' >&2; exit 1",
    );
    let Status::Failed { error } = machine.setup().status().await else {
        panic!("not failed");
    };
    assert!(error.contains("E_FAIL"), "{error}");
    let calls = machine.calls();
    let wslc: Vec<&str> = calls.lines().filter(|line| line.contains("wslc")).collect();
    assert_eq!(wslc.len(), wslc::TRIES as usize, "{calls}");
    assert!(
        wslc.iter().all(|line| line.contains(" image inspect ")),
        "{calls}"
    );
}

/// wslc as on French Windows: `image inspect` fails in French, `image list` prints what `list` prints.
#[cfg(unix)]
fn french_wslc(list: &str) -> String {
    format!(
        r#"case "$2" in inspect) echo "Image '$3' introuvable."; exit 1;; list) {list};; esac; exit 0"#
    )
}

#[cfg(unix)]
#[tokio::test]
async fn the_image_is_missing_only_when_a_list_that_works_lacks_it() {
    let machine = fake::Machine::new();
    machine.program("wsl/wsl.exe", "exit 0");
    let setup = machine.setup();
    let image = setup.image().expect("pinned");
    let (repository, tag) = image.split_once(':').expect("tagged");
    let bytes = setup.download().expect("pinned").size;
    let status = || async { machine.setup().status().await };

    machine.program("wsl/wslc.exe", &french_wslc("exit 0"));
    assert_eq!(status().await, Status::Missing { bytes });
    let listed = format!(r#"echo '{{"Repository":"{repository}","Tag":"{tag}"}}'"#);
    machine.program("wsl/wslc.exe", &french_wslc(&listed));
    let failed = Status::Failed {
        error: format!("Image '{image}' introuvable."),
    };
    assert_eq!(status().await, failed, "listed, yet inspect failed");
    machine.program(
        "wsl/wslc.exe",
        &french_wslc("echo 'Доступ запрещён.' >&2; exit 1"),
    );
    assert_eq!(status().await, failed, "the list itself failed");
    machine.program("wsl/wslc.exe", &french_wslc("echo 'REPOSITORY TAG'"));
    assert_eq!(status().await, failed, "a list that is not JSON");
}

#[cfg(unix)]
#[tokio::test]
async fn the_image_install_never_runs_the_administrator_step() {
    let machine = fake::Machine::new();
    machine.program("system/WindowsPowerShell/v1.0/powershell.exe", "exit 0");
    let fetched = std::sync::atomic::AtomicBool::new(false);
    let error = machine
        .setup()
        .install(|_, _| {
            fetched.store(true, std::sync::atomic::Ordering::SeqCst);
            async { Ok(()) }
        })
        .await
        .expect_err("WSL is missing");
    assert_eq!(error.to_string(), "WSL is not installed yet.");
    assert!(!fetched.into_inner());
    assert!(
        !machine.calls().contains("powershell"),
        "{}",
        machine.calls()
    );
}

/// A download of `body` that matches its own pin.
#[cfg(unix)]
fn download_of(body: &str) -> Download {
    use sha2::Digest;
    Download {
        url: "https://example.invalid/draggy-sandbox-test-amd64.tar.zst".into(),
        fallbacks: Vec::new(),
        file: "draggy-sandbox-test-amd64.tar.zst".into(),
        size: body.len() as u64,
        sha256: hex::encode(sha2::Sha256::digest(body.as_bytes())),
    }
}

#[cfg(unix)]
#[tokio::test]
async fn the_image_is_imported_and_its_tarball_deleted() {
    let machine = fake::Machine::new();
    machine.program(
            "wsl/wslc.exe",
            r#"case "$1 $2" in "image inspect") echo "Образ не найден."; exit 1;; "image list") exit 0;; import*) exit 0;; esac"#,
        );
    let fetch = |_: Download, dest: PathBuf| async move { Ok(std::fs::write(dest, "image")?) };
    std::fs::write(machine.path("data").join(REQUESTED), "").expect("writes");
    let setup = machine.setup().with_download(download_of("image"));
    assert!(setup.resume_pending());
    setup.install(fetch).await.expect("imports");
    let tarball = machine
        .path("data")
        .join("draggy-sandbox-test-amd64.tar.zst");
    let import = format!(
        "{} import {} draggy-sandbox:test-amd64",
        machine.path("wsl/wslc.exe").display(),
        tarball.display()
    );
    assert!(
        machine.calls().lines().any(|line| line == import),
        "{}",
        machine.calls()
    );
    assert!(!tarball.exists(), "the tarball is deleted after the import");
    assert!(!setup.resume_pending());
}

/// Minimal and Standard published as tarballs of their own names.
#[cfg(unix)]
fn tiered(machine: &fake::Machine) -> Setup {
    let tarball = |tier: SandboxTier| Download {
        file: format!(
            "draggy-sandbox-{}-trixie-20261130-amd64.tar.zst",
            tier.as_str()
        ),
        ..download_of(tier.as_str())
    };
    machine.setup().with_images(
        Catalog::only(tarball(SandboxTier::Minimal))
            .with(SandboxTier::Standard, Some(tarball(SandboxTier::Standard))),
    )
}

/// WSL that has the images named in `has`, a file of image names, and imports by adding to it.
#[cfg(unix)]
fn images_wslc(machine: &fake::Machine) -> PathBuf {
    let has = machine.path("has");
    std::fs::write(&has, "").expect("writes");
    machine.program(
            "wsl/wslc.exe",
            &format!(
                r#"case "$1 $2" in "image inspect") grep -qx "$3" '{0}' && exit 0; echo "not found"; exit 1;; "image list") while read -r name; do echo "{{\"Repository\":\"${{name%%:*}}\",\"Tag\":\"${{name#*:}}\"}}"; done < '{0}';; "image remove") grep -vx "$4" '{0}' > '{0}.new'; mv '{0}.new' '{0}';; import*) echo "$3" >> '{0}';; esac"#,
                has.display()
            ),
        );
    has
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_sandbox_imports_standard_and_a_switch_imports_the_chosen_tier() {
    let machine = fake::Machine::new();
    images_wslc(&machine);
    let setup = tiered(&machine);
    assert_eq!(setup.tier(), SandboxTier::Standard);
    assert_eq!(setup.status().await, Status::Missing { bytes: 8 });
    let fetch = |download: Download, dest: PathBuf| async move {
        let body = download
            .file
            .split('-')
            .nth(2)
            .unwrap_or_default()
            .to_owned();
        Ok(std::fs::write(dest, body)?)
    };
    setup.install(fetch).await.expect("imports");
    assert!(
        machine
            .calls()
            .contains("draggy-sandbox:standard-trixie-20261130-amd64"),
        "{}",
        machine.calls()
    );
    assert_eq!(setup.status().await, Status::Ready);
    assert_eq!(
        setup
            .config(VmConfig {
                project: PathBuf::new(),
                network: false,
                vcpus: 1,
                ram_mib: 512
            })
            .image,
        "draggy-sandbox:standard-trixie-20261130-amd64"
    );

    setup.set_tier(SandboxTier::Minimal).expect("saves");
    assert_eq!(
        setup.status().await,
        Status::Missing { bytes: 7 },
        "asked again after the switch"
    );
    setup.install(fetch).await.expect("imports");
    assert_eq!(setup.tier(), SandboxTier::Minimal);
    assert_eq!(
        setup.image().as_deref(),
        Some("draggy-sandbox:minimal-trixie-20261130-amd64")
    );
    assert_eq!(setup.status().await, Status::Ready);

    let error = setup
        .install_tier(SandboxTier::Full, fetch)
        .await
        .expect_err("refused")
        .to_string();
    assert!(
        error.contains("full sandbox is not published yet"),
        "{error}"
    );
    assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice stays");
}

#[cfg(unix)]
#[tokio::test]
async fn an_image_from_before_tiers_stays_minimal_once_standard_is_published() {
    let machine = fake::Machine::new();
    let has = images_wslc(&machine);
    std::fs::write(&has, "draggy-sandbox:minimal-trixie-20261130-amd64\n").expect("writes");
    let setup = tiered(&machine);
    assert_eq!(
        setup.status().await,
        Status::Ready,
        "nothing to download again"
    );
    assert_eq!(setup.tier(), SandboxTier::Minimal);
    assert!(machine.path("data").join("tier.json").is_file());
}

#[cfg(unix)]
async fn fetch_tier(download: Download, dest: PathBuf) -> Result<(), SetupError> {
    let body = download
        .file
        .split('-')
        .nth(2)
        .unwrap_or_default()
        .to_owned();
    Ok(std::fs::write(dest, body)?)
}

#[cfg(unix)]
#[tokio::test]
async fn a_switch_that_fails_leaves_the_ready_tier_running() {
    let machine = fake::Machine::new();
    images_wslc(&machine);
    let setup = tiered(&machine);
    setup.install(fetch_tier).await.expect("imports");
    let error = setup
        .install_tier(SandboxTier::Minimal, |_, _| async {
            Err("cancelled".into())
        })
        .await
        .expect_err("fails")
        .to_string();
    assert!(error.contains("cancelled"), "{error}");
    assert_eq!(setup.tier(), SandboxTier::Standard);
    assert_eq!(setup.status().await, Status::Ready);
    assert_eq!(
        setup.image().as_deref(),
        Some("draggy-sandbox:standard-trixie-20261130-amd64")
    );

    setup
        .install_tier(SandboxTier::Minimal, fetch_tier)
        .await
        .expect("imports");
    assert_eq!(setup.tier(), SandboxTier::Minimal);
    // Back to an image WSL already has: nothing is downloaded.
    setup
        .install_tier(SandboxTier::Standard, |_, _| async {
            Err("no download".into())
        })
        .await
        .expect("already in WSL");
    assert_eq!(setup.tier(), SandboxTier::Standard);
    assert_eq!(setup.status().await, Status::Ready);
}

#[cfg(unix)]
#[tokio::test]
async fn an_image_from_before_tiers_stays_minimal_across_a_snapshot_bump() {
    let machine = fake::Machine::new();
    let has = images_wslc(&machine);
    std::fs::write(&has, "draggy-sandbox:trixie-20250101-amd64\n").expect("writes");
    let setup = tiered(&machine);
    assert_eq!(
        setup.status().await,
        Status::Missing { bytes: 7 },
        "the new Minimal, not Standard"
    );
    assert_eq!(setup.tier(), SandboxTier::Minimal);
    assert!(machine.path("data").join("tier.json").is_file());
}

#[cfg(unix)]
#[tokio::test]
async fn a_removal_deletes_every_sandbox_image_and_no_other() {
    let machine = fake::Machine::new();
    let has = images_wslc(&machine);
    let setup = tiered(&machine);
    let minimal = SandboxTier::Minimal;
    setup
        .install_tier(minimal, fetch_tier)
        .await
        .expect("imports");
    let kept = std::fs::read_to_string(&has).expect("images");
    std::fs::write(
        &has,
        format!("{kept}draggy-sandbox:trixie-20250101-amd64\ndebian:13\n"),
    )
    .expect("writes");
    let cut_off = machine.path("data").join("draggy-sandbox-x.tar.zst");
    std::fs::write(&cut_off, "half").expect("writes");
    setup.remove().await.expect("removes");
    assert_eq!(
        std::fs::read_to_string(&has).expect("images"),
        "debian:13\n"
    );
    assert!(!cut_off.exists());
    assert_eq!(setup.status().await, Status::Missing { bytes: 7 });
    assert_eq!(setup.tier(), SandboxTier::Minimal, "the choice is kept");
}

#[cfg(unix)]
#[tokio::test]
async fn a_check_during_a_removal_does_not_leave_the_sandbox_ready() {
    let machine = fake::Machine::new();
    images_wslc(&machine);
    let setup = Arc::new(tiered(&machine));
    setup
        .install_tier(SandboxTier::Minimal, fetch_tier)
        .await
        .expect("imports");
    // The removal pauses before the image goes, with a file to say so.
    let body = std::fs::read_to_string(machine.path("wsl/wslc.body")).expect("body");
    let going = machine.path("going");
    machine.program(
        "wsl/wslc.exe",
        &format!(
            "[ \"$1 $2\" = 'image remove' ] && touch '{}' && sleep 1\n{body}",
            going.display()
        ),
    );
    let removing = tokio::spawn({
        let setup = Arc::clone(&setup);
        async move { setup.remove().await }
    });
    while !going.exists() {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(setup.status().await, Status::Ready);
    removing.await.expect("joins").expect("removes");
    assert_eq!(setup.status().await, Status::Missing { bytes: 7 });
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_is_removed_while_a_container_is_left() {
    let machine = fake::Machine::new();
    let has = images_wslc(&machine);
    let setup = tiered(&machine);
    setup
        .install_tier(SandboxTier::Minimal, fetch_tier)
        .await
        .expect("imports");
    let kept = std::fs::read_to_string(&has).expect("images");
    let body = std::fs::read_to_string(machine.path("wsl/wslc.body")).expect("body");
    let ours = spawn::current_pid();
    for list in [
        format!(r#"echo '{{"Names":"draggy-{ours}-0"}}'; exit 0"#),
        "exit 1".to_owned(),
    ] {
        machine.program(
            "wsl/wslc.exe",
            &format!("if [ \"$1\" = list ]; then {list}; fi\n{body}"),
        );
        let error = setup.remove().await.expect_err("refuses").to_string();
        assert!(error.contains("nothing was removed"), "{error}");
        assert_eq!(std::fs::read_to_string(&has).expect("images"), kept);
    }
}

/// A resumed setup that fails would otherwise download the image again at every start without asking.
#[cfg(unix)]
#[tokio::test]
async fn a_failed_download_or_import_is_not_resumed_at_the_next_start() {
    let machine = fake::Machine::new();
    machine.program(
            "wsl/wslc.exe",
            r#"case "$1 $2" in "image inspect") echo "not found"; exit 1;; "image list") exit 0;; import*) echo "Access is denied."; exit 1;; esac"#,
        );
    let setup = machine.setup().with_download(download_of("image"));
    let offline = |_: Download, _: PathBuf| async { Err("offline".into()) };
    std::fs::write(machine.path("data").join(REQUESTED), "").expect("writes");
    setup.install(offline).await.expect_err("no download");
    assert!(!setup.resume_pending(), "a failed download");

    let fetch = |_: Download, dest: PathBuf| async move { Ok(std::fs::write(dest, "image")?) };
    std::fs::write(machine.path("data").join(REQUESTED), "").expect("writes");
    let error = setup
        .install(fetch)
        .await
        .expect_err("no import")
        .to_string();
    assert!(error.contains("Access is denied."), "{error}");
    assert!(!setup.resume_pending(), "a failed import");
}

/// Carries out the resume step every update runs, line by line from `hooks.nsi`, on the machine's folders.
#[cfg(unix)]
fn update_draggy(machine: &fake::Machine) {
    let (_, step) = HOOKS
        .split_once("!macro DRAGGY_RESUME_SANDBOX WSL_DIR DATA_DIR")
        .expect("the resume step");
    let (step, _) = step.split_once("!macroend").expect("its end");
    let mut applies = true;
    for line in step.lines().map(str::trim).filter(|line| !line.is_empty()) {
        let path = line.split('"').nth(1).map(|path| {
            let path = path
                .replace(r"${DATA_DIR}\sandbox\wsl", "data")
                .replace("${WSL_DIR}", "wsl");
            machine.path(&path.replace('\\', "/"))
        });
        match (line.split_whitespace().next(), path) {
            (Some("${If}" | "${AndIf}"), Some(path)) => applies &= path.exists(),
            (Some("${AndIfNot}"), Some(path)) => applies &= !path.exists(),
            (Some("FileOpen"), Some(path)) if applies => std::fs::write(path, "").expect("writes"),
            (Some("CreateDirectory" | "FileOpen" | "FileClose" | "${EndIf}"), _) => {}
            _ => panic!("the stand-in does not know {line}"),
        }
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_removed_sandbox_is_not_downloaded_again_after_an_update() {
    let machine = fake::Machine::new();
    let has = images_wslc(&machine);
    update_draggy(&machine);
    let setup = tiered(&machine);
    assert!(setup.resume_pending(), "never declined");
    setup.install(fetch_tier).await.expect("imports");

    setup.remove().await.expect("removes");
    update_draggy(&machine);
    assert!(!setup.resume_pending(), "removed");

    setup.install(fetch_tier).await.expect("imports");
    std::fs::write(&has, "").expect("writes");
    update_draggy(&machine);
    assert!(setup.resume_pending(), "set up by hand since");
}

#[cfg(unix)]
#[tokio::test]
async fn a_removal_that_cannot_be_noted_still_ends_the_waiting_setup() {
    let machine = fake::Machine::new();
    images_wslc(&machine);
    let setup = tiered(&machine);
    setup.install(fetch_tier).await.expect("imports");
    update_draggy(&machine);
    // A folder in the note's place fails the write, as a full disk does.
    std::fs::create_dir(machine.path("data").join(TURNED_DOWN)).expect("mkdir");
    setup.remove().await.expect_err("the note is not written");
    assert!(!setup.resume_pending(), "the next start downloads nothing");
}

#[cfg(unix)]
#[tokio::test]
async fn only_a_stopped_download_keeps_the_next_update_from_resuming() {
    let machine = fake::Machine::new();
    let has = images_wslc(&machine);
    let setup = tiered(&machine);
    let stopped = |_: Download, _: PathBuf| async { Err(SetupError::Cancelled) };
    let offline = |_: Download, _: PathBuf| async { Err("offline".into()) };

    setup.install(stopped).await.expect_err("stops");
    update_draggy(&machine);
    assert!(!setup.resume_pending(), "stopped");

    setup.install(offline).await.expect_err("no download");
    update_draggy(&machine);
    assert!(setup.resume_pending(), "failed by itself");

    setup.install(fetch_tier).await.expect("imports");
    let switched = setup.install_tier(SandboxTier::Minimal, stopped).await;
    switched.expect_err("stops");
    std::fs::write(&has, "").expect("writes");
    update_draggy(&machine);
    assert!(setup.resume_pending(), "only a switch was stopped");
}

/// Two requests at once, as after a page reload during the import: one download and one import serve both.
#[cfg(unix)]
#[tokio::test]
async fn an_install_asked_for_twice_at_once_imports_once() {
    let machine = fake::Machine::new();
    let imported = machine.path("imported");
    machine.program(
            "wsl/wslc.exe",
            &format!(
                r#"case "$1 $2" in "image inspect") [ -f '{0}' ] && exit 0; echo "not found"; exit 1;; "image list") exit 0;; import*) sleep 1; [ -f "$2" ] || {{ echo "Access is denied."; exit 1; }}; : > '{0}';; esac"#,
                imported.display()
            ),
        );
    let fetches = std::sync::atomic::AtomicUsize::new(0);
    let fetch = |_: Download, dest: PathBuf| {
        fetches.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        async move { Ok(std::fs::write(dest, "image")?) }
    };
    let setup = machine.setup().with_download(download_of("image"));
    let (first, second) = tokio::join!(setup.install(fetch), setup.install(fetch));
    assert_eq!((first, second), (Ok(()), Ok(())));
    assert_eq!(fetches.into_inner(), 1);
    let imports = machine
        .calls()
        .lines()
        .filter(|line| line.contains(" import "))
        .count();
    assert_eq!(imports, 1, "{}", machine.calls());
}

#[cfg(unix)]
#[tokio::test]
async fn wsl_is_installed_elevated_once_and_the_setup_resumes_after() {
    let machine = fake::Machine::new();
    let wslc = machine.path("wsl/wslc.exe");
    machine.program(
        "system/WindowsPowerShell/v1.0/powershell.exe",
        &format!(
            "printf '#!/bin/sh\\nexit 1\\n' > '{0}'; chmod +x '{0}'",
            wslc.display()
        ),
    );
    let setup = machine.setup();
    setup.install_wsl().await.expect("installs");
    let calls = machine.calls();
    let elevated: Vec<&str> = calls
        .lines()
        .filter(|line| line.contains("powershell"))
        .collect();
    assert_eq!(elevated.len(), 1, "{calls}");
    assert!(elevated[0].contains("Verb = 'runas'"), "{calls}");
    assert!(
        elevated[0].contains(&format!("'{}'", machine.path("system/wsl.exe").display())),
        "{calls}"
    );
    assert!(setup.resume_pending());

    let broken = fake::Machine::new();
    broken.program(
        "system/WindowsPowerShell/v1.0/powershell.exe",
        "echo 'Le service ne répond pas.' >&2; exit 1",
    );
    let error = broken.setup().install_wsl().await.expect_err("failed");
    assert_eq!(
        error,
        WslSetupError::Failed("WSL's installer failed: Le service ne répond pas.".into())
    );
    assert!(!broken.setup().resume_pending());
}

/// What the elevated step was called with, and a fake that answers `code` and leaves `wslc.exe` when told to.
#[cfg(unix)]
async fn elevated_once(
    machine: &fake::Machine,
    code: i32,
    installs: bool,
) -> (Vec<(PathBuf, &'static str)>, Result<(), WslSetupError>) {
    let calls = Mutex::new(Vec::new());
    let result = machine
        .setup()
        .install_wsl_with(|wsl, args| {
            calls.lock().expect("lock").push((wsl, args));
            if installs {
                machine.program("wsl/wslc.exe", "exit 1");
            }
            async move { Ok((Some(code), String::new())) }
        })
        .await;
    (calls.into_inner().expect("lock"), result)
}

#[cfg(unix)]
#[tokio::test]
async fn the_elevated_step_runs_the_installers_arguments_and_a_no_changes_nothing() {
    let machine = fake::Machine::new();
    let (calls, result) = elevated_once(&machine, DECLINED, false).await;
    assert_eq!(calls, [(machine.path("system/wsl.exe"), INSTALL_ARGS)]);
    assert_eq!(result, Err(WslSetupError::Declined));
    assert!(!machine.setup().resume_pending(), "no marker after a No");

    machine.program("wsl/wsl.exe", "exit 0");
    let (calls, result) = elevated_once(&machine, 0, true).await;
    assert_eq!(calls, [(machine.path("system/wsl.exe"), UPDATE_ARGS)]);
    assert_eq!(result, Ok(()));
    assert!(
        machine.setup().resume_pending(),
        "the import resumes by itself"
    );

    let (calls, result) = elevated_once(&machine, 0, true).await;
    assert!(calls.is_empty(), "WSL is set up, so nothing is elevated");
    assert_eq!(result, Ok(()));
}

#[cfg(unix)]
#[tokio::test]
async fn a_failed_install_while_windows_reports_no_internet_says_so() {
    let machine = fake::Machine::new();
    let powershell = "system/WindowsPowerShell/v1.0/powershell.exe";
    for (connectivity, offline) in [
        ("echo LocalNetwork; echo NoTraffic", true),
        ("exit 0", true),
        ("echo NoTraffic; echo Internet", false),
        (
            "echo 'Get-NetConnectionProfile : introuvable' >&2; exit 1",
            false,
        ),
    ] {
        machine.program(powershell, connectivity);
        let (_, result) = elevated_once(&machine, 1, false).await;
        let Err(error) = result else {
            panic!("installed");
        };
        assert_eq!(
            matches!(error, WslSetupError::Offline(_)),
            offline,
            "{connectivity}: {error}"
        );
    }
    assert!(machine.calls().contains("Get-NetConnectionProfile"));
    machine.program(powershell, "exit 0");
    let (_, result) = elevated_once(&machine, DECLINED, false).await;
    assert_eq!(
        result,
        Err(WslSetupError::Declined),
        "a No is not called offline"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn an_install_that_fails_while_windows_reports_no_internet_keeps_its_own_failure() {
    let machine = fake::Machine::new();
    machine.program(
        "system/WindowsPowerShell/v1.0/powershell.exe",
        "echo LocalNetwork; echo NoTraffic",
    );
    let result = machine
        .setup()
        .install_wsl_with(|_, _| async { Ok((Some(1), "Le service ne répond pas.".into())) })
        .await;
    let Err(error) = result else {
        panic!("installed");
    };
    assert!(
        error
            .to_string()
            .starts_with("WSL's installer failed: Le service ne répond pas."),
        "{error}"
    );
}

/// A machine with WSL containers whose data folder no sandbox setup ever touched.
#[cfg(unix)]
fn never_set_up(wslc: &str) -> fake::Machine {
    let machine = fake::Machine::new();
    std::fs::remove_dir(machine.path("data")).expect("empty");
    machine.program("wsl/wslc.exe", wslc);
    machine
}

#[cfg(unix)]
#[tokio::test]
async fn wsl_is_not_asked_before_a_setup_begins() {
    let machine = never_set_up("exit 0");
    let setup = machine.setup();
    let bytes = setup.download().expect("pinned").size;
    assert_eq!(setup.status().await, Status::Missing { bytes });
    assert_eq!(setup.last().await, Status::Missing { bytes });
    setup.sweep_runs().await;
    assert_eq!(machine.calls(), "", "any call boots WSL's VM");
    assert!(!machine.path("data").exists(), "a look leaves no trace");
}

#[cfg(unix)]
#[tokio::test]
async fn an_image_found_when_the_user_looks_is_known_at_the_next_start() {
    let machine = never_set_up("exit 0");
    let setup = machine.setup();
    assert!(matches!(setup.status().await, Status::Missing { .. }));
    setup.ask();
    assert_eq!(setup.status().await, Status::Ready);
    setup.ask();
    assert_eq!(setup.status().await, Status::Ready);
    assert_eq!(machine.calls().lines().count(), 1, "{}", machine.calls());
    assert_eq!(machine.setup().status().await, Status::Ready);
}

#[cfg(unix)]
#[tokio::test]
async fn a_look_that_finds_no_image_changes_nothing_for_the_next_start() {
    let machine = never_set_up(&french_wslc("true"));
    let setup = machine.setup();
    setup.ask();
    assert!(matches!(setup.status().await, Status::Missing { .. }));
    let calls = machine.calls();
    assert!(calls.contains(" image inspect "), "{calls}");
    assert!(matches!(
        machine.setup().status().await,
        Status::Missing { .. }
    ));
    assert_eq!(machine.calls(), calls, "the next start asked WSL");
}

#[cfg(unix)]
#[tokio::test]
async fn a_first_setup_works_without_a_look_before_it() {
    let machine = never_set_up(
        r#"case "$1 $2" in "image inspect") [ -f "$0.done" ] || exit 1;; import*) : > "$0.done";; esac; exit 0"#,
    );
    let setup = machine.setup().with_download(download_of("image"));
    assert!(matches!(setup.status().await, Status::Missing { .. }));
    let fetch = |_: Download, dest: PathBuf| async move { Ok(std::fs::write(dest, "image")?) };
    setup.install(fetch).await.expect("imports");
    assert_eq!(setup.status().await, Status::Ready);
    let next = machine.setup().with_download(download_of("image"));
    assert_eq!(next.status().await, Status::Ready);
}

#[cfg(unix)]
#[tokio::test]
async fn a_setup_that_cannot_work_here_is_explained_at_the_next_start() {
    let machine = never_set_up("echo 'Error code: HCS_E_SERVICE_NOT_AVAILABLE' >&2; exit 1");
    let setup = machine.setup();
    assert!(matches!(setup.status().await, Status::Missing { .. }));
    let fetch = |_: Download, _: PathBuf| async { panic!("nothing to download for") };
    assert!(setup.install(fetch).await.is_err());
    assert_eq!(
        machine.setup().status().await,
        Status::Unavailable {
            reason: Unavailable::NoVirtualization
        }
    );
}

/// The containers `sweep_runs` removed when Get-Process answers with `processes`.
#[cfg(unix)]
async fn swept(processes: &str) -> Vec<String> {
    let machine = fake::Machine::new();
    let ours = spawn::current_pid();
    machine.program(
            "wsl/wslc.exe",
            &format!(
                r#"[ "$1" = list ] && printf '%s\n' '{{"Names":"draggy-{ours}-0"}}' '{{"Names":"draggy-4294967295-3"}}'; exit 0"#
            ),
        );
    machine.program(
        "system/WindowsPowerShell/v1.0/powershell.exe",
        &processes.replace("OURS", &ours.to_string()),
    );
    machine.setup().sweep_runs().await;
    let wslc = machine.path("wsl/wslc.exe");
    machine
        .calls()
        .lines()
        .filter_map(|line| line.strip_prefix(&format!("{} remove --force ", wslc.display())))
        .map(str::to_owned)
        .collect()
}

#[cfg(unix)]
#[tokio::test]
async fn containers_of_gone_processes_are_swept() {
    assert_eq!(
        swept("printf '0\\r\\n4\\r\\nOURS\\r\\n'").await,
        ["draggy-4294967295-3"]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn nothing_is_swept_when_the_processes_cannot_be_listed() {
    assert!(swept("echo 'Accès refusé.' >&2; exit 1").await.is_empty());
    assert!(
        swept("echo 4; exit 0").await.is_empty(),
        "a list without this process"
    );
}
