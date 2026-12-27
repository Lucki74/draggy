//! The list of changed files against real repositories: complete whatever its size, with texts loadable one by one.

use std::fs;
use std::path::{Path, PathBuf};

use draggy_tools::fs_guard::Guard;
use draggy_tools::git::{
    ChangedFile, Changes, ChangesQuery, Compared, Git, GitError, Kind, describe_changes,
};

fn git(root: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "core.autocrlf=false",
        ])
        .args(["-c", "protocol.file.allow=always"])
        .args(args)
        .current_dir(root)
        .output()
        .expect("git starts");
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "git {args:?}: {said}");
    String::from_utf8_lossy(&output.stdout).trim().to_owned()
}

fn write(root: &Path, name: &str, text: impl AsRef<[u8]>) {
    let path = root.join(name);
    fs::create_dir_all(path.parent().expect("a parent")).expect("folders");
    fs::write(path, text).expect("a file");
}

/// A repository with nothing in it yet.
fn empty_repo() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().expect("a folder");
    let root = dir.path().join("repo");
    fs::create_dir(&root).expect("the project");
    git(&root, &["init", "-q", "-b", "main", "."]);
    (dir, root)
}

fn repo(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let (dir, root) = empty_repo();
    for (name, text) in files {
        write(&root, name, text);
    }
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "first"]);
    (dir, root)
}

const UNCOMMITTED: ChangesQuery<'static> = ChangesQuery {
    compared: Compared::LastCommit,
    path: None,
    from: None,
    ignore_whitespace: false,
};

async fn try_ask(root: &Path, query: ChangesQuery<'_>) -> Result<Changes, GitError> {
    Git::default().changes(root, &query, |_| true).await
}

async fn ask(root: &Path, query: ChangesQuery<'_>) -> Changes {
    try_ask(root, query).await.expect("the changes")
}

fn named<'a>(changes: &'a Changes, path: &str) -> &'a ChangedFile {
    let found = changes.files.iter().find(|file| file.path == path);
    found.unwrap_or_else(|| panic!("no {path:?} in {:?}", changes.files))
}

fn text(file: &ChangedFile) -> &str {
    file.diff.as_deref().expect("the text")
}

fn lines(count: usize, word: &str) -> String {
    (0..count).map(|line| format!("{word} {line}\n")).collect()
}

#[tokio::test]
async fn staged_unstaged_and_new_files_are_all_uncommitted() {
    let (_dir, root) = repo(&[("both.txt", "one\ntwo\n"), ("staged.txt", "one\n")]);
    write(&root, "staged.txt", "staged\n");
    write(&root, "both.txt", "ONE\ntwo\n");
    git(&root, &["add", "."]);
    write(&root, "both.txt", "ONE\nTWO\n");
    write(&root, "new.txt", "new\n");

    let changes = ask(&root, UNCOMMITTED).await;
    assert_eq!(changes.files.len(), 3);
    assert!(text(named(&changes, "staged.txt")).contains("+staged"));
    let both = named(&changes, "both.txt");
    assert_eq!((both.added, both.removed), (Some(2), Some(2)));
    assert!(text(both).contains("+ONE\n+TWO"));
    let new = named(&changes, "new.txt");
    assert_eq!((new.kind, new.added), (Kind::Untracked, Some(1)));
}

#[tokio::test]
async fn before_the_first_commit_every_file_counts_as_added() {
    let (_dir, root) = empty_repo();
    write(&root, "staged.txt", "one\ntwo\n");
    git(&root, &["add", "."]);
    write(&root, "new.txt", "new\n");

    let changes = ask(&root, UNCOMMITTED).await;
    let staged = named(&changes, "staged.txt");
    assert_eq!((staged.kind, staged.added), (Kind::Added, Some(2)));
    assert!(text(staged).contains("+one\n+two"));
    assert_eq!(changes.files.len(), 2);
}

#[tokio::test]
async fn a_large_change_names_and_counts_every_file() {
    let names: Vec<String> = (0..700).map(|at| format!("src/file-{at:03}.txt")).collect();
    let files: Vec<(&str, &str)> = names.iter().map(|name| (name.as_str(), "old\n")).collect();
    let (_dir, root) = repo(&files);
    for name in &names {
        write(&root, name, lines(40, "new"));
    }

    let changes = ask(&root, UNCOMMITTED).await;
    assert_eq!(changes.files.len(), 700);
    let counted = |file: &ChangedFile| file.added == Some(40) && file.removed == Some(1);
    assert!(changes.files.iter().all(counted));

    // Each text is a whole patch or none at all, and the ones left out come when asked for.
    let whole = |file: &&ChangedFile| text(file).ends_with("+new 39\n");
    let sent: Vec<&ChangedFile> = changes
        .files
        .iter()
        .filter(|file| file.diff.is_some())
        .collect();
    assert!((1..700).contains(&sent.len()));
    assert!(sent.iter().all(whole));
    let last = ask(
        &root,
        ChangesQuery {
            path: Some(&names[699]),
            ..UNCOMMITTED
        },
    )
    .await;
    assert_eq!(last.files.len(), 1);
    assert!(whole(&&last.files[0]));
}

#[tokio::test]
async fn a_long_file_waits_until_it_is_asked_for() {
    let (_dir, root) = repo(&[("long.txt", "old\n"), ("short.txt", "old\n")]);
    write(&root, "long.txt", lines(100_000, "line"));
    write(&root, "short.txt", "new\n");
    write(&root, "new-long.txt", lines(50_000, "line"));
    write(&root, "one-line.txt", "x".repeat(300_000));

    let changes = ask(&root, UNCOMMITTED).await;
    assert!(text(named(&changes, "short.txt")).contains("+new"));
    for (path, added) in [
        ("long.txt", 100_000),
        ("new-long.txt", 50_000),
        ("one-line.txt", 1),
    ] {
        let file = named(&changes, path);
        assert_eq!((file.added, &file.diff), (Some(added), &None), "{path}");
        let alone = ask(
            &root,
            ChangesQuery {
                path: Some(path),
                ..UNCOMMITTED
            },
        )
        .await;
        assert_eq!(alone.files.len(), 1);
        let sent = text(&alone.files[0])
            .lines()
            .filter(|line| line.starts_with('+'));
        // The `+++` line is one more.
        assert_eq!(sent.count() as u64, added + 1, "{path}");
    }
}

#[tokio::test]
async fn a_change_too_large_for_git_s_answer_keeps_its_list() {
    let (_dir, root) = repo(&[("huge.txt", "old\n")]);
    write(&root, "huge.txt", "x".repeat(17 * 1024 * 1024));
    let query = ChangesQuery {
        path: Some("huge.txt"),
        ..UNCOMMITTED
    };
    let changes = ask(&root, query).await;
    assert_eq!(
        (changes.files[0].added, &changes.files[0].diff),
        (Some(1), &None)
    );
}

#[cfg(unix)]
#[tokio::test]
async fn names_with_any_character_keep_their_text() {
    let odd = [
        "two words.txt",
        "a\"quote.txt",
        "line\nbreak.txt",
        "back\\slash.txt",
        "größe-文件.txt",
        "\ttab.txt",
        "-flag",
        "*.txt",
        "\x01.txt",
    ];
    let (_dir, root) = repo(&odd.map(|name| (name, "old\n")));
    for name in odd {
        write(&root, name, format!("new {name:?}\n"));
        write(&root, &format!("fresh/{name}"), "fresh\n");
    }
    let changes = ask(&root, UNCOMMITTED).await;
    assert_eq!(changes.files.len(), odd.len() * 2);
    for name in odd {
        assert!(text(named(&changes, name)).contains(&format!("+new {name:?}")));
        assert!(text(named(&changes, &format!("fresh/{name}"))).contains("+fresh"));
        let alone = ask(
            &root,
            ChangesQuery {
                path: Some(name),
                ..UNCOMMITTED
            },
        )
        .await;
        let paths: Vec<&str> = alone.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, [name]);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_new_file_s_text_is_the_one_git_writes() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, root) = repo(&[("kept.txt", "kept\n")]);
    let files = [
        "one.txt",
        "many.txt",
        "open.txt",
        "empty.txt",
        "run.sh",
        "crlf.txt",
        "a\"b.txt",
    ];
    let texts = [
        "one\n",
        "one\ntwo\n",
        "one\ntwo",
        "",
        "#!/bin/sh\n",
        "one\r\ntwo\r\n",
        "q\n",
    ];
    for (name, text) in files.iter().zip(texts) {
        write(&root, name, text);
    }
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).expect("a mode");
    std::os::unix::fs::symlink("/etc/passwd", root.join("link")).expect("a link");
    let ours = ask(&root, UNCOMMITTED).await;
    git(&root, &["add", "."]);
    let theirs = ask(&root, UNCOMMITTED).await;

    // Git also writes a line with the ids of the two versions, which nobody reads.
    let without_ids = |file: &ChangedFile| {
        let kept = text(file)
            .split_inclusive('\n')
            .filter(|line| !line.starts_with("index "));
        kept.collect::<String>()
    };
    for name in files.iter().chain(&["link"]) {
        let (own, git_s) = (named(&ours, name), named(&theirs, name));
        assert_eq!(without_ids(own), without_ids(git_s), "{name}");
        assert_eq!(
            (own.added, own.removed),
            (git_s.added, git_s.removed),
            "{name}"
        );
    }
}

#[tokio::test]
async fn a_renamed_file_keeps_its_old_path() {
    let (_dir, root) = repo(&[("old name.txt", &lines(20, "same"))]);
    git(&root, &["mv", "old name.txt", "new name.txt"]);
    write(
        &root,
        "new name.txt",
        format!("{}one more\n", lines(20, "same")),
    );

    let query = ChangesQuery {
        path: Some("new name.txt"),
        from: Some("old name.txt"),
        ..UNCOMMITTED
    };
    for changes in [ask(&root, UNCOMMITTED).await, ask(&root, query).await] {
        assert_eq!(changes.files.len(), 1);
        let file = &changes.files[0];
        assert_eq!(
            (file.kind, file.from.as_deref()),
            (Kind::Renamed, Some("old name.txt"))
        );
        assert_eq!((file.added, file.removed), (Some(1), Some(0)));
        assert!(text(file).contains("rename from old name.txt"));
    }
}

#[tokio::test]
async fn deleted_and_binary_files_are_listed() {
    let (_dir, root) = repo(&[("gone.txt", "one\ntwo\n"), ("tracked.bin", "a\0b")]);
    fs::remove_file(root.join("gone.txt")).expect("removes");
    write(&root, "tracked.bin", "a\0c");
    write(&root, "new.bin", "a\0c");
    let changes = ask(&root, UNCOMMITTED).await;
    let gone = named(&changes, "gone.txt");
    assert_eq!((gone.kind, gone.removed), (Kind::Deleted, Some(2)));
    for name in ["tracked.bin", "new.bin"] {
        let file = named(&changes, name);
        assert_eq!((file.binary, file.added), (true, None), "{name}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn a_change_of_permissions_alone_is_listed() {
    use std::os::unix::fs::PermissionsExt as _;
    let (_dir, root) = repo(&[("run.sh", "#!/bin/sh\n")]);
    fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o755)).expect("a mode");
    let changes = ask(&root, UNCOMMITTED).await;
    let file = named(&changes, "run.sh");
    assert_eq!(file.modes, Some(["100644".to_owned(), "100755".to_owned()]));
    assert_eq!((file.added, file.removed), (Some(0), Some(0)));
}

#[tokio::test]
async fn a_submodule_that_moved_is_listed() {
    let (_part_dir, part) = repo(&[("part.txt", "one\n")]);
    let (_dir, root) = repo(&[("kept.txt", "kept\n")]);
    git(
        &root,
        &["submodule", "add", "-q", &part.to_string_lossy(), "part"],
    );
    git(&root, &["commit", "-q", "-m", "with a part"]);
    write(&root, "part/part.txt", "two\n");
    assert!(ask(&root, UNCOMMITTED).await.files.is_empty());

    git(&root.join("part"), &["commit", "-q", "-a", "-m", "second"]);
    let changes = ask(&root, UNCOMMITTED).await;
    assert_eq!(changes.files.len(), 1);
    assert!(changes.files[0].submodule);
    assert!(text(&changes.files[0]).contains("+Subproject commit"));
}

#[tokio::test]
async fn ten_thousand_new_files_are_named_but_not_all_read() {
    let (_dir, root) = repo(&[("kept.txt", "kept\n")]);
    fs::create_dir(root.join("many")).expect("a folder");
    for at in 0..10_000 {
        fs::write(root.join(format!("many/{at:05}.txt")), "one\n").expect("a file");
    }
    let changes = ask(&root, UNCOMMITTED).await;
    assert_eq!(changes.files.len(), 10_000);
    assert_eq!(changes.uncounted, 9_500);
    let counted = changes.files.iter().filter(|file| file.added == Some(1));
    assert_eq!(counted.count(), 500);

    let last = ChangesQuery {
        path: Some("many/09999.txt"),
        ..UNCOMMITTED
    };
    let alone = ask(&root, last).await;
    assert_eq!((alone.files[0].added, alone.uncounted), (Some(1), 0));
}

#[tokio::test]
async fn a_guarded_file_is_neither_named_nor_shown() {
    let (dir, root) = repo(&[(".env", "KEY=first\n"), ("kept.txt", "kept\n")]);
    let guard = Guard::new([dir.path().join("data")]);
    let scope = guard.scope(&root);
    let core = Git::default();
    let read = async |query: ChangesQuery<'_>| {
        let read = core.changes(&root, &query, |path| scope.allows(path)).await;
        read.expect("the changes")
    };
    write(&root, ".env", "KEY=second\n");
    write(&root, "new/.env", "KEY=third\n");
    let changes = read(UNCOMMITTED).await;
    assert_eq!((changes.files, changes.skipped), (vec![], 1));
    let named = read(ChangesQuery {
        path: Some(".env"),
        ..UNCOMMITTED
    })
    .await;
    assert!(named.files.is_empty());

    // Renamed to a harmless name, its old lines would show in the text.
    git(&root, &["checkout", "-q", ".env"]);
    git(&root, &["mv", ".env", "notes.txt"]);
    let changes = read(UNCOMMITTED).await;
    assert!(!format!("{changes:?}").contains("first"), "{changes:?}");
}

#[tokio::test]
async fn a_path_from_the_page_never_leaves_the_project_or_becomes_an_option() {
    let (dir, root) = repo(&[("kept.txt", "kept\n"), ("other.txt", "old\n")]);
    write(&root, "kept.txt", "changed\n");
    write(&root, "other.txt", "changed\n");
    write(dir.path(), "outside.txt", "secret\n");
    let absolute = dir.path().join("outside.txt");
    for path in [
        "../outside.txt",
        "a/../../outside.txt",
        "",
        &absolute.to_string_lossy(),
    ] {
        let named = ChangesQuery {
            path: Some(path),
            ..UNCOMMITTED
        };
        let came_from = ChangesQuery {
            path: Some("kept.txt"),
            from: Some(path),
            ..UNCOMMITTED
        };
        assert!(try_ask(&root, named).await.is_err(), "{path:?}");
        assert!(try_ask(&root, came_from).await.is_err(), "{path:?}");
    }
    let written = root.join("written.txt");
    for path in [
        "--output=written.txt",
        "*.txt",
        ":(top)kept.txt",
        ":!other.txt",
        "--cached",
    ] {
        let query = ChangesQuery {
            path: Some(path),
            ..UNCOMMITTED
        };
        assert!(ask(&root, query).await.files.is_empty(), "{path:?}");
    }
    assert!(!written.exists());
}

#[tokio::test]
async fn a_commit_is_listed_against_its_first_parent() {
    let (_dir, root) = repo(&[("kept.txt", "kept\n"), ("old.txt", &lines(20, "same"))]);
    git(&root, &["mv", "old.txt", "new.txt"]);
    write(&root, "long.txt", lines(5_000, "line"));
    git(&root, &["add", "."]);
    git(&root, &["commit", "-q", "-m", "second"]);
    let hash = git(&root, &["rev-parse", "HEAD"]);
    write(&root, "uncommitted.txt", "new\n");

    let query = ChangesQuery {
        compared: Compared::Commit(&hash),
        ..UNCOMMITTED
    };
    let changes = ask(&root, query).await;
    assert_eq!(changes.files.len(), 2);
    assert_eq!(named(&changes, "new.txt").from.as_deref(), Some("old.txt"));
    let long = named(&changes, "long.txt");
    assert_eq!((long.added, &long.diff), (Some(5_000), &None));
    let alone = ask(
        &root,
        ChangesQuery {
            path: Some("long.txt"),
            ..query
        },
    )
    .await;
    assert!(text(&alone.files[0]).contains("+line 4999"));

    let wrong = ChangesQuery {
        compared: Compared::Commit("--output=x"),
        ..UNCOMMITTED
    };
    assert!(try_ask(&root, wrong).await.is_err());
}

#[tokio::test]
async fn spacing_alone_is_left_out_when_asked() {
    let (_dir, root) = repo(&[("a.txt", "one\n"), ("b.txt", "one\n")]);
    write(&root, "a.txt", "  one\n");
    write(&root, "b.txt", "two\n");
    let changes = ask(
        &root,
        ChangesQuery {
            ignore_whitespace: true,
            ..UNCOMMITTED
        },
    )
    .await;
    let paths: Vec<&str> = changes
        .files
        .iter()
        .map(|file| file.path.as_str())
        .collect();
    assert_eq!(paths, ["b.txt"]);
}

/// The same cases are read by the app's test, so the model sees one wording from both.
#[test]
fn the_list_for_the_model_reads_as_the_fixture_says() {
    let fixture = include_str!("../../../../shared/fixtures/tools/git-described-changes.json");
    let fixture: serde_json::Value = serde_json::from_str(fixture).expect("a fixture");
    for case in fixture["cases"].as_array().expect("cases") {
        let files: Vec<ChangedFile> = serde_json::from_value(case["files"].clone()).expect("files");
        let times = case["repeat"].as_u64().unwrap_or(1) as usize;
        let files = vec![files; times].concat();
        let said = describe_changes(&files);
        match case["expected"].as_str() {
            Some(expected) => assert_eq!(said, expected),
            None => {
                assert!(said.ends_with(case["expectedEnd"].as_str().expect("an end")));
                assert_eq!(said.lines().count() as u64, case["expectedLines"]);
            }
        }
    }
}
