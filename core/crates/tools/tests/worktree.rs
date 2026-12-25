//! Task worktrees against a real git: two sessions edit one file apart and both merge back, a clash leaves
//! conflicts for the diff view, and pruning leaves nothing in `git worktree list`.

use std::fs;
use std::path::Path;

use draggy_tools::git::{GitRunner, SpawnRunner};
use draggy_tools::worktree::{MergeMode, MergeOutcome, PendingWork, Worktrees};

async fn git(cwd: &Path, args: &[&str]) -> String {
    let args: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let run = SpawnRunner.run(&args, cwd).await;
    assert_eq!(run.code, 0, "git {args:?}: {}", run.stderr);
    run.stdout
}

async fn repo() -> Option<tempfile::TempDir> {
    let dir = tempfile::tempdir().unwrap();
    let probe = SpawnRunner
        .run(&["--version".to_string()], dir.path())
        .await;
    if probe.missing {
        return None;
    }
    let root = dir.path();
    git(root, &["init", "-q", "-b", "main"]).await;
    git(root, &["config", "user.email", "test@example.com"]).await;
    git(root, &["config", "user.name", "Test"]).await;
    git(root, &["config", "core.autocrlf", "false"]).await;
    fs::write(root.join("notes.txt"), "one\ntwo\nthree\nfour\nfive\nsix\n").unwrap();
    git(root, &["add", "."]).await;
    git(root, &["commit", "-q", "-m", "start"]).await;
    Some(dir)
}

#[tokio::test]
async fn two_sessions_edit_one_file_and_both_merge_back() {
    let Some(dir) = repo().await else { return };
    let root = dir.path();
    let trees = Worktrees::new(SpawnRunner);
    let first = trees.create(root, "first").await.unwrap();
    let second = trees.create(root, "second").await.unwrap();
    assert_eq!(first.base_branch, "main");
    assert!(first.path.join("notes.txt").is_file());

    fs::write(
        first.path.join("notes.txt"),
        "ONE\ntwo\nthree\nfour\nfive\nsix\n",
    )
    .unwrap();
    fs::write(
        second.path.join("notes.txt"),
        "one\ntwo\nthree\nfour\nfive\nSIX\n",
    )
    .unwrap();
    fs::write(second.path.join("added.txt"), "new\n").unwrap();
    let diff = trees.diff(&second).await.unwrap();
    assert!(
        diff.contains("+SIX") && diff.contains("added.txt"),
        "{diff}"
    );

    // The parent never sees the worktrees folder.
    assert_eq!(git(root, &["status", "--porcelain"]).await.trim(), "");

    let landed = trees
        .merge_back(root, &first, MergeMode::FastForward, "First task")
        .await
        .unwrap();
    assert!(matches!(landed, MergeOutcome::Merged { .. }), "{landed:?}");
    // The base moved, so the second lands as a squash.
    let landed = trees
        .merge_back(root, &second, MergeMode::FastForward, "Second task")
        .await
        .unwrap();
    assert!(matches!(landed, MergeOutcome::Merged { .. }), "{landed:?}");
    let merged = fs::read_to_string(root.join("notes.txt")).unwrap();
    assert_eq!(merged, "ONE\ntwo\nthree\nfour\nfive\nSIX\n");
    assert!(root.join("added.txt").is_file());

    trees.prune(root, &first).await.unwrap();
    trees.prune(root, &second).await.unwrap();
    assert!(trees.list(root).await.unwrap().is_empty());
    let listed = git(root, &["worktree", "list", "--porcelain"]).await;
    assert!(!listed.contains(".draggy"), "{listed}");
    assert!(
        !git(root, &["branch", "--list", "draggy/*"])
            .await
            .contains("draggy/")
    );
}

#[tokio::test]
async fn a_clash_leaves_conflicts_for_the_diff_view() {
    let Some(dir) = repo().await else { return };
    let root = dir.path();
    let trees = Worktrees::new(SpawnRunner);
    let first = trees.create(root, "a").await.unwrap();
    let second = trees.create(root, "b").await.unwrap();
    fs::write(first.path.join("notes.txt"), "uno\n").unwrap();
    fs::write(second.path.join("notes.txt"), "eins\n").unwrap();
    trees
        .merge_back(root, &first, MergeMode::Squash, "A")
        .await
        .unwrap();
    let clash = trees
        .merge_back(root, &second, MergeMode::Squash, "B")
        .await
        .unwrap();
    assert_eq!(
        clash,
        MergeOutcome::Conflicts {
            files: vec!["notes.txt".to_string()]
        }
    );
    assert!(
        fs::read_to_string(root.join("notes.txt"))
            .unwrap()
            .contains("<<<<<<<")
    );
}

#[tokio::test]
async fn an_untouched_task_has_nothing_to_merge() {
    let Some(dir) = repo().await else { return };
    let root = dir.path();
    let trees = Worktrees::new(SpawnRunner);
    let task = trees.create(root, "idle").await.unwrap();
    assert_eq!(
        trees
            .merge_back(root, &task, MergeMode::Squash, "Idle")
            .await
            .unwrap(),
        MergeOutcome::Nothing
    );
    assert!(trees.create(root, "Bad Id").await.is_err());
}

#[tokio::test]
async fn a_task_names_the_work_that_removing_it_would_lose() {
    let Some(dir) = repo().await else { return };
    let root = dir.path();
    let trees = Worktrees::new(SpawnRunner);
    let task = trees.create(root, "work").await.unwrap();
    let work = |uncommitted, unmerged| PendingWork {
        uncommitted,
        unmerged,
    };
    assert_eq!(
        trees.pending(root, &task).await.unwrap(),
        work(false, false)
    );

    fs::write(task.path.join("new.txt"), "new\n").unwrap();
    assert_eq!(trees.pending(root, &task).await.unwrap(), work(true, false));

    git(&task.path, &["add", "."]).await;
    git(&task.path, &["commit", "-q", "-m", "new file"]).await;
    assert_eq!(trees.pending(root, &task).await.unwrap(), work(false, true));

    git(root, &["merge", "-q", "--ff-only", &task.branch]).await;
    assert_eq!(
        trees.pending(root, &task).await.unwrap(),
        work(false, false)
    );

    // Commits made off the task's branch go with the worktree too.
    git(&task.path, &["switch", "-q", "--detach"]).await;
    fs::write(task.path.join("new.txt"), "newer\n").unwrap();
    git(&task.path, &["commit", "-q", "-a", "-m", "off the branch"]).await;
    assert_eq!(trees.pending(root, &task).await.unwrap(), work(false, true));

    git(root, &["branch", "-m", "main", "trunk"]).await;
    assert!(trees.pending(root, &task).await.is_err());
}

#[cfg(unix)]
#[tokio::test]
async fn no_repository_hook_runs_for_a_task() {
    use std::os::unix::fs::PermissionsExt;
    let Some(dir) = repo().await else { return };
    let root = dir.path();
    let out = tempfile::tempdir().unwrap();
    let hooks = tempfile::tempdir().unwrap();
    for name in [
        "post-checkout",
        "post-index-change",
        "post-commit",
        "post-merge",
        "reference-transaction",
    ] {
        let command = |from: &str| {
            format!(
                "echo ran > '{}'",
                out.path().join(format!("{from}-{name}")).display()
            )
        };
        let file = hooks.path().join(name);
        fs::write(&file, format!("#!/bin/sh\n{}\n", command("folder"))).unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o755)).unwrap();
        // Git 2.54 and later also read hooks from the config.
        git(
            root,
            &[
                "config",
                &format!("hook.{name}.local.command"),
                &command("config"),
            ],
        )
        .await;
        git(root, &["config", &format!("hook.{name}.local.event"), name]).await;
    }
    git(
        root,
        &[
            "config",
            "core.hooksPath",
            &hooks.path().display().to_string(),
        ],
    )
    .await;
    let ran = || {
        fs::read_dir(out.path())
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .collect::<Vec<_>>()
    };
    // The control: plain git runs them, so the check below means something.
    git(root, &["branch", "side"]).await;
    git(root, &["switch", "-q", "side"]).await;
    git(root, &["switch", "-q", "main"]).await;
    assert!(!ran().is_empty());
    for marker in ran() {
        fs::remove_file(marker).unwrap();
    }

    let trees = Worktrees::new(SpawnRunner);
    let task = trees.create(root, "hooked").await.unwrap();
    fs::write(task.path.join("notes.txt"), "changed\n").unwrap();
    trees.diff(&task).await.unwrap();
    let landed = trees
        .merge_back(root, &task, MergeMode::FastForward, "Work")
        .await
        .unwrap();
    assert!(matches!(landed, MergeOutcome::Merged { .. }), "{landed:?}");
    trees.prune(root, &task).await.unwrap();
    assert_eq!(ran(), Vec::<std::path::PathBuf>::new());
}
