//! A reply asks which of its changes can still be undone each time it is drawn. That answer comes from the
//! database alone: a change to a very large file must not be read for it, as the rewind preview's hashes are.

use std::fs::File;
use std::path::PathBuf;
use std::sync::Arc;

use draggy_storage::{CheckpointInput, Storage};
use draggy_tools::files::FileOps;
use draggy_tools::fs_guard::Guard;
use draggy_win::storage::checkpoints::{RecycleBin, Store};

const LARGE: u64 = 300 * 1024 * 1024;

/// Bytes this process has read through system calls so far.
#[cfg(target_os = "linux")]
fn bytes_read() -> u64 {
    let io = std::fs::read_to_string("/proc/self/io").expect("/proc/self/io");
    io.lines()
        .find_map(|line| line.strip_prefix("rchar: "))
        .and_then(|count| count.trim().parse().ok())
        .expect("an rchar line")
}

#[cfg(not(target_os = "linux"))]
fn bytes_read() -> u64 {
    0
}

#[test]
fn the_held_answer_never_reads_a_changed_file() {
    let dir = tempfile::tempdir().expect("tempdir");
    let (data, project) = (dir.path().join("data"), dir.path().join("project"));
    std::fs::create_dir_all(&project).expect("project");
    let large = project.join("large.bin");
    File::create(&large)
        .and_then(|file| file.set_len(LARGE))
        .expect("a large file");
    let storage = Arc::new(Storage::open(&data).expect("open"));
    let id = storage
        .add_checkpoint(&CheckpointInput {
            workspace_id: Some("ws".to_owned()),
            path: large.to_string_lossy().into_owned(),
            action: Some("write".to_owned()),
            after_hash: Some("a".repeat(64)),
            created_at: 1.0,
            ..CheckpointInput::default()
        })
        .expect("a change to the large file");

    let before = bytes_read();
    assert_eq!(storage.held_checkpoints(&[id]).expect("held"), [id]);
    let held_read = bytes_read() - before;

    // The rewind preview hashes what is on disk, so the count does see a read of the large file.
    let ops = FileOps::new(
        Guard::new([data.clone()]),
        Store::new(Arc::clone(&storage), &data),
        RecycleBin,
        move |_: &str| -> Vec<PathBuf> { vec![project.clone()] },
    );
    let before = bytes_read();
    assert_eq!(ops.status(&[id]).expect("status").len(), 1);
    let status_read = bytes_read() - before;

    if cfg!(target_os = "linux") {
        assert!(
            status_read >= LARGE,
            "the count missed the preview's read: {status_read}"
        );
        assert!(
            held_read < 1024 * 1024,
            "the held answer read {held_read} bytes"
        );
    }
}
