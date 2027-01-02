//! The SSH backend against a stand-in `ssh` that runs its script in a local folder, which plays the host's home.
#![cfg(unix)]

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use draggy_tools::spawn::{CancelToken, CaptureLimits, exec_hidden};
use draggy_tools::vm::ssh::{SshConfig, SshSandbox, SyncHook};
use draggy_tools::vm::{ExecOutput, ExecRequest, Sandbox, SandboxError, VmConfig};

/// What came back here: the path in the project, the bytes before and the bytes after.
type Synced = (String, Option<Vec<u8>>, Option<Vec<u8>>);

struct Bench {
    base: tempfile::TempDir,
    seen: Arc<Mutex<Vec<Synced>>>,
}

impl Bench {
    fn new() -> Self {
        Self::with_host("")
    }

    /// `before` is shell text the host runs ahead of every script it is sent.
    fn with_host(before: &str) -> Self {
        let base = tempfile::tempdir().expect("temp dir");
        let home = base.path().join("home");
        fs::create_dir_all(&home).expect("home");
        fs::create_dir_all(base.path().join("project")).expect("project");
        let script = format!(
            "#!/bin/sh\ncd '{}' || exit 255\nfor script; do :; done\n{before}\nexec /bin/sh -c \"$script\"\n",
            home.display()
        );
        let ssh = base.path().join("ssh");
        write_program(&ssh, &script);
        Self {
            base,
            seen: Arc::default(),
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.base.path().join(name)
    }

    fn project(&self) -> PathBuf {
        self.path("project")
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.project().join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("folder");
        fs::write(path, text).expect("write");
    }

    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.project().join(name)).ok()
    }

    fn config(&self, project: &Path) -> SshConfig {
        let (seen, root) = (Arc::clone(&self.seen), project.to_path_buf());
        SshConfig {
            vm: VmConfig {
                project: project.to_path_buf(),
                network: false,
                vcpus: 1,
                ram_mib: 512,
            },
            host: "box".into(),
            ssh: self.path("ssh"),
            tar: "tar".into(),
            conflicts: self.path("conflicts"),
            on_sync: Some(SyncHook(Arc::new(move |_, file, before, after| {
                let name = file.strip_prefix(&root).unwrap_or(file);
                seen.lock().expect("seen").push((
                    name.to_string_lossy().into_owned(),
                    before.map(<[u8]>::to_vec),
                    after.map(<[u8]>::to_vec),
                ));
            }))),
        }
    }

    async fn start(&self) -> SshSandbox {
        SshSandbox::start(self.config(&self.project()))
            .await
            .expect("starts")
    }

    /// Every file and folder of the project here, folders with a slash at the end.
    fn here(&self) -> Vec<String> {
        listed(&self.project())
    }

    /// The project copies on the host.
    fn copies(&self) -> Vec<PathBuf> {
        let Ok(entries) = fs::read_dir(self.path("home/.draggy/work")) else {
            return Vec::new();
        };
        let mut copies: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        copies.sort();
        copies
    }
}

/// Another process writes it: a file this one had open for writing may still be open in a child another test starts.
fn write_program(path: &Path, text: &str) {
    let done = std::process::Command::new("/bin/sh")
        .args([
            "-c",
            "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"",
            "sh",
            text,
        ])
        .arg(path)
        .status()
        .expect("sh");
    assert!(done.success());
}

fn listed(root: &Path) -> Vec<String> {
    let mut found = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(&folder).expect("folder").flatten() {
            let path = entry.path();
            let name = path.strip_prefix(root).expect("inside").to_string_lossy();
            if entry.file_type().expect("kind").is_dir() {
                found.push(format!("{name}/"));
                folders.push(path);
            } else {
                found.push(name.into_owned());
            }
        }
    }
    found.sort();
    found
}

async fn try_run(sandbox: &SshSandbox, command: &str) -> Result<ExecOutput, SandboxError> {
    let request = ExecRequest {
        command: command.into(),
        ..Default::default()
    };
    sandbox
        .exec(&request, &CancelToken::new(), CaptureLimits::unbounded())
        .await
}

/// Runs a command that has to end well and returns its stdout and stderr.
async fn run(sandbox: &SshSandbox, command: &str) -> (String, String) {
    let output = try_run(sandbox, command).await.expect("runs");
    assert_eq!(
        output.exit.as_ref().and_then(|exit| exit.code),
        Some(0),
        "{command}: {output:?}"
    );
    (output.stdout.head.clone(), output.stderr.head.clone())
}

#[tokio::test]
async fn a_renamed_file_and_folder_come_back_under_their_new_names() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    bench.write("src/one.ts", "1");
    bench.write("src/deep/two.ts", "2");
    let sandbox = bench.start().await;
    run(&sandbox, "mv a.txt b.txt").await;
    assert_eq!(bench.read("b.txt").as_deref(), Some("A"));
    assert_eq!(bench.read("a.txt"), None);
    let (_, said) = run(&sandbox, "mv src lib").await;
    assert_eq!(
        bench.here(),
        [
            "b.txt",
            "lib/",
            "lib/deep/",
            "lib/deep/two.ts",
            "lib/one.ts"
        ]
    );
    assert_eq!(said, "");
    let seen = bench.seen.lock().expect("seen").clone();
    assert!(seen.contains(&("a.txt".into(), Some(b"A".to_vec()), None)));
    assert!(seen.contains(&("lib/one.ts".into(), None, Some(b"1".to_vec()))));
}

/// More files than the limit on deletions, so only seeing that they moved lets the old names go.
#[tokio::test]
async fn renaming_a_large_folder_is_no_loss() {
    let bench = Bench::new();
    for number in 0..40 {
        bench.write(&format!("src/{number}.txt"), &format!("text {number}"));
    }
    let sandbox = bench.start().await;
    let (_, said) = run(&sandbox, "mv src lib").await;
    assert_eq!(said, "");
    assert_eq!(bench.here().len(), 41);
    assert_eq!(bench.read("lib/7.txt").as_deref(), Some("text 7"));
}

#[tokio::test]
async fn files_with_an_old_time_come_back() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    let sandbox = bench.start().await;
    run(
        &sandbox,
        "echo X > new.txt; touch -t 200001010000 new.txt a.txt; cp -p new.txt copy.txt; \
         mkdir out; tar cf t.tar new.txt; tar xf t.tar -C out",
    )
    .await;
    for name in ["new.txt", "copy.txt", "out/new.txt"] {
        assert_eq!(bench.read(name).as_deref(), Some("X\n"), "{name}");
    }
    // Same length and the old time put back: only the change time tells.
    run(
        &sandbox,
        "cp -p a.txt keep; printf B > a.txt; touch -r keep a.txt",
    )
    .await;
    assert_eq!(bench.read("a.txt").as_deref(), Some("B"));
}

#[tokio::test]
async fn an_emptied_work_folder_deletes_nothing_here() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    bench.write("src/one.ts", "1");
    let sandbox = bench.start().await;
    let before = bench.here();
    for emptying in [
        "find . -mindepth 1 -delete",
        "rm -rf ./*",
        "d=$PWD; cd ..; rm -rf \"$d\"; mkdir \"$d\"",
        "d=$PWD; cd ..; rm -rf \"$d\"",
    ] {
        let sandbox = bench.start().await;
        let (_, said) = run(&sandbox, emptying).await;
        assert_eq!(bench.here(), before, "{emptying}");
        assert!(said.contains("kept here"), "{emptying}: {said}");
        // The next command either finds the files again or is told to start over.
        match try_run(&sandbox, "cat a.txt src/one.ts").await {
            Ok(output) => assert_eq!(output.stdout.head, "A1", "{emptying}"),
            Err(error) => assert!(matches!(error, SandboxError::Gone(_)), "{error:?}"),
        }
        assert_eq!(bench.here(), before, "{emptying}");
    }
    assert_eq!(run(&sandbox, "cat a.txt").await.0, "A");
}

#[tokio::test]
async fn deleting_a_large_part_is_not_taken_over_and_said() {
    let bench = Bench::new();
    for number in 0..30 {
        bench.write(&format!("src/{number}.txt"), "x");
        bench.write(&format!("node_modules/{number}/index.js"), "x");
    }
    bench.write("a.txt", "A");
    let sandbox = bench.start().await;
    let (_, said) = run(&sandbox, "rm -rf node_modules").await;
    assert_eq!(said, "", "packages can be installed again");
    assert!(!bench.project().join("node_modules").exists());
    let (_, said) = run(&sandbox, "rm -rf src; echo new > new.txt").await;
    assert!(said.contains("30 of 31"), "{said}");
    assert_eq!(bench.read("src/7.txt").as_deref(), Some("x"));
    assert_eq!(bench.read("new.txt").as_deref(), Some("new\n"));
    let (out, _) = run(&sandbox, "ls src | wc -l").await;
    assert_eq!(out.trim(), "30", "the kept files are on the host again");
    let (_, said) = run(&sandbox, "rm src/1.txt src/2.txt").await;
    assert_eq!((said.as_str(), bench.read("src/1.txt")), ("", None));
}

#[tokio::test]
async fn nothing_is_deleted_when_a_file_could_not_be_written_here() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    bench.write("b.txt", "B");
    bench.write("closed/c.txt", "C");
    let sandbox = bench.start().await;
    let closed = bench.project().join("closed");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o555)).expect("closed");
    if fs::write(closed.join("probe"), "").is_ok() {
        return; // Root writes anywhere.
    }
    let (_, said) = run(&sandbox, "mv a.txt closed/a.txt; mv b.txt d.txt").await;
    assert_eq!(bench.read("a.txt").as_deref(), Some("A"));
    assert_eq!(bench.read("b.txt").as_deref(), Some("B"));
    assert_eq!(bench.read("d.txt").as_deref(), Some("B"));
    assert!(said.contains("closed/a.txt"), "{said}");
    fs::set_permissions(&closed, fs::Permissions::from_mode(0o755)).expect("open");
    run(&sandbox, "true").await;
    assert_eq!(
        bench.here(),
        ["closed/", "closed/a.txt", "closed/c.txt", "d.txt"]
    );
}

/// While `cut` exists the host ends every connection that lists or brings back files, or only the archive, midway.
#[tokio::test]
async fn a_connection_that_breaks_while_files_come_back_loses_nothing() {
    let any = "if [ -e ../cut ] && [ \"$script\" = /bin/sh ]; then /bin/sh -c \"$script\" | head -c 300; exit 255; fi";
    let archive = "PATH=\"$PWD/../tools:$PATH\"; export PATH";
    for host in [any, archive] {
        let bench = Bench::with_host(host);
        let tar = bench.path("tools/tar");
        fs::create_dir_all(bench.path("tools")).expect("tools");
        let script = format!(
            "#!/bin/sh\nPATH=${{PATH#*:}}\n[ \"$1\" = -cf ] && [ -e '{}' ] || exec tar \"$@\"\ntar \"$@\" | head -c 700\nkill -9 $PPID\n",
            bench.path("cut").display()
        );
        write_program(&tar, &script);
        bench.write("a.txt", "A");
        bench.write("big.txt", &"line\n".repeat(20_000));
        let sandbox = bench.start().await;
        fs::write(bench.path("cut"), "").expect("cut");
        let (_, said) = run(&sandbox, "mv a.txt b.txt; mv big.txt moved.txt").await;
        assert_eq!(bench.here(), ["a.txt", "big.txt"]);
        assert!(said.contains("could not"), "{said}");
        fs::remove_file(bench.path("cut")).expect("mended");
        run(&sandbox, "true").await;
        assert_eq!(bench.here(), ["b.txt", "moved.txt"]);
        assert_eq!(
            bench.read("moved.txt").map(|text| text.len()),
            Some(100_000)
        );
    }
}

#[tokio::test]
async fn a_run_cut_off_or_stopped_deletes_nothing_until_a_later_one_ends() {
    let bench = Bench::with_host("[ ! -e ../drop ] || { /bin/sh -c \"$script\"; exit 255; }");
    for name in ["a.txt", "b.txt", "c.txt"] {
        bench.write(name, name);
    }
    let sandbox = bench.start().await;
    // The run itself removes the switch, so only its own connection ends badly.
    let command = format!(
        "rm '{}' a.txt; echo n > n.txt",
        bench.path("drop").display()
    );
    fs::write(bench.path("drop"), "").expect("drop");
    let _ = try_run(&sandbox, &command).await;
    assert_eq!(bench.read("a.txt").as_deref(), Some("a.txt"));
    run(&sandbox, "true").await;
    assert_eq!(bench.here(), ["b.txt", "c.txt", "n.txt"]);

    let cancel = CancelToken::new();
    let request = ExecRequest {
        command: "rm b.txt; echo m > m.txt; sleep 20".into(),
        ..Default::default()
    };
    let stop = async {
        tokio::time::sleep(Duration::from_millis(700)).await;
        cancel.cancel();
    };
    let (output, ()) = tokio::join!(
        sandbox.exec(&request, &cancel, CaptureLimits::unbounded()),
        stop
    );
    assert!(output.expect("stops").cancelled);
    assert_eq!(bench.here(), ["b.txt", "c.txt", "m.txt", "n.txt"]);
}

#[tokio::test]
async fn two_sessions_on_one_project_do_not_touch_each_other() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    bench.write("src/one.ts", "1");
    let first = bench.start().await;
    let slow = run(&first, "sleep 1; cat a.txt; echo first > first.txt");
    let other = async {
        tokio::time::sleep(Duration::from_millis(300)).await;
        let second = bench.start().await;
        run(&second, "echo second > second.txt").await;
        second
    };
    let ((out, _), second) = tokio::join!(slow, other);
    assert_eq!(out, "A");
    assert_eq!(
        bench.here(),
        ["a.txt", "first.txt", "second.txt", "src/", "src/one.ts"]
    );
    assert_eq!(run(&second, "cat first.txt").await.0, "first\n");
    assert_eq!(bench.copies().len(), 2);
    first.stop().await;
    assert_eq!(run(&second, "cat a.txt").await.0, "A");
}

#[tokio::test]
async fn each_start_has_a_fresh_folder_that_goes_with_the_last_change_brought_back() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    let sandbox = bench.start().await;
    run(
        &sandbox,
        "(sleep 1; echo late > late.txt) >/dev/null 2>&1 &",
    )
    .await;
    let folder = bench.copies();
    tokio::time::sleep(Duration::from_millis(1300)).await;
    sandbox.stop().await;
    assert_eq!(bench.read("late.txt").as_deref(), Some("late\n"));
    assert_eq!(bench.copies(), Vec::<PathBuf>::new());
    let _again = bench.start().await;
    assert_ne!(bench.copies(), folder);
}

#[tokio::test]
async fn odd_names_travel_both_ways() {
    let names: [&[u8]; 6] = [
        b"two words.txt",
        b"line\nbreak\n",
        b"it's \"quoted\" $HOME.txt",
        b"-rf",
        b"@list",
        b"caf\xe9.txt",
    ];
    // macOS refuses names that are not UTF-8.
    let count = if cfg!(target_os = "macos") { 5 } else { 6 };
    let bench = Bench::new();
    let folder = bench.project().join("dir one\n");
    fs::create_dir_all(&folder).expect("folder");
    for name in &names[..count] {
        fs::write(folder.join(OsStr::from_bytes(name)), name).expect("write");
    }
    let sandbox = bench.start().await;
    let (_, said) = run(
        &sandbox,
        "mv 'dir one\n' 'dir  two'; echo more >> 'dir  two/-rf'",
    )
    .await;
    assert_eq!(said, "");
    assert!(!folder.exists());
    let moved = bench.project().join("dir  two");
    for name in &names[..count] {
        let mut want = name.to_vec();
        if name == b"-rf" {
            want.extend_from_slice(b"more\n");
        }
        let found = fs::read(moved.join(OsStr::from_bytes(name))).expect("came back");
        assert_eq!(found, want);
    }
    for name in &names[..count] {
        fs::remove_file(moved.join(OsStr::from_bytes(name))).expect("remove");
    }
    fs::write(moved.join("left"), "").expect("left");
    assert_eq!(run(&sandbox, "ls -A 'dir  two'").await.0, "left\n");
}

#[tokio::test]
async fn links_lead_nowhere_outside_the_project() {
    let bench = Bench::new();
    let outside = bench.path("outside");
    fs::create_dir_all(&outside).expect("outside");
    fs::write(outside.join("private.txt"), "private").expect("write");
    bench.write("a.txt", "A");
    bench.write("data/big.bin", "big");
    bench.write("data/more.bin", "more");
    symlink(&outside, bench.project().join("folder")).expect("link");
    symlink(outside.join("private.txt"), bench.project().join("file")).expect("link");
    let sandbox = bench.start().await;
    run(
        &sandbox,
        &format!(
            "mkdir folder; echo x > folder/private.txt; echo x > file; ln -s '{0}' there; ln -s '{0}/private.txt' one",
            outside.display()
        ),
    )
    .await;
    assert_eq!(
        fs::read_to_string(outside.join("private.txt")).expect("read"),
        "private"
    );
    assert!(bench.project().join("file").is_symlink());
    assert!(!bench.project().join("there").exists());
    assert!(!bench.project().join("one").exists());

    let store = bench.path("home/store");
    let (_, said) = run(
        &sandbox,
        &format!("mv data '{0}'; ln -s '{0}' data", store.display()),
    )
    .await;
    assert_eq!(bench.read("data/big.bin").as_deref(), Some("big"));
    assert!(said.contains("link"), "{said}");
    // Neither an edit nor a removal here reaches what the link on the host leads to.
    bench.write("data/big.bin", "edited");
    fs::remove_file(bench.project().join("data/more.bin")).expect("remove");
    run(&sandbox, "true").await;
    assert_eq!(listed(&store), ["big.bin", "more.bin"]);
    assert_eq!(
        fs::read_to_string(store.join("big.bin")).expect("read"),
        "big"
    );
    assert_eq!(bench.read("data/big.bin").as_deref(), Some("edited"));
}

#[tokio::test]
async fn empty_folders_and_modes_travel_both_ways() {
    let bench = Bench::new();
    bench.write("run.sh", "echo ran");
    bench.write("other.sh", "echo other");
    fs::create_dir_all(bench.project().join("empty/inner")).expect("folder");
    let mode = |name: &str| {
        let meta = fs::metadata(bench.project().join(name)).expect("file");
        meta.permissions().mode() & 0o777
    };
    let sandbox = bench.start().await;
    run(
        &sandbox,
        "test -d empty/inner && rmdir empty/inner empty && mkdir -p made/inner && chmod 755 run.sh",
    )
    .await;
    assert_eq!(bench.here(), ["made/", "made/inner/", "other.sh", "run.sh"]);
    assert_eq!(mode("run.sh"), 0o755);
    run(
        &sandbox,
        "echo '#' >> run.sh; echo x > tool; chmod 700 tool",
    )
    .await;
    assert_eq!((mode("run.sh"), mode("tool")), (0o755, 0o700));
    let other = bench.project().join("other.sh");
    fs::set_permissions(&other, fs::Permissions::from_mode(0o755)).expect("mode");
    fs::remove_dir(bench.project().join("made/inner")).expect("remove");
    let (out, _) = run(&sandbox, "ls -A made; ./other.sh").await;
    assert_eq!(out, "other\n");
    assert_eq!(bench.here(), ["made/", "other.sh", "run.sh", "tool"]);
}

/// Alpine and its like: whole seconds in `stat`, no `-T` in `tar`, no `-printf` in `find`.
#[tokio::test]
async fn a_busybox_host_brings_back_the_same() {
    // With the small stack a BusyBox `find` makes groups that are too large to start.
    let bench = Bench::with_host("ulimit -s 512; PATH=\"$PWD/../tools\"; export PATH");
    let tools = bench.path("tools");
    fs::create_dir_all(&tools).expect("tools");
    let installed = exec_hidden(
        "busybox",
        &["--install", "-s", &tools.to_string_lossy()],
        |_| {},
    )
    .await
    .is_ok_and(|output| output.status.success());
    if !installed {
        eprintln!("no busybox here, so its host is not tested");
        return;
    }
    let shell = bench.path("ssh");
    let script = fs::read_to_string(&shell).expect("script");
    write_program(&shell, &script.replace("exec /bin/sh", "exec busybox sh"));
    bench.write("a.txt", "A");
    bench.write("src/one.ts", "1");
    let sandbox = bench.start().await;
    run(&sandbox, "mv src lib; mv a.txt b.txt; printf 1 > same.txt").await;
    assert_eq!(bench.here(), ["b.txt", "lib/", "lib/one.ts", "same.txt"]);
    // Within one second the length and both times stay as they were.
    for text in ["2", "3", "4"] {
        run(&sandbox, &format!("printf {text} > same.txt")).await;
        assert_eq!(bench.read("same.txt").as_deref(), Some(text));
    }
    let long = "n".repeat(200);
    let make = format!(
        "mkdir many; n=0; while [ $n -lt 2000 ]; do : > many/$n-{long}; n=$((n + 1)); done"
    );
    run(&sandbox, &make).await;
    assert_eq!(listed(&bench.path("project/many")).len(), 2000);
    run(&sandbox, &format!("rm many/7-{long}")).await;
    assert_eq!(listed(&bench.path("project/many")).len(), 1999);
}

#[tokio::test]
async fn a_silent_connection_ends_unless_the_config_says_when() {
    for (config, added) in [
        ("serveraliveinterval 0", true),
        ("serveraliveinterval 60", false),
    ] {
        let bench = Bench::with_host(&format!(
            "case $1 in -G) echo '{config}'; exit;; esac\nprintf '%s\\n' \"$*\" >> ../calls"
        ));
        bench.write("a.txt", "A");
        let sandbox = bench.start().await;
        run(&sandbox, "mv a.txt b.txt").await;
        let calls = fs::read_to_string(bench.path("calls")).expect("calls");
        let syncs: Vec<&str> = calls
            .lines()
            .filter(|call| call.contains("-C -T"))
            .collect();
        assert!(syncs.len() > 3, "{calls}");
        for call in syncs {
            assert_eq!(call.contains("ServerAliveInterval=10"), added, "{call}");
        }
    }
}

#[tokio::test]
async fn a_host_whose_shell_prints_a_greeting_works() {
    let bench = Bench::with_host("echo 'Welcome to box'");
    bench.write("a.txt", "A");
    let sandbox = bench.start().await;
    run(&sandbox, "mv a.txt b.txt").await;
    assert_eq!(bench.here(), ["b.txt"]);
}

#[tokio::test]
async fn the_git_folder_or_file_here_is_left_alone() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    bench.write(".git", "gitdir: /elsewhere\n");
    let sandbox = bench.start().await;
    run(
        &sandbox,
        // Where case does not count, both are one folder.
        "test ! -e .git && mkdir -p .git .GIT && echo x > .git/config && echo x > .GIT/config",
    )
    .await;
    assert_eq!(bench.here(), [".git", "a.txt"]);
    assert_eq!(bench.read(".git").as_deref(), Some("gitdir: /elsewhere\n"));
}

#[tokio::test]
async fn an_edit_here_wins_and_each_other_copy_is_kept_apart() {
    let bench = Bench::new();
    bench.write("a.txt", "old");
    let second = bench.path("second");
    fs::create_dir_all(&second).expect("second");
    fs::write(second.join("a.txt"), "old").expect("write");
    for (project, text) in [(bench.project(), "one"), (second, "two")] {
        let sandbox = SshSandbox::start(bench.config(&project))
            .await
            .expect("starts");
        let command = format!("printf {text} > a.txt; sleep 1");
        let edit = async {
            tokio::time::sleep(Duration::from_millis(500)).await;
            fs::write(project.join("a.txt"), "edited here").expect("edit");
        };
        let ((_, said), ()) = tokio::join!(run(&sandbox, &command), edit);
        assert!(said.contains("Kept the edit made here to a.txt"), "{said}");
        let (out, said) = run(&sandbox, "cat a.txt").await;
        assert_eq!((out.as_str(), said.as_str()), ("edited here", ""));
    }
    let kept: Vec<String> = listed(&bench.path("conflicts"))
        .iter()
        .filter(|name| !name.ends_with('/'))
        .map(|name| fs::read_to_string(bench.path("conflicts").join(name)).expect("read"))
        .collect();
    assert_eq!(kept.len(), 2);
    assert!(kept.contains(&"one".to_owned()) && kept.contains(&"two".to_owned()));
}

/// Something left running there writes a file after the last command, and the same file is edited here.
#[tokio::test]
async fn sending_an_edit_does_not_wipe_out_a_change_there() {
    let bench = Bench::new();
    bench.write("a.txt", "old");
    let sandbox = bench.start().await;
    run(&sandbox, "(sleep 1; echo theirs > a.txt) >/dev/null 2>&1 &").await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    bench.write("a.txt", "mine");
    let (out, said) = run(&sandbox, "cat a.txt").await;
    assert_eq!(out, "mine");
    assert!(said.contains("Kept the edit made here to a.txt"), "{said}");
    let kept = listed(&bench.path("conflicts"));
    let copy = kept.last().expect("a copy");
    assert_eq!(
        fs::read_to_string(bench.path("conflicts").join(copy)).expect("read"),
        "theirs\n"
    );
}

#[tokio::test]
async fn a_file_that_becomes_a_folder_and_the_reverse_come_back() {
    let bench = Bench::new();
    bench.write("one", "1");
    bench.write("two/deep/a.txt", "2");
    bench.write("three", "3");
    let sandbox = bench.start().await;
    let (_, said) = run(
        &sandbox,
        "mv one x; mkdir one; mv x one/x; mv two y; mv y/deep/a.txt two; rm -r y",
    )
    .await;
    assert_eq!(said, "");
    assert_eq!(bench.here(), ["one/", "one/x", "three", "two"]);
    assert_eq!(bench.read("one/x").as_deref(), Some("1"));
    assert_eq!(bench.read("two").as_deref(), Some("2"));
    assert_eq!(
        listed(&bench.path("conflicts"))
            .iter()
            .filter(|name| !name.ends_with('/'))
            .count(),
        0
    );
}

/// A folder there takes the place of a file that is edited here at the same time.
#[tokio::test]
async fn an_edit_with_no_room_on_the_host_stops_no_command() {
    let bench = Bench::new();
    bench.write("a", "old");
    bench.write("b.txt", "B");
    let sandbox = bench.start().await;
    run(
        &sandbox,
        "(sleep 1; rm a; mkdir a; echo x > a/x) >/dev/null 2>&1 &",
    )
    .await;
    tokio::time::sleep(Duration::from_millis(1300)).await;
    bench.write("a", "edited");
    let (out, said) = run(&sandbox, "cat b.txt").await;
    assert_eq!(out, "B");
    assert!(
        said.contains("in the way") && said.contains(" a]"),
        "{said}"
    );
    assert_eq!(bench.read("a").as_deref(), Some("edited"));
    assert_eq!(
        run(&sandbox, "cat b.txt").await,
        ("B".into(), String::new())
    );
}

/// Right after a command its files are not surely settled there, which is no reason to call an edit here a clash.
#[tokio::test]
async fn changing_a_file_here_right_after_a_command_is_no_clash() {
    let bench = Bench::new();
    for name in ["a.txt", "b.txt", "c.txt"] {
        bench.write(name, "old");
    }
    let sandbox = bench.start().await;
    run(&sandbox, "for f in *.txt; do echo there > $f; done").await;
    bench.write("a.txt", "here");
    fs::remove_file(bench.project().join("b.txt")).expect("remove");
    let (out, said) = run(&sandbox, "cat *.txt").await;
    assert_eq!((out.as_str(), said.as_str()), ("herethere\n", ""));
    assert_eq!(bench.here(), ["a.txt", "c.txt"]);
}

#[tokio::test]
async fn a_host_without_the_tools_is_sent_nothing() {
    for missing in ["find", "xargs", "stat"] {
        let bench = Bench::new();
        let script = fs::read_to_string(bench.path("ssh")).expect("script");
        let bare = script.replace(
            "exec /bin/sh -c \"$script\"",
            "PATH=\"$PWD/../tools\" exec /bin/sh -c \"$script\"",
        );
        write_program(&bench.path("ssh"), &bare);
        fs::create_dir_all(bench.path("tools")).expect("tools");
        let tools = [
            "mkdir", "rm", "touch", "tar", "head", "find", "xargs", "stat",
        ];
        for tool in tools.into_iter().filter(|&tool| tool != missing) {
            let real = ["/usr/bin", "/bin"]
                .map(|folder| Path::new(folder).join(tool))
                .into_iter()
                .find(|path| path.exists())
                .expect("tool");
            symlink(real, bench.path("tools").join(tool)).expect("link");
        }
        bench.write("a.txt", "A");
        let error = SshSandbox::start(bench.config(&bench.project()))
            .await
            .err()
            .expect("refused");
        assert!(error.to_string().contains(missing), "{error}");
        assert_eq!(bench.copies(), Vec::<PathBuf>::new());
    }
}

#[tokio::test]
async fn a_project_moved_away_here_is_not_made_again() {
    let bench = Bench::new();
    bench.write("a.txt", "A");
    let sandbox = bench.start().await;
    run(
        &sandbox,
        "(sleep 1; echo late > late.txt) >/dev/null 2>&1 &",
    )
    .await;
    fs::rename(bench.project(), bench.path("moved")).expect("move");
    tokio::time::sleep(Duration::from_millis(1300)).await;
    sandbox.stop().await;
    assert!(!bench.project().exists());
    assert_eq!(
        bench.copies().len(),
        1,
        "what only the host has stays there"
    );
}
