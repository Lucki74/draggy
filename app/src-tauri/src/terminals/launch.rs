//! What a command starts with on this computer, and where the app finds the helpers it ships.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// The program a command starts with.
pub struct Spawn<'a> {
    pub file: &'a Path,
    pub args: &'a [String],
    pub verbatim: bool,
    pub cwd: &'a Path,
    pub env: &'a BTreeMap<String, String>,
}

/// What to start, owned, so it can wait for a task to begin.
#[derive(Clone, Debug)]
pub struct Launch {
    pub file: PathBuf,
    pub args: Vec<String>,
    pub verbatim: bool,
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
}

impl Launch {
    pub fn direct(spawn: &Spawn<'_>) -> Self {
        Self {
            file: spawn.file.to_path_buf(),
            args: spawn.args.to_vec(),
            verbatim: spawn.verbatim,
            cwd: spawn.cwd.to_path_buf(),
            env: spawn.env.clone(),
        }
    }
}

/// A helper the app ships under `sandbox/`, such as the VM launcher on Linux and macOS; in debug builds also the dev
/// build. The app starts the macOS launcher from inside its bundle, as it does node.
pub fn find_launcher(resource_dir: Option<&Path>, name: &str) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = resource_dir {
        candidates.push(dir.join("sandbox").join(name));
    }
    // The source tree's build is a dev convenience: a release app must never run a binary from there.
    #[cfg(debug_assertions)]
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("sandbox")
            .join("target")
            .join("release")
            .join(name),
    );
    candidates.into_iter().find(|path| path.is_file())
}

/// Draggy's documentation, which every sandbox VM mounts read-only: the resource folder in a packaged build, also the
/// source tree's in a debug one.
pub fn docs_root(resource_dir: Option<&Path>) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Some(dir) = resource_dir {
        candidates.push(dir.join("docs"));
    }
    #[cfg(debug_assertions)]
    candidates.push(source_docs());
    candidates.into_iter().find(|path| path.is_dir())
}

#[cfg(debug_assertions)]
fn source_docs() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("websites")
        .join("docs")
        .join("src")
}

/// Resolves symlinks and 8.3 names; the path as given when it cannot be resolved.
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub fn inside(root: &Path, target: &Path) -> bool {
    real(target).starts_with(real(root))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn the_docs_ship_with_their_language_folders() {
        let conf: Value =
            serde_json::from_str(include_str!("../../tauri.conf.json")).expect("conf");
        assert_eq!(
            conf["bundle"]["resources"]["../../websites/docs/src/"],
            json!("docs/")
        );
        // A platform file that names the folder would replace or drop it there.
        for platform in [
            include_str!("../../tauri.linux.conf.json"),
            include_str!("../../tauri.macos.conf.json"),
            include_str!("../../tauri.release.conf.json"),
            include_str!("../../tauri.release.unix.conf.json"),
        ] {
            let conf: Value = serde_json::from_str(platform).expect("conf");
            assert!(
                conf["bundle"]["resources"]
                    .get("../../websites/docs/src/")
                    .is_none()
            );
        }
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../websites/docs/src");
        for language in ["en", "es", "fr", "ru"] {
            assert!(source.join(language).is_dir(), "{language}");
        }
    }

    #[test]
    fn the_installed_docs_come_before_the_source_tree() {
        let resources = tempfile::tempdir().expect("temp dir");
        let installed = resources.path().join("docs");
        #[cfg(debug_assertions)]
        assert_eq!(docs_root(Some(resources.path())), Some(source_docs()));
        std::fs::create_dir(&installed).expect("mkdir");
        assert_eq!(docs_root(Some(resources.path())), Some(installed));
    }
}
