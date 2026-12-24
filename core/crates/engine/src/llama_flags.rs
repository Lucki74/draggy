//! The flags a llama-server build accepts, read from its own `--help` so a newer flag never reaches an older engine.
//! Kept in memory and on disk, since asking starts the GPU backends.

use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, UNIX_EPOCH};

use regex::Regex;
use serde_json::{Value, json};

use crate::command::{CommandRunner, ProcessSpec};

/// The file the flags are kept in beside the other engine files.
pub const FLAGS_FILE: &str = "engine-flags.json";
const HELP_TIMEOUT: Duration = Duration::from_secs(20);
/// Raised when the help text is read differently, so an answer saved by an older version is asked for again.
const FLAGS_FORMAT: u64 = 2;
/// llama-server still lists an option it dropped, with this text, and exits when it is passed.
const REMOVED: &str = "the argument has been removed";
/// A build that lists this few flags did not answer the question, so nothing is trusted from it.
const MIN_FLAGS: usize = 21;

static FLAG: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"--[a-z0-9][a-z0-9-]*").ok());
static SPEC_TYPES: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?m)^--spec-type[ \t]+(\S+)").ok());

/// The flags each binary answered, by the key that identifies that build. A None answer is kept too.
#[derive(Debug, Default)]
pub struct FlagCache {
    entries: tokio::sync::Mutex<HashMap<String, Option<BTreeSet<String>>>>,
}

impl FlagCache {
    pub fn new() -> Self {
        Self::default()
    }
}

/// Identifies a build by its path, size and modification time, so replacing the file asks again.
fn cache_key(binary: &Path) -> Option<String> {
    let meta = fs::metadata(binary).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0.0, |since| since.as_secs_f64() * 1000.0);
    Some(format!(
        "{}|{}|{}",
        binary.to_string_lossy(),
        meta.len(),
        mtime
    ))
}

/// The flags a build accepts, or None when it could not be asked or did not list enough to be believed.
pub async fn engine_flags<R: CommandRunner>(
    runner: &R,
    cache: &FlagCache,
    binary: &Path,
    env: &[(String, String)],
    cache_dir: Option<&Path>,
) -> Option<BTreeSet<String>> {
    let key = cache_key(binary)?;
    let mut entries = cache.entries.lock().await;
    if let Some(found) = entries.get(&key) {
        return found.clone();
    }
    let found = match read_saved(cache_dir, &key) {
        Some(flags) => Some(flags),
        None => ask(runner, binary, env, cache_dir, &key).await,
    };
    entries.insert(key, found.clone());
    found
}

/// The flags kept on disk for this exact build, or None when there is no usable copy.
fn read_saved(cache_dir: Option<&Path>, key: &str) -> Option<BTreeSet<String>> {
    let text = fs::read_to_string(cache_dir?.join(FLAGS_FILE)).ok()?;
    let saved: Value = serde_json::from_str(&text).ok()?;
    if saved.get("format")?.as_u64()? != FLAGS_FORMAT || saved.get("key")?.as_str()? != key {
        return None;
    }
    let flags = saved.get("flags")?.as_array()?;
    Some(
        flags
            .iter()
            .filter_map(|flag| flag.as_str().map(str::to_owned))
            .collect(),
    )
}

/// The flags a help text offers, without the ones it lists as removed. `--spec-type` also gives an entry for each value
/// it takes, as `--spec-type=draft-simple`, since an older build has the flag but not every value.
fn parse_help(text: &str) -> BTreeSet<String> {
    let (Some(flag), Some(spec_types)) = (FLAG.as_ref(), SPEC_TYPES.as_ref()) else {
        return BTreeSet::new();
    };
    let names = |part: &str| -> Vec<String> {
        flag.find_iter(part)
            .map(|found| found.as_str().to_owned())
            .collect()
    };
    let mut flags: BTreeSet<String> = names(text).into_iter().collect();

    // An option starts at the margin and its description is indented, so its own names come before the removal text.
    let mut option = String::new();
    for line in text.lines() {
        if line.starts_with('-') {
            option.clear();
        }
        option.push_str(line);
        option.push('\n');
        if let Some(at) = option.find(REMOVED) {
            for name in names(&option[..at]) {
                flags.remove(&name);
            }
            option.clear();
        }
    }

    if let Some(values) = spec_types.captures(text).and_then(|found| found.get(1)) {
        flags.extend(
            values
                .as_str()
                .split(['[', ']', '|', ','])
                .filter(|value| !value.is_empty())
                .map(|value| format!("--spec-type={value}")),
        );
    }
    flags
}

/// Asks the build for its `--help`, and keeps the answer when it lists enough flags.
async fn ask<R: CommandRunner>(
    runner: &R,
    binary: &Path,
    env: &[(String, String)],
    cache_dir: Option<&Path>,
    key: &str,
) -> Option<BTreeSet<String>> {
    let spec = ProcessSpec {
        program: binary.to_path_buf(),
        args: vec!["--help".to_owned()],
        cwd: binary
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map(PathBuf::from),
        env: Some(env.to_vec()),
        timeout: HELP_TIMEOUT,
    };
    let text = runner
        .run(spec)
        .await
        .map(|output| format!("{}\n{}", output.stdout, output.stderr))
        .unwrap_or_default();
    let flags = parse_help(&text);
    if flags.len() < MIN_FLAGS {
        return None;
    }
    if let Some(dir) = cache_dir {
        let saved = json!({
            "format": FLAGS_FORMAT,
            "key": key,
            "flags": flags.iter().collect::<Vec<_>>(),
        });
        if let Err(error) = fs::write(dir.join(FLAGS_FILE), saved.to_string()) {
            tracing::debug!(target: "engine.llama", error = %error, "engine flags not saved");
        }
    }
    Some(flags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::CommandOutput;
    use std::sync::Mutex;

    /// Answers `--help` with a fixed text and counts the questions asked.
    struct HelpRunner {
        text: String,
        asked: Mutex<u32>,
    }

    impl CommandRunner for HelpRunner {
        async fn run(&self, spec: ProcessSpec) -> Option<CommandOutput> {
            assert_eq!(spec.args, vec!["--help".to_owned()]);
            *self.asked.lock().expect("count") += 1;
            Some(CommandOutput {
                success: true,
                stdout: self.text.clone(),
                stderr: String::new(),
            })
        }
    }

    fn many_flags(extra: &[&str]) -> String {
        let mut lines: Vec<String> = (0..25).map(|i| format!("  --flag-{i} value")).collect();
        lines.extend(extra.iter().map(|flag| format!("  {flag}")));
        lines.join("\n")
    }

    fn stand_in(dir: &Path) -> PathBuf {
        let binary = dir.join("llama-server");
        fs::write(&binary, "not run in these tests").expect("binary");
        binary
    }

    #[tokio::test]
    async fn the_build_is_asked_once_and_the_answer_is_kept_on_disk() {
        let dir = tempfile::tempdir().expect("temp dir");
        let binary = stand_in(dir.path());
        let runner = HelpRunner {
            text: many_flags(&["--moe-cache-fit"]),
            asked: Mutex::new(0),
        };
        let cache = FlagCache::new();
        let flags = engine_flags(&runner, &cache, &binary, &[], Some(dir.path()))
            .await
            .expect("flags");
        assert!(flags.contains("--moe-cache-fit"));
        assert!(dir.path().join(FLAGS_FILE).exists());

        // A fresh cache, as a later launch has, reads the saved answer instead of asking again.
        let again = engine_flags(&runner, &FlagCache::new(), &binary, &[], Some(dir.path()))
            .await
            .expect("saved flags");
        assert_eq!(again, flags);
        assert_eq!(*runner.asked.lock().expect("count"), 1);
    }

    #[tokio::test]
    async fn a_build_that_lists_too_few_flags_is_not_trusted() {
        let dir = tempfile::tempdir().expect("temp dir");
        let binary = stand_in(dir.path());
        let runner = HelpRunner {
            text: "--only-one".to_owned(),
            asked: Mutex::new(0),
        };
        let flags = engine_flags(&runner, &FlagCache::new(), &binary, &[], Some(dir.path())).await;
        assert!(flags.is_none());
        assert!(!dir.path().join(FLAGS_FILE).exists());
    }

    #[tokio::test]
    async fn a_missing_binary_has_no_flags_and_is_not_asked() {
        let dir = tempfile::tempdir().expect("temp dir");
        let runner = HelpRunner {
            text: many_flags(&[]),
            asked: Mutex::new(0),
        };
        let absent = dir.path().join("absent");
        assert!(
            engine_flags(&runner, &FlagCache::new(), &absent, &[], None)
                .await
                .is_none()
        );
        assert_eq!(*runner.asked.lock().expect("count"), 0);
    }

    /// The speculative-decoding part of the real `--help` of llama.cpp builds 13648 and 8681.
    const HELP_13648: &str = include_str!("../tests/help/llama-server-b13648.txt");
    const HELP_8681: &str = include_str!("../tests/help/llama-server-b8681.txt");

    #[test]
    fn an_option_the_help_lists_as_removed_is_not_offered() {
        let flags = parse_help(HELP_13648);
        for removed in [
            "--draft",
            "--draft-n",
            "--draft-max",
            "--draft-min",
            "--draft-n-min",
            "--spec-ngram-size-n",
            "--spec-ngram-min-hits",
        ] {
            assert!(!flags.contains(removed), "{removed}");
        }
        // The names the removal text points to, and the options after it, are still offered.
        for offered in [
            "--spec-draft-n-max",
            "--spec-draft-n-min",
            "--spec-draft-ngl",
            "--spec-draft-model",
            "--model-draft",
            "--spec-ngram-mod-n-max",
            "--spec-default",
            "--moe-cache-fit",
        ] {
            assert!(flags.contains(offered), "{offered}");
        }
    }

    #[test]
    fn windows_line_ends_change_nothing() {
        let windows = HELP_13648.replace('\n', "\r\n");
        assert_eq!(parse_help(&windows), parse_help(HELP_13648));
    }

    #[test]
    fn an_older_build_keeps_the_names_it_still_takes() {
        let flags = parse_help(HELP_8681);
        assert!(flags.contains("--draft-max") && flags.contains("--draft-min"));
        assert!(flags.contains("--gpu-layers-draft"));
        assert!(!flags.contains("--spec-draft-n-max"));
    }

    #[test]
    fn the_speculation_types_are_the_ones_the_build_takes() {
        let new = parse_help(HELP_13648);
        assert!(new.contains("--spec-type=draft-simple") && new.contains("--spec-type=draft-mtp"));
        let old = parse_help(HELP_8681);
        assert!(old.contains("--spec-type=ngram-mod") && old.contains("--spec-type=none"));
        assert!(!old.contains("--spec-type=draft-simple"));
        assert!(!old.contains("--spec-type=draft-mtp"));
    }

    #[tokio::test]
    async fn an_answer_an_older_version_saved_is_asked_for_again() {
        let dir = tempfile::tempdir().expect("temp dir");
        let binary = stand_in(dir.path());
        let saved = json!({
            "key": cache_key(&binary).expect("key"),
            "flags": ["--draft-max"],
        });
        fs::write(dir.path().join(FLAGS_FILE), saved.to_string()).expect("saved");
        let runner = HelpRunner {
            text: HELP_13648.to_owned(),
            asked: Mutex::new(0),
        };
        let flags = engine_flags(&runner, &FlagCache::new(), &binary, &[], Some(dir.path()))
            .await
            .expect("flags");
        assert!(!flags.contains("--draft-max"));
        assert_eq!(*runner.asked.lock().expect("count"), 1);
    }
}
