//! Task worktrees against a real git: two sessions edit one file apart and both merge back, a clash leaves
//! conflicts for the diff view, and pruning leaves nothing in `git worktree list`.

use std::fs;
use std::path::Path;

use draggy_tools::git::{GitRunner, SpawnRunner};
use draggy_tools::worktree::{MergeMode, MergeOutcome, PendingWork, TaskWorktree, Worktrees};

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

/// A repository with a task that changed notes.txt and added added.txt, and a project whose user has staged one
/// change to other.txt and made another one since. `moved` lands a commit on the base branch in between.
async fn staged_beside_a_task(moved: bool) -> Option<(tempfile::TempDir, TaskWorktree)> {
    let dir = repo().await?;
    let root = dir.path();
    fs::write(root.join("other.txt"), "base\n").unwrap();
    git(root, &["add", "."]).await;
    git(root, &["commit", "-q", "-m", "other"]).await;
    let task = Worktrees::new(SpawnRunner)
        .create(root, "work")
        .await
        .unwrap();
    fs::write(
        task.path.join("notes.txt"),
        "ONE\ntwo\nthree\nfour\nfive\nsix\n",
    )
    .unwrap();
    fs::write(task.path.join("added.txt"), "new\n").unwrap();
    if moved {
        fs::write(root.join("notes.txt"), "one\ntwo\nthree\nfour\nfive\nSIX\n").unwrap();
        git(root, &["commit", "-q", "-a", "-m", "moved"]).await;
    }
    fs::write(root.join("other.txt"), "staged\n").unwrap();
    git(root, &["add", "other.txt"]).await;
    fs::write(root.join("other.txt"), "staged\nand edited\n").unwrap();
    // Git would put this back unstaged after a merge.
    git(root, &["config", "merge.autoStash", "true"]).await;
    Some((dir, task))
}

/// The branch, the index and the files the user would see change.
async fn state(root: &Path) -> [String; 4] {
    [
        git(root, &["rev-parse", "HEAD"]).await,
        git(root, &["status", "--porcelain"]).await,
        git(root, &["diff", "--cached"]).await,
        git(root, &["diff"]).await,
    ]
}

#[tokio::test]
async fn staged_changes_stay_staged_and_out_of_the_merge() {
    for (moved, mode) in [
        (false, MergeMode::Squash),
        (true, MergeMode::Squash),
        (false, MergeMode::FastForward),
        (true, MergeMode::FastForward),
    ] {
        let Some((dir, task)) = staged_beside_a_task(moved).await else {
            return;
        };
        let root = dir.path();
        let [head, before @ ..] = state(root).await;
        let landed = Worktrees::new(SpawnRunner)
            .merge_back(root, &task, mode, "Work")
            .await
            .unwrap();
        assert!(matches!(landed, MergeOutcome::Merged { .. }), "{landed:?}");
        let [_, after @ ..] = state(root).await;
        assert_eq!(after, before, "moved: {moved}, {mode:?}");
        let committed = git(root, &["log", "-1", "--format=%s %P", "--name-only"]).await;
        assert_eq!(
            committed.split_whitespace().collect::<Vec<_>>(),
            ["Work", head.trim(), "added.txt", "notes.txt"],
            "moved: {moved}, {mode:?}"
        );
        assert!(root.join("added.txt").is_file());
        if moved {
            let notes = fs::read_to_string(root.join("notes.txt")).unwrap();
            assert_eq!(notes, "ONE\ntwo\nthree\nfour\nfive\nSIX\n");
        }
    }
}

#[tokio::test]
async fn a_task_that_took_in_the_moved_branch_leaves_staged_changes_out_too() {
    let Some((dir, task)) = staged_beside_a_task(true).await else {
        return;
    };
    let root = dir.path();
    git(&task.path, &["add", "."]).await;
    git(&task.path, &["commit", "-q", "-m", "task"]).await;
    git(&task.path, &["merge", "-q", "main", "-m", "take in main"]).await;
    let [_, before @ ..] = state(root).await;
    Worktrees::new(SpawnRunner)
        .merge_back(root, &task, MergeMode::Squash, "Work")
        .await
        .unwrap();
    let [_, after @ ..] = state(root).await;
    assert_eq!(after, before);
    let committed = git(root, &["show", "--format=", "--name-only", "HEAD"]).await;
    assert_eq!(committed, "added.txt\nnotes.txt\n");
}

#[tokio::test]
async fn a_file_changed_on_both_sides_refuses_and_changes_nothing() {
    // Git itself lets through the task's own content, a folder where the task has a file, and names in another case.
    for (path, content, staged, ignore_case) in [
        ("notes.txt", "mine\n", true, false),
        ("notes.txt", "mine\n", false, false),
        ("added.txt", "mine\n", false, false),
        (
            "notes.txt",
            "ONE\ntwo\nthree\nfour\nfive\nsix\n",
            true,
            false,
        ),
        ("added.txt/inside.txt", "mine\n", true, false),
        ("Added.txt", "mine\n", true, true),
        ("Added.txt", "mine\n", false, true),
        ("ADDED.txt/inside.txt", "mine\n", true, true),
        ("ÉTÉ.txt", "mine\n", true, true),
    ] {
        for mode in [MergeMode::Squash, MergeMode::FastForward] {
            let Some((dir, task)) = staged_beside_a_task(false).await else {
                return;
            };
            let root = dir.path();
            fs::write(task.path.join("été.txt"), "new\n").unwrap();
            if ignore_case {
                git(root, &["config", "core.ignoreCase", "true"]).await;
            }
            let file = root.join(path);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, content).unwrap();
            if staged {
                git(root, &["add", path]).await;
            }
            let (before, task_before) = (state(root).await, state(&task.path).await);
            let refused = Worktrees::new(SpawnRunner)
                .merge_back(root, &task, mode, "Work")
                .await
                .expect_err(path);
            let named = refused.0.to_lowercase().contains(&path.to_lowercase());
            assert!(named, "{path}, staged: {staged}: {refused}");
            assert_eq!(state(root).await, before, "{path}, staged: {staged}");
            assert_eq!(state(&task.path).await, task_before);
            assert_eq!(fs::read_to_string(&file).unwrap(), content);
        }
    }
}

/// Only where the disk keeps case can both files exist.
#[cfg(target_os = "linux")]
#[tokio::test]
async fn names_in_another_case_are_other_files_where_case_counts() {
    let Some((dir, task)) = staged_beside_a_task(false).await else {
        return;
    };
    let root = dir.path();
    git(root, &["config", "core.ignoreCase", "false"]).await;
    fs::write(root.join("Added.txt"), "mine\n").unwrap();
    git(root, &["add", "Added.txt"]).await;
    let [_, before @ ..] = state(root).await;
    Worktrees::new(SpawnRunner)
        .merge_back(root, &task, MergeMode::Squash, "Work")
        .await
        .unwrap();
    let [_, after @ ..] = state(root).await;
    assert_eq!(after, before);
}

#[tokio::test]
async fn a_clash_beside_staged_changes_refuses_and_leaves_them() {
    let Some((dir, task)) = staged_beside_a_task(true).await else {
        return;
    };
    let root = dir.path();
    fs::write(task.path.join("notes.txt"), "all new\n").unwrap();
    let before = state(root).await;
    let trees = Worktrees::new(SpawnRunner);
    let refused = trees
        .merge_back(root, &task, MergeMode::Squash, "Work")
        .await
        .unwrap_err();
    assert!(refused.0.contains("nothing staged"), "{refused}");
    assert_eq!(state(root).await, before);

    // Without them the conflict is left for the diff view, and unstaged changes elsewhere stay.
    git(root, &["reset", "-q"]).await;
    let clash = trees
        .merge_back(root, &task, MergeMode::Squash, "Work")
        .await
        .unwrap();
    assert_eq!(
        clash,
        MergeOutcome::Conflicts {
            files: vec!["notes.txt".to_string()]
        }
    );
    assert_eq!(
        fs::read_to_string(root.join("other.txt")).unwrap(),
        "staged\nand edited\n"
    );
}

#[tokio::test]
async fn a_task_whose_work_is_already_on_the_branch_has_nothing_to_merge() {
    let Some((dir, task)) = staged_beside_a_task(false).await else {
        return;
    };
    let root = dir.path();
    fs::remove_file(task.path.join("added.txt")).unwrap();
    // Not a copy: that keeps the file's time on Windows, and git may then see no change in a file of the same size.
    let work = fs::read(task.path.join("notes.txt")).unwrap();
    fs::write(root.join("notes.txt"), work).unwrap();
    git(root, &["commit", "-q", "-m", "same", "--", "notes.txt"]).await;
    let before = state(root).await;
    assert_eq!(
        Worktrees::new(SpawnRunner)
            .merge_back(root, &task, MergeMode::Squash, "Work")
            .await
            .unwrap(),
        MergeOutcome::Nothing
    );
    assert_eq!(state(root).await, before);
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

#[tokio::test]
async fn a_task_adds_one_line_to_the_exclude_file_and_keeps_the_rest_as_it_was() {
    let Some(dir) = repo().await else { return };
    let file = dir.path().join(".git").join("info").join("exclude");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    // A name in Latin-1, and no line end after the last pattern.
    let before = b"# mine\r\ncaf\xe9/\r\nsecret.env";
    fs::write(&file, before).unwrap();
    let trees = Worktrees::new(SpawnRunner);

    trees.create(dir.path(), "first").await.unwrap();
    let once = fs::read(&file).unwrap();
    trees.create(dir.path(), "second").await.unwrap();

    assert!(once.starts_with(before), "{once:?}");
    let added = String::from_utf8(once[before.len()..].to_vec()).unwrap();
    assert_eq!(added.trim().lines().count(), 1, "{added:?}");
    assert!(
        added.starts_with('\n') && added.ends_with('\n'),
        "{added:?}"
    );
    assert_eq!(fs::read(&file).unwrap(), once);
    assert_eq!(git(dir.path(), &["status", "--porcelain"]).await.trim(), "");
}

#[cfg(unix)]
#[tokio::test]
async fn an_exclude_file_that_cannot_be_read_is_left_alone() {
    use std::os::unix::fs::PermissionsExt;
    let Some(dir) = repo().await else { return };
    let file = dir.path().join(".git").join("info").join("exclude");
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, "secret.env\n").unwrap();
    let allow = |mode| fs::set_permissions(&file, fs::Permissions::from_mode(mode)).unwrap();
    allow(0o200);
    // An administrator reads it all the same.
    if fs::read(&file).is_ok() {
        return;
    }

    let refused = Worktrees::new(SpawnRunner).create(dir.path(), "task").await;

    allow(0o600);
    assert!(refused.is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "secret.env\n");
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
