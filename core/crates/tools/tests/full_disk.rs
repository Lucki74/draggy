//! A change that runs out of room leaves the user's file as it was. The system's own limit on a file's size stands in
//! for a full disk, so writes stop part of the way without administrator rights.
#![cfg(unix)]

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use draggy_tools::files::{
    Checkpoint, CheckpointStore, FileOps, NewCheckpoint, Recycler, StoreError, content_hash,
};
use draggy_tools::fs_guard::Guard;

const FOLDER: &str = "DRAGGY_FULL_DISK_TEST";
/// Past the limit below, however the shell counts its blocks.
const MUCH: usize = 40_000;

#[derive(Default)]
struct Memory {
    blobs: RefCell<BTreeMap<String, Vec<u8>>>,
    rows: RefCell<Vec<NewCheckpoint>>,
}

impl CheckpointStore for Memory {
    fn keep(&self, bytes: &[u8]) -> Result<String, StoreError> {
        let hash = content_hash(bytes);
        self.blobs.borrow_mut().insert(hash.clone(), bytes.to_vec());
        Ok(hash)
    }

    fn read(&self, hash: &str) -> Option<Vec<u8>> {
        self.blobs.borrow().get(hash).cloned()
    }

    fn add(&self, entry: &NewCheckpoint) -> Result<i64, StoreError> {
        self.rows.borrow_mut().push(entry.clone());
        Ok(self.rows.borrow().len() as i64)
    }

    fn get(&self, id: i64) -> Result<Option<Checkpoint>, StoreError> {
        let row = self.rows.borrow().get(id as usize - 1).cloned();
        Ok(row.map(|entry| Checkpoint { id, entry }))
    }

    fn drop_checkpoint(&self, _: i64) -> Result<(), StoreError> {
        Ok(())
    }
}

struct NoBin;

impl Recycler for NoBin {
    fn recycle(&self, _: &Path) -> io::Result<()> {
        Err(io::Error::other("nothing may be thrown away here"))
    }
}

#[test]
fn a_write_that_runs_out_of_room_leaves_the_old_text() {
    let dir = tempfile::tempdir().expect("temp dir");
    // Its output comes through a pipe: the limit would also stop it in a log file that has grown past it.
    let output = Command::new("sh")
        .args([
            "-c",
            "trap '' XFSZ; ulimit -f 8; exec \"$0\" --exact with_little_room --nocapture",
        ])
        .arg(std::env::current_exe().expect("this test"))
        .env(FOLDER, dir.path())
        .output()
        .expect("starts");
    let said = String::from_utf8_lossy(&output.stdout) + String::from_utf8_lossy(&output.stderr);
    assert!(output.status.success(), "{said}");
    assert!(said.contains("1 passed"), "{said}");
}

/// Run by the test above under the limit. On its own it does nothing.
#[test]
fn with_little_room() {
    let Some(root) = std::env::var_os(FOLDER).map(PathBuf::from) else {
        return;
    };
    let much = "x".repeat(MUCH);
    assert!(
        fs::write(root.join("probe"), &much).is_err(),
        "there is no limit, so this proves nothing"
    );
    fs::remove_file(root.join("probe")).expect("removes");

    let folder = root.clone();
    let ops = FileOps::new(
        Guard::default(),
        Memory::default(),
        NoBin,
        move |_: &str| vec![folder.clone()],
    );
    let old = "the old text\n".repeat(50);
    let holds = |name: &str| fs::read_to_string(root.join(name)).expect("reads");
    fs::write(root.join("plain.txt"), &old).expect("old");
    fs::write(root.join("two-names.txt"), &old).expect("old");
    fs::hard_link(root.join("two-names.txt"), root.join("other.txt")).expect("links");

    for name in ["plain.txt", "two-names.txt"] {
        assert!(ops.write("w", name, &much, None).is_err());
        assert_eq!(holds(name), old, "{name} after a write");
        assert!(ops.edit("w", name, &old, &much, 1, None).is_err());
        assert_eq!(holds(name), old, "{name} after an edit");
    }
    assert!(ops.write("w", "new.txt", &much, None).is_err());

    // An undo that has no room for the longer text from before.
    let before_hash = Some(content_hash(much.as_bytes()));
    let store = Memory::default();
    store.keep(much.as_bytes()).expect("keeps");
    store
        .add(&NewCheckpoint {
            workspace_id: "w".to_owned(),
            chat_id: None,
            path: fs::canonicalize(root.join("plain.txt")).expect("path"),
            action: draggy_tools::files::Action::Write,
            detail: None,
            before_hash,
            after_hash: None,
        })
        .expect("row");
    let folder = root.clone();
    let undo = FileOps::new(Guard::default(), store, NoBin, move |_: &str| {
        vec![folder.clone()]
    });
    assert!(undo.revert(1).is_err());
    assert_eq!(holds("plain.txt"), old, "after an undo");

    let mut names: Vec<_> = fs::read_dir(&root)
        .expect("lists")
        .map(|entry| entry.expect("entry").file_name())
        .collect();
    names.sort();
    assert_eq!(names, ["other.txt", "plain.txt", "two-names.txt"]);
}
