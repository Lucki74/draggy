//! The pinned Codex app-server, downloaded on first sign-in and checked against digests shipped in the app. A `codex`
//! on PATH is ignored: it is usually an npm shim, and of whatever version the user has.

use std::path::Path;

use crate::account::supervisor::RuntimeUnavailable;
use crate::install_fs::{Download, FileView, InstallFs, Progress, SingleFlight, stream_to_file};

pub const VERSION: &str = "0.157.1";
const RELEASES: &str = "https://github.com/openai/codex/releases/download";

/// Each release archive's name, digest and size, from the release's own metadata.
pub const ASSETS: [(&str, &str, &str, u64); 6] = [
    (
        "win32-x64",
        "x86_64-pc-windows-msvc.exe.zip",
        "85ca951a6859757fe425407c4afe3ee1c59f3d35f739cdbd3be109393493048c",
        79_967_102,
    ),
    (
        "win32-arm64",
        "aarch64-pc-windows-msvc.exe.zip",
        "6c63db9e1b7f8f1395235c818a606e85348fe2c82c52d9eb67926d7adabe2cdb",
        73_709_402,
    ),
    (
        "darwin-x64",
        "x86_64-apple-darwin.tar.gz",
        "21bbe629d147e3ef965550a4a248aaab29c21336ec8b21df65177c7c459d2646",
        79_136_797,
    ),
    (
        "darwin-arm64",
        "aarch64-apple-darwin.tar.gz",
        "a427487e775e3053feacb9dee699439e36e1dac2fe9516fa5c22e922fcc70d60",
        72_664_357,
    ),
    (
        "linux-x64",
        "x86_64-unknown-linux-musl.tar.gz",
        "4bccc8c9f59dbbc473ce602ec9ef332e9e763d04ef4e1a3c206bfb9f132e7234",
        83_275_904,
    ),
    (
        "linux-arm64",
        "aarch64-unknown-linux-musl.tar.gz",
        "c9bd7ae2864a11f324eb99dfd6a3260865894739c2014024805baabd0f4659d3",
        77_526_660,
    ),
];

/// One archive to download: where from, what its bytes must hash to, and how big it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
}

/// The latest release, as GitHub describes it.
pub const LATEST_URL: &str = "https://api.github.com/repos/openai/codex/releases/latest";

/// A release to install: its version and each archive's platform, target, digest and size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub assets: Vec<(String, String, String, u64)>,
}

impl Release {
    /// The release this app ships digests for, which works with no network.
    pub fn shipped() -> Self {
        Self {
            version: VERSION.to_owned(),
            assets: ASSETS
                .iter()
                .map(|(key, target, sha, size)| {
                    (
                        (*key).to_owned(),
                        (*target).to_owned(),
                        (*sha).to_owned(),
                        *size,
                    )
                })
                .collect(),
        }
    }

    fn table(&self) -> Vec<(&str, &str, &str, u64)> {
        self.assets
            .iter()
            .map(|(key, target, sha, size)| (key.as_str(), target.as_str(), sha.as_str(), *size))
            .collect()
    }

    /// The archive for a platform, or None when the release has none.
    pub fn asset(&self, platform: &str, arch: &str) -> Option<Asset> {
        asset_at(&self.version, &self.table(), platform, arch)
    }
}

/// The release GitHub's JSON describes, keeping the archives Draggy knows by name and their published digests.
pub fn parse_release(text: &str) -> Option<Release> {
    let release: serde_json::Value = serde_json::from_str(text).ok()?;
    if release.get("draft").and_then(serde_json::Value::as_bool) == Some(true)
        || release
            .get("prerelease")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
    {
        return None;
    }
    let version = release.get("tag_name")?.as_str()?.strip_prefix("rust-v")?;
    if !is_version(version) {
        return None;
    }
    let published = release.get("assets")?.as_array()?;
    let assets: Vec<(String, String, String, u64)> = ASSETS
        .iter()
        .filter_map(|(key, target, _, _)| {
            let name = format!("codex-app-server-{target}");
            let found = published.iter().find(|asset| {
                asset.get("name").and_then(serde_json::Value::as_str) == Some(&name)
            })?;
            let sha = found.get("digest")?.as_str()?.strip_prefix("sha256:")?;
            let hex = sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit());
            let size = found.get("size")?.as_u64()?;
            hex.then(|| {
                (
                    (*key).to_owned(),
                    (*target).to_owned(),
                    sha.to_ascii_lowercase(),
                    size,
                )
            })
        })
        .collect();
    (!assets.is_empty()).then(|| Release {
        version: version.to_owned(),
        assets,
    })
}

/// A dotted version of numbers only, such as 0.174.0, so it can never step outside its folder or URL.
pub fn is_version(text: &str) -> bool {
    !text.is_empty()
        && text
            .split('.')
            .all(|part| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether `a` is a later version than `b`. Anything that is not a version is never later.
pub fn newer(a: &str, b: &str) -> bool {
    if !is_version(a) || !is_version(b) {
        return false;
    }
    let parts =
        |text: &str| -> Vec<u64> { text.split('.').map(|p| p.parse().unwrap_or(0)).collect() };
    parts(a) > parts(b)
}

/// The archive for a platform and architecture, or None where there is no build.
pub fn asset_for(platform: &str, arch: &str) -> Option<Asset> {
    asset_at(VERSION, &ASSETS, platform, arch)
}

fn asset_at(
    version: &str,
    table: &[(&str, &str, &str, u64)],
    platform: &str,
    arch: &str,
) -> Option<Asset> {
    let key = format!("{platform}-{arch}");
    let (_, target, sha256, size) = table.iter().find(|(name, _, _, _)| *name == key)?;
    let name = format!("codex-app-server-{target}");
    Some(Asset {
        url: format!("{RELEASES}/rust-v{version}/{name}"),
        name,
        sha256: (*sha256).to_owned(),
        size: *size,
    })
}

fn bin_dir(app_data: &str) -> String {
    Path::new(app_data)
        .join("codex")
        .join("bin")
        .to_string_lossy()
        .into_owned()
}

/// The folder one pin installs into.
pub fn install_dir(app_data: &str) -> String {
    version_dir(app_data, VERSION)
}

fn version_dir(app_data: &str, version: &str) -> String {
    Path::new(&bin_dir(app_data))
        .join(version)
        .to_string_lossy()
        .into_owned()
}

/// The app-server in a folder. The archive holds one file named after the target, whatever the OS.
fn server_in(dir: &str, files: &dyn FileView) -> Option<String> {
    files
        .list(dir)?
        .iter()
        .find(|name| name.starts_with("codex-app-server") && !is_archive_or_part(name))
        .map(|name| Path::new(dir).join(name).to_string_lossy().into_owned())
}

/// The latest installed version at or past the pin, or None.
pub fn installed_version(app_data: &str, files: &dyn FileView) -> Option<String> {
    files
        .list(&bin_dir(app_data))?
        .into_iter()
        .filter(|name| is_version(name) && !newer(VERSION, name))
        .filter(|name| server_in(&version_dir(app_data, name), files).is_some())
        .reduce(|best, name| if newer(&name, &best) { name } else { best })
}

/// The installed executable at or past the pin, or None.
pub fn installed_binary(app_data: &str, files: &dyn FileView) -> Option<String> {
    let version = installed_version(app_data, files)?;
    server_in(&version_dir(app_data, &version), files)
}

fn is_archive_or_part(name: &str) -> bool {
    name.ends_with(".zip") || name.ends_with(".tar.gz") || name.ends_with(".part")
}

/// Unpacks an archive file into a folder. The shell backs this with the engine installer's extractor, which reads the
/// archive from disk.
pub trait Unpack {
    fn unpack(&mut self, archive: &str, dir: &str, fs: &mut dyn InstallFs) -> Result<(), String>;
}

/// Resolves to the app-server, downloading and verifying it first if needed. Callers at once share one install.
#[allow(clippy::too_many_arguments)]
pub fn ensure(
    flight: &SingleFlight<Result<String, RuntimeUnavailable>>,
    app_data: &str,
    platform: &str,
    arch: &str,
    download: &mut dyn Download,
    unpack: &mut dyn Unpack,
    fs: &mut dyn InstallFs,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<String, RuntimeUnavailable> {
    ensure_release(
        flight,
        &Release::shipped(),
        app_data,
        platform,
        arch,
        download,
        unpack,
        fs,
        on_progress,
    )
}

/// `ensure` for a given release, such as the latest one: what is installed is kept, else the release installs.
#[allow(clippy::too_many_arguments)]
pub fn ensure_release(
    flight: &SingleFlight<Result<String, RuntimeUnavailable>>,
    release: &Release,
    app_data: &str,
    platform: &str,
    arch: &str,
    download: &mut dyn Download,
    unpack: &mut dyn Unpack,
    fs: &mut dyn InstallFs,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<String, RuntimeUnavailable> {
    if let Some(existing) = installed_binary(app_data, fs) {
        return Ok(existing);
    }
    flight.run(app_data, || {
        install_version(
            &release.version,
            &release.table(),
            app_data,
            platform,
            arch,
            download,
            unpack,
            fs,
            on_progress,
        )
    })
}

/// Installs a later release over the one on disk; a release no later than it changes nothing. A running app-server
/// keeps working, and the next one started is the new build.
#[allow(clippy::too_many_arguments)]
pub fn update(
    flight: &SingleFlight<Result<String, RuntimeUnavailable>>,
    release: &Release,
    app_data: &str,
    platform: &str,
    arch: &str,
    download: &mut dyn Download,
    unpack: &mut dyn Unpack,
    fs: &mut dyn InstallFs,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<String, RuntimeUnavailable> {
    let current = installed_version(app_data, fs);
    if current
        .as_deref()
        .is_some_and(|current| !newer(&release.version, current))
    {
        return installed_binary(app_data, fs)
            .ok_or_else(|| RuntimeUnavailable("Codex is not installed".to_owned()));
    }
    flight.run(app_data, || {
        install_version(
            &release.version,
            &release.table(),
            app_data,
            platform,
            arch,
            download,
            unpack,
            fs,
            on_progress,
        )
    })
}

/// Downloads, verifies, unpacks and installs the pinned app-server. A digest that differs leaves nothing to run.
pub fn install(
    app_data: &str,
    platform: &str,
    arch: &str,
    download: &mut dyn Download,
    unpack: &mut dyn Unpack,
    fs: &mut dyn InstallFs,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<String, RuntimeUnavailable> {
    install_with(
        &ASSETS,
        app_data,
        platform,
        arch,
        download,
        unpack,
        fs,
        on_progress,
    )
}

/// `install`, with the release table given: the shipped table is `ASSETS`, and a test brings its own digests.
#[allow(clippy::too_many_arguments)]
pub fn install_with(
    table: &[(&str, &str, &str, u64)],
    app_data: &str,
    platform: &str,
    arch: &str,
    download: &mut dyn Download,
    unpack: &mut dyn Unpack,
    fs: &mut dyn InstallFs,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<String, RuntimeUnavailable> {
    if let Some(existing) = installed_binary(app_data, fs) {
        return Ok(existing);
    }
    install_version(
        VERSION,
        table,
        app_data,
        platform,
        arch,
        download,
        unpack,
        fs,
        on_progress,
    )
}

#[allow(clippy::too_many_arguments)]
fn install_version(
    version: &str,
    table: &[(&str, &str, &str, u64)],
    app_data: &str,
    platform: &str,
    arch: &str,
    download: &mut dyn Download,
    unpack: &mut dyn Unpack,
    fs: &mut dyn InstallFs,
    on_progress: &mut dyn FnMut(Progress),
) -> Result<String, RuntimeUnavailable> {
    if !is_version(version) {
        return Err(RuntimeUnavailable(format!(
            "Codex has no release {version}"
        )));
    }
    let Some(asset) = asset_at(version, table, platform, arch) else {
        return Err(RuntimeUnavailable(format!(
            "Codex has no build for {platform} {arch}"
        )));
    };
    let dir = version_dir(app_data, version);
    let staging = format!("{dir}.part");
    fs.remove_tree(&staging);
    fs.make_dir(&staging);
    let archive = Path::new(&staging)
        .join(&asset.name)
        .to_string_lossy()
        .into_owned();
    // The raw download error carries no code, as the reference rejects with it unchanged.
    let mut body = match download.open(&asset.url) {
        Ok(body) => body,
        Err(error) => {
            fs.remove_tree(&staging);
            return Err(RuntimeUnavailable(error.message));
        }
    };
    if let Err(error) = stream_to_file(&mut *body, &archive, asset.size, fs, on_progress) {
        fs.remove_tree(&staging);
        return Err(RuntimeUnavailable(error.message));
    }
    // Checked here as well as in the download, so a change there can never let an unchecked binary run.
    if fs.sha256(&archive).as_deref() != Some(asset.sha256.as_str()) {
        fs.remove_tree(&staging);
        return Err(RuntimeUnavailable(format!(
            "Checksum mismatch for {}",
            asset.name
        )));
    }
    if let Err(message) = unpack.unpack(&archive, &staging, fs) {
        fs.remove_tree(&staging);
        return Err(RuntimeUnavailable(message));
    }
    fs.remove_tree(&archive);
    fs.remove_tree(&dir);
    fs.rename(&staging, &dir).map_err(RuntimeUnavailable)?;
    let binary = server_in(&dir, fs)
        .ok_or_else(|| RuntimeUnavailable("The Codex archive held no app-server".to_owned()))?;
    if platform != "win32" {
        fs.set_executable(&binary);
    }
    // A server still running keeps its folder until the next install; the newest version is the one that starts.
    let parent = bin_dir(app_data);
    for old in fs.list(&parent).unwrap_or_default() {
        if old != version {
            fs.remove_tree(&Path::new(&parent).join(&old).to_string_lossy());
        }
    }
    Ok(binary)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;
    use std::thread;

    use super::*;
    use crate::install_fs::memory::{ChunkedDownload, FULL, MemFs, joined};
    use crate::install_fs::sha256_hex;

    /// Writes one app-server file into the folder, as the release archive holds it.
    struct Unpacker;

    impl Unpack for Unpacker {
        fn unpack(
            &mut self,
            _archive: &str,
            dir: &str,
            fs: &mut dyn InstallFs,
        ) -> Result<(), String> {
            fs.write_file(
                &format!("{dir}/codex-app-server-x86_64-unknown-linux-musl"),
                b"app",
            )
        }
    }

    struct Empty;

    impl Unpack for Empty {
        fn unpack(
            &mut self,
            _archive: &str,
            _dir: &str,
            _fs: &mut dyn InstallFs,
        ) -> Result<(), String> {
            Ok(())
        }
    }

    const APP: &str = "/data/Draggy";
    const TARGET: &str = "x86_64-unknown-linux-musl.tar.gz";

    #[test]
    fn names_the_release_archive_for_each_platform() {
        let linux = asset_for("linux", "x64").expect("linux x64 has a build");
        assert_eq!(
            linux.name,
            "codex-app-server-x86_64-unknown-linux-musl.tar.gz"
        );
        assert_eq!(
            linux.url,
            format!("{RELEASES}/rust-v{VERSION}/codex-app-server-{TARGET}")
        );
        assert!(asset_for("win32", "x64").is_some_and(|a| a.name.ends_with(".exe.zip")));
        assert!(asset_for("freebsd", "x64").is_none());
    }

    #[test]
    fn finds_the_app_server_and_never_an_archive() {
        let mut fs = MemFs::default();
        fs.make_dir(&install_dir(APP));
        fs.write_file(
            &format!("{}/codex-app-server-x.tar.gz", install_dir(APP)),
            b"archive",
        )
        .expect("written");
        assert_eq!(installed_binary(APP, &fs), None);
        fs.write_file(&format!("{}/codex-app-server-x", install_dir(APP)), b"app")
            .expect("written");
        assert_eq!(
            installed_binary(APP, &fs),
            Some(joined(&install_dir(APP), &["codex-app-server-x"]))
        );
    }

    #[test]
    fn downloads_verifies_unpacks_and_installs_once() {
        let archive = b"release archive".to_vec();
        let sha = sha256_hex(&archive);
        let table = [("linux-x64", TARGET, sha.as_str(), 15_u64)];
        let mut fs = MemFs::default();
        let mut download = ChunkedDownload {
            chunks: vec![archive],
            ..ChunkedDownload::default()
        };
        let binary = install_with(
            &table,
            APP,
            "linux",
            "x64",
            &mut download,
            &mut Unpacker,
            &mut fs,
            &mut |_| {},
        );
        let expected = joined(
            &install_dir(APP),
            &["codex-app-server-x86_64-unknown-linux-musl"],
        );
        assert_eq!(binary, Ok(expected.clone()));
        assert!(fs.is_executable(&expected));
        assert!(!fs.has_tree(&format!("{}.part", install_dir(APP))));

        let again = install_with(
            &table,
            APP,
            "linux",
            "x64",
            &mut download,
            &mut Unpacker,
            &mut fs,
            &mut |_| {},
        );
        assert_eq!(again, Ok(expected));
        assert_eq!(
            download.opened, 1,
            "an installed pin is not downloaded again"
        );
    }

    #[test]
    fn refuses_an_archive_whose_digest_differs() {
        let table = [("linux-x64", TARGET, "0", 3_u64)];
        let mut fs = MemFs::default();
        let mut download = ChunkedDownload {
            chunks: vec![b"other".to_vec()],
            ..ChunkedDownload::default()
        };
        let result = install_with(
            &table,
            APP,
            "linux",
            "x64",
            &mut download,
            &mut Unpacker,
            &mut fs,
            &mut |_| {},
        );
        assert_eq!(
            result,
            Err(RuntimeUnavailable(
                "Checksum mismatch for codex-app-server-x86_64-unknown-linux-musl.tar.gz"
                    .to_owned()
            ))
        );
        assert!(!fs.has_tree(&install_dir(APP)));
    }

    #[test]
    fn a_disk_that_fills_up_while_unpacking_is_named_and_leaves_nothing() {
        let archive = b"archive".to_vec();
        let sha = sha256_hex(&archive);
        let table = [("linux-x64", TARGET, sha.as_str(), 7_u64)];
        let mut fs = MemFs {
            room: Some(archive.len()),
            ..MemFs::default()
        };
        let mut download = ChunkedDownload {
            chunks: vec![archive],
            ..ChunkedDownload::default()
        };
        let result = install_with(
            &table,
            APP,
            "linux",
            "x64",
            &mut download,
            &mut Unpacker,
            &mut fs,
            &mut |_| {},
        );
        assert_eq!(result, Err(RuntimeUnavailable(FULL.to_owned())));
        assert!(!fs.has_tree(&format!("{}.part", install_dir(APP))));
    }

    #[test]
    fn says_so_when_the_archive_holds_no_app_server() {
        let archive = b"empty".to_vec();
        let sha = sha256_hex(&archive);
        let table = [("linux-x64", TARGET, sha.as_str(), 5_u64)];
        let mut fs = MemFs::default();
        let mut download = ChunkedDownload {
            chunks: vec![archive],
            ..ChunkedDownload::default()
        };
        let result = install_with(
            &table,
            APP,
            "linux",
            "x64",
            &mut download,
            &mut Empty,
            &mut fs,
            &mut |_| {},
        );
        assert_eq!(
            result,
            Err(RuntimeUnavailable(
                "The Codex archive held no app-server".to_owned()
            ))
        );
    }

    #[test]
    fn a_second_caller_waits_for_the_install_already_running() {
        let archive = b"release archive".to_vec();
        let sha = sha256_hex(&archive);
        let flight: Arc<SingleFlight<Result<String, RuntimeUnavailable>>> =
            Arc::new(SingleFlight::default());
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let leader = {
            let flight = Arc::clone(&flight);
            thread::spawn(move || {
                let mut fs = MemFs::default();
                let mut download = ChunkedDownload {
                    chunks: vec![archive],
                    ..ChunkedDownload::default()
                };
                let table = [("linux-x64", TARGET, sha.as_str(), 15_u64)];
                flight.run(APP, || {
                    let _ = started_tx.send(());
                    let _ = release_rx.recv();
                    install_with(
                        &table,
                        APP,
                        "linux",
                        "x64",
                        &mut download,
                        &mut Unpacker,
                        &mut fs,
                        &mut |_| {},
                    )
                })
            })
        };
        started_rx.recv().expect("the leader started");
        let follower = {
            let flight = Arc::clone(&flight);
            thread::spawn(move || flight.run(APP, || unreachable!("the follower never installs")))
        };
        while flight.waiters(APP) == 0 {
            thread::yield_now();
        }
        release_tx.send(()).expect("the leader is waiting");
        let expected = joined(
            &install_dir(APP),
            &["codex-app-server-x86_64-unknown-linux-musl"],
        );
        assert_eq!(leader.join().expect("leader joins"), Ok(expected.clone()));
        assert_eq!(follower.join().expect("follower joins"), Ok(expected));
    }

    #[test]
    fn a_github_release_gives_the_archives_draggy_knows_with_their_digests() {
        let sha = "A".repeat(64);
        let text = format!(
            r#"{{"tag_name":"rust-v0.174.0","prerelease":false,"assets":[
                {{"name":"codex-app-server-{TARGET}","digest":"sha256:{sha}","size":9}},
                {{"name":"codex-app-server-x86_64-pc-windows-msvc.exe.zip","digest":"md5:nope","size":9}},
                {{"name":"codex-app-server-package-{TARGET}","digest":"sha256:{sha}","size":9}}]}}"#
        );
        let release = parse_release(&text).expect("release");
        assert_eq!(release.version, "0.174.0");
        assert_eq!(release.assets.len(), 1);
        let asset = release.asset("linux", "x64").expect("linux archive");
        assert_eq!(
            asset.url,
            format!("{RELEASES}/rust-v0.174.0/codex-app-server-{TARGET}")
        );
        assert_eq!(asset.sha256, "a".repeat(64));
        assert!(release.asset("win32", "x64").is_none());
        assert!(parse_release(&text.replace("rust-v0.174.0", "rust-v0.174.0-alpha")).is_none());
        assert!(
            parse_release(&text.replace(r#""prerelease":false"#, r#""prerelease":true"#)).is_none()
        );
    }

    #[test]
    fn a_later_release_installs_beside_the_pin_and_takes_over() {
        let bytes = b"codex archive".to_vec();
        let sha = sha256_hex(&bytes);
        let mut fs = MemFs::default();
        fs.write_file(
            &format!(
                "{}/codex-app-server-x86_64-unknown-linux-musl",
                install_dir(APP)
            ),
            b"pin",
        )
        .expect("written");
        let release = Release {
            version: "9.0.0".to_owned(),
            assets: vec![("linux-x64".to_owned(), TARGET.to_owned(), sha, 13)],
        };
        let flight = SingleFlight::default();
        let mut download = ChunkedDownload {
            chunks: vec![bytes],
            ..ChunkedDownload::default()
        };
        let updated = update(
            &flight,
            &release,
            APP,
            "linux",
            "x64",
            &mut download,
            &mut Unpacker,
            &mut fs,
            &mut |_| {},
        );
        let binary = joined(
            APP,
            &[
                "codex",
                "bin",
                "9.0.0",
                "codex-app-server-x86_64-unknown-linux-musl",
            ],
        );
        assert_eq!(updated, Ok(binary.clone()));
        assert_eq!(installed_version(APP, &fs).as_deref(), Some("9.0.0"));
        assert_eq!(installed_binary(APP, &fs), Some(binary.clone()));

        let mut idle = ChunkedDownload::default();
        let again = update(
            &flight,
            &release,
            APP,
            "linux",
            "x64",
            &mut idle,
            &mut Unpacker,
            &mut fs,
            &mut |_| {},
        );
        assert_eq!(again, Ok(binary));
        assert_eq!(idle.opened, 0);
    }
}
