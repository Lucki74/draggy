//! Repo map v2: a symbol index of a project kept in SQLite. Tree-sitter reads definitions and uses, PageRank over the
//! file graph ranks them for a map that fits a token budget, and BM25 over names and text answers code search.

mod index;
pub mod lang;
mod rank;
mod search;

pub use index::{Error, Refresh, RepoIndex, Result, Symbol};
pub use rank::Focus;
pub use search::{Embedder, Hit};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

/// One index per project folder for the whole process, so the app's two loops, the watcher and `draggy acp` share
/// it.
static OPEN: LazyLock<Mutex<HashMap<PathBuf, Arc<RepoIndex>>>> = LazyLock::new(Mutex::default);

/// The index of `root`, kept in a database under `cache_dir` named after the folder, opened once per process. The
/// folder `cache_dir` is in, Draggy's data folder, stays out of it.
pub fn shared(root: &Path, cache_dir: &Path) -> Result<Arc<RepoIndex>> {
    let root = dunce_canonical(root);
    let mut open = OPEN.lock().unwrap_or_else(|poison| poison.into_inner());
    if let Some(index) = open.get(&root) {
        return Ok(Arc::clone(index));
    }
    let db = cache_dir.join("repomap").join(format!(
        "{:016x}.db",
        fnv(root.to_string_lossy().as_bytes())
    ));
    let index = RepoIndex::open(&root, &db)?;
    let index = Arc::new(match cache_dir.parent() {
        Some(data) => index.without(data),
        None => index,
    });
    open.insert(root, Arc::clone(&index));
    Ok(index)
}

/// Tells every open index under which these paths fall that they changed, as the file watcher sees them.
pub fn changed(paths: &[PathBuf]) {
    let open = OPEN.lock().unwrap_or_else(|poison| poison.into_inner());
    for index in open.values() {
        let inside: Vec<&PathBuf> = paths
            .iter()
            .filter(|path| path.starts_with(index.root()))
            .collect();
        if !inside.is_empty() {
            index.mark_dirty(inside);
        }
    }
}

/// The real path without Windows' `\\?\` prefix, or the path as given when it does not resolve.
fn dunce_canonical(path: &Path) -> PathBuf {
    let Ok(real) = path.canonicalize() else {
        return path.to_path_buf();
    };
    let text = real.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => PathBuf::from(rest),
        _ => real,
    }
}

/// FNV-1a: a stable file name for a folder across builds, which `DefaultHasher` does not promise.
fn fnv(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3)
    })
}
