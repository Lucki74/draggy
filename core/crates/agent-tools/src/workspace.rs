//! The project folder a headless host works in, shared by the file, command, git and task tools: where paths resolve,
//! which variables commands start without, and the runtime async tools are driven on.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use draggy_agent::task_manager::CancelSignal;
use draggy_tools::files::{
    Checkpoint, CheckpointStore, NewCheckpoint, Recycler, StoreError, content_hash,
};
use draggy_tools::fs_guard::{Guard, ResolveOptions};
use draggy_tools::spawn::{CancelToken, is_variable_in};
use serde_json::Value;
use tokio::runtime::Handle;

/// How often a running command or wait looks for a stop.
pub const CANCEL_POLL: Duration = Duration::from_millis(50);

/// One project folder and the services its tools run on.
#[derive(Clone)]
pub struct WorkspaceContext {
    pub root: PathBuf,
    pub guard: Guard,
    /// Drives git, commands and waits. A call may come from any thread.
    pub runtime: Handle,
    /// Variables a command never inherits, such as the provider key this process read.
    pub scrub_keys: Vec<String>,
}

impl WorkspaceContext {
    pub fn new(root: PathBuf, runtime: Handle) -> Self {
        Self {
            root,
            guard: Guard::new([]),
            runtime,
            scrub_keys: Vec::new(),
        }
    }

    /// Keeps the tools out of what `guard` protects, such as the host's own data folder.
    pub fn with_guard(mut self, guard: Guard) -> Self {
        self.guard = guard;
        self
    }

    pub fn with_scrub_keys(mut self, keys: Vec<String>) -> Self {
        self.scrub_keys = keys;
        self
    }

    /// A path the file tools may touch, checked as the local file tools check it, in the plain form an editor opens.
    pub fn resolve(
        &self,
        requested: &str,
        must_exist: bool,
        op: &'static str,
    ) -> Result<PathBuf, String> {
        let options = ResolveOptions {
            must_exist,
            create_parents: !must_exist,
            op,
        };
        self.guard
            .resolve_within(std::slice::from_ref(&self.root), requested, options)
            .map(strip_verbatim)
            .map_err(|refusal| refusal.to_string())
    }

    /// This process's variables without the scrubbed keys. Only those are held back: ssh-agent, gh and cloud CLIs
    /// still need their own variables.
    pub fn base_env(&self) -> Vec<(OsString, OsString)> {
        std::env::vars_os()
            .filter(|(name, _)| !is_variable_in(name, &self.scrub_keys))
            .collect()
    }

    /// Waits for `future`, firing `token` once `cancel` is aborted.
    pub fn block_until_cancelled<F: Future>(
        &self,
        cancel: &CancelSignal,
        token: CancelToken,
        future: F,
    ) -> F::Output {
        let stop = cancel.clone();
        crate::web::block_on(&self.runtime, async move {
            let watcher = self.runtime.spawn(async move {
                while !stop.is_aborted() {
                    tokio::time::sleep(CANCEL_POLL).await;
                }
                token.cancel();
            });
            let output = future.await;
            watcher.abort();
            output
        })
    }
}

/// Windows canonical paths start with `\\?\`, which shells and the model read badly; a plain drive path is the same.
pub fn strip_verbatim(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    match text.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

/// A string argument, or empty when the model left it out or sent something else.
pub(crate) fn text<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or_default()
}

/// A flag the model may send as a boolean or as the string "true", as the app reads it.
pub(crate) fn flag(args: &Value, key: &str) -> bool {
    matches!(args.get(key), Some(Value::Bool(true))) || text(args, key) == "true"
}

/// A headless run has no undo, so changes are not recorded; the write path gets the hashes it asks for and nothing is
/// kept.
pub struct NoCheckpoints;

impl CheckpointStore for NoCheckpoints {
    fn keep(&self, bytes: &[u8]) -> Result<String, StoreError> {
        Ok(content_hash(bytes))
    }

    fn read(&self, _hash: &str) -> Option<Vec<u8>> {
        None
    }

    fn add(&self, _entry: &NewCheckpoint) -> Result<i64, StoreError> {
        Ok(0)
    }

    fn get(&self, _id: i64) -> Result<Option<Checkpoint>, StoreError> {
        Ok(None)
    }

    fn drop_checkpoint(&self, _id: i64) -> Result<(), StoreError> {
        Ok(())
    }
}

/// No headless tool deletes, so nothing is ever recycled; a call would be a bug, and it refuses.
pub struct NoRecycler;

impl Recycler for NoRecycler {
    fn recycle(&self, path: &Path) -> io::Result<()> {
        Err(io::Error::other(format!(
            "the CLI does not delete files: {}",
            path.display()
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_verbatim_drive_path_reads_plain_and_unc_stays() {
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\C:\p")),
            PathBuf::from(r"C:\p")
        );
        assert_eq!(
            strip_verbatim(PathBuf::from(r"\\?\UNC\host\share")),
            PathBuf::from(r"\\?\UNC\host\share")
        );
        assert_eq!(strip_verbatim(PathBuf::from("/p")), PathBuf::from("/p"));
    }
}
