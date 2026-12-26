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
