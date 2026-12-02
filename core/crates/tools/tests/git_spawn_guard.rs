//! Keeps every git Draggy starts behind `SpawnRunner::run` in `core/crates/tools/src/git.rs`, which asks the sandbox's
//! git guard which repository to use. A git started anywhere else could run a repository a VM guest made.

use std::fs;
use std::path::{Path, PathBuf};

use regex::Regex;

const ALLOWED: &str = "crates/tools/src/git.rs";

fn git_spawn() -> Regex {
    Regex::new(
        r#"(?:spawn::run|exec_hidden|hidden_command|spawn_hidden|Command::new)\s*\(\s*"git(?:\.exe)?""#,
    )
    .expect("pattern")
}

#[test]
fn git_starts_only_in_the_guarded_runner() {
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let app = core.join("../app/src-tauri/src");
    assert!(app.is_dir(), "the app's Rust is not at {}", app.display());
    let mut roots = vec![app];
    for dir in fs::read_dir(core.join("crates")).expect("crates").flatten() {
        roots.push(dir.path().join("src"));
    }

    let pattern = git_spawn();
    let mut spawns = Vec::new();
    for root in roots {
        for file in rust_files(&root) {
            let text = fs::read_to_string(&file)
                .unwrap_or_default()
                .replace("\r\n", "\n");
            let code = without_tests(&text);
            let name = file.strip_prefix(&core).unwrap_or(&file).to_path_buf();
            for found in pattern.find_iter(code) {
                let line = code[..found.start()].matches('\n').count() + 1;
                spawns.push((name.clone(), line));
            }
        }
    }
    assert_eq!(spawns.len(), 1, "git starts outside {ALLOWED}: {spawns:?}");
    assert_eq!(spawns[0].0, Path::new(ALLOWED), "{spawns:?}");
}

/// The file up to its test module, which may start git to set up a repository.
fn without_tests(text: &str) -> &str {
    text.find("#[cfg(test)]\nmod ")
        .map_or(text, |start| &text[..start])
}

fn rust_files(root: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn the_pattern_catches_each_way_to_start_git() {
    let pattern = git_spawn();
    for line in [
        r#"spawn::run("git", &argv, options)"#,
        "spawn::exec_hidden(\n    \"git\",\n    &args,",
        r#"hidden_command("git.exe", &args, |_| {})"#,
        r#"Command::new("git")"#,
    ] {
        assert!(pattern.is_match(line), "{line}");
    }
    assert!(!pattern.is_match(r#"json!({ "bin": "git" })"#));
}
