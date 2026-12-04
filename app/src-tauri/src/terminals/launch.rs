//! What a command starts with on this computer, and where the app finds the helpers it ships.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

/// Told to the model when a command or hook asks for a sandbox this system has none of, so it asks the user instead.
pub const NO_SANDBOX: &str = "This system has no sandbox yet, so the command was not run. Ask with request_outside_sandbox to run it with the user's approval.";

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

/// A helper the app ships under `sandbox/`, such as Linux's VM launcher; in debug builds also the dev build.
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

/// Resolves symlinks and 8.3 names; the path as given when it cannot be resolved.
fn real(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

pub fn inside(root: &Path, target: &Path) -> bool {
    real(target).starts_with(real(root))
}
