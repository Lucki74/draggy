//! Checks against a server that takes its time to start: `tests/slow-server.sh` stands in for gopls.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use crate::{Check, Checked, Manager};

struct Project {
    folder: tempfile::TempDir,
}

impl Project {
    /// A project whose server runs `start` before it answers.
    fn new(manager: &Manager, start: &str) -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        std::fs::write(folder.path().join("start"), start).expect("its start");
        for file in ["a.go", "b.go"] {
            std::fs::write(folder.path().join(file), "package a\n").expect("a source file");
        }
        // Not written by the test: a file another thread's child still has open cannot be run.
        let program = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/slow-server.sh");
        manager
            .programs
            .lock()
            .expect("programs")
            .insert("gopls", Some(program));
        Self { folder }
    }

    /// Checks `file` as an edit of it does.
    async fn check(&self, manager: &Manager, file: &str, timeout: Duration) -> Checked {
        let root = self.root();
        let files = [(root.join(file), "package a\n".to_owned())];
        let check = Check {
            sandboxed: false,
            timeout,
        };
        manager.check(&root, &files, check).await
    }

    fn root(&self) -> PathBuf {
        self.folder.path().canonicalize().expect("the folder")
    }

    fn lines(&self, file: &str) -> usize {
        let text = std::fs::read_to_string(self.folder.path().join(file)).unwrap_or_default();
        text.lines().count()
    }
}

const LONG: Duration = Duration::from_secs(15);

#[tokio::test(flavor = "multi_thread")]
async fn the_first_edit_does_not_wait_for_a_slow_server_and_a_later_one_uses_it() {
    let manager = Manager::new();
    let project = Project::new(&manager, "sleep 3");
    let started = Instant::now();
    let first = project
        .check(&manager, "a.go", Duration::from_millis(300))
        .await;
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the edit took {:?}",
        started.elapsed()
    );
    assert_eq!(first.unanswered, [project.root().join("a.go")]);

    let later = project.check(&manager, "a.go", LONG).await;
    assert_eq!((later.diagnostics.len(), later.unanswered.len()), (1, 0));
    assert_eq!(project.lines("starts"), 1);
    manager.stop_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_edits_at_once_start_one_server() {
    let manager = Manager::new();
    let project = Project::new(&manager, "sleep 1");
    let (one, two) = tokio::join!(
        project.check(&manager, "a.go", LONG),
        project.check(&manager, "b.go", LONG)
    );
    assert_eq!((one.diagnostics.len(), two.diagnostics.len()), (1, 1));
    assert_eq!(project.lines("starts"), 1);
    manager.stop_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_server_does_not_hold_up_another_project() {
    let manager = Manager::new();
    let slow = Arc::new(Project::new(&manager, "sleep 6"));
    let waiting = {
        let (manager, slow) = (manager.clone(), slow.clone());
        tokio::spawn(async move { slow.check(&manager, "a.go", LONG).await })
    };
    while slow.lines("starts") == 0 {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let quick = Project::new(&manager, "");
    let started = Instant::now();
    let found = quick.check(&manager, "a.go", LONG).await;
    assert_eq!(found.diagnostics.len(), 1);
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "it took {:?}",
        started.elapsed()
    );
    waiting.abort();
    manager.stop_all().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_is_still_starting_ends_with_the_app() {
    let manager = Manager::new();
    let project = Project::new(&manager, "while sleep 0.1; do echo alive >> beats; done");
    project
        .check(&manager, "a.go", Duration::from_millis(500))
        .await;
    manager.stop_all().await;
    // A sleep that was under way may still finish.
    tokio::time::sleep(Duration::from_millis(300)).await;
    let beats = project.lines("beats");
    assert!(beats > 0, "it never ran");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(project.lines("beats"), beats, "it went on without the app");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_server_that_does_not_start_is_not_tried_with_every_edit() {
    let manager = Manager::new();
    let project = Project::new(&manager, "exit 1");
    for _ in 0..2 {
        let started = Instant::now();
        let found = project.check(&manager, "a.go", LONG).await;
        assert_eq!(found.unanswered.len(), 1);
        assert!(started.elapsed() < Duration::from_secs(5));
    }
    assert_eq!(project.lines("starts"), 1);
}
