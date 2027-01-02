use super::*;
use std::cell::{Cell, RefCell};

/// Keeps checkpoint rows and blobs in memory, the way the storage crate keeps them on disk.
#[derive(Default)]
struct MemoryStore {
    blobs: RefCell<std::collections::BTreeMap<String, Vec<u8>>>,
    rows: RefCell<std::collections::BTreeMap<i64, NewCheckpoint>>,
    next: RefCell<i64>,
}

impl CheckpointStore for MemoryStore {
    fn keep(&self, bytes: &[u8]) -> Result<String, StoreError> {
        let hash = content_hash(bytes);
        self.blobs
            .borrow_mut()
            .entry(hash.clone())
            .or_insert_with(|| bytes.to_vec());
        Ok(hash)
    }

    fn read(&self, hash: &str) -> Option<Vec<u8>> {
        self.blobs.borrow().get(hash).cloned()
    }

    fn add(&self, entry: &NewCheckpoint) -> Result<i64, StoreError> {
        let mut next = self.next.borrow_mut();
        *next += 1;
        self.rows.borrow_mut().insert(*next, entry.clone());
        Ok(*next)
    }

    fn get(&self, id: i64) -> Result<Option<Checkpoint>, StoreError> {
        Ok(self.rows.borrow().get(&id).map(|entry| Checkpoint {
            id,
            entry: entry.clone(),
        }))
    }

    fn drop_checkpoint(&self, id: i64) -> Result<(), StoreError> {
        self.rows.borrow_mut().remove(&id);
        Ok(())
    }
}

/// Deletes for real, standing in for the recycle bin.
struct Binned;

impl Recycler for Binned {
    fn recycle(&self, path: &Path) -> io::Result<()> {
        fs::remove_file(path)
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().expect("temp dir");
    let root = fs::canonicalize(dir.path())
        .expect("real path")
        .join("project");
    fs::create_dir_all(root.join("src")).expect("src");
    fs::write(root.join("notes.md"), "first line\nsecond line\n").expect("notes");
    fs::write(root.join("src").join("App.tsx"), "const answer = 1;\n").expect("app");
    Fixture { _dir: dir, root }
}

fn ops(root: &Path) -> FileOps<MemoryStore, Binned, impl Fn(&str) -> Vec<PathBuf>> {
    let folder = root.to_path_buf();
    FileOps::new(
        Guard::default(),
        MemoryStore::default(),
        Binned,
        move |workspace: &str| {
            if workspace == "w1" {
                vec![folder.clone()]
            } else {
                Vec::new()
            }
        },
    )
}

fn read_back(root: &Path, name: &str) -> String {
    fs::read_to_string(root.join(name)).expect("file reads")
}

#[test]
fn an_edit_round_trips_through_undo() {
    let fx = fixture();
    let ops = ops(&fx.root);

    let edited = ops
        .edit("w1", "notes.md", "second", "third", 0, Some("chat-1"))
        .expect("edit");
    assert_eq!(edited.replaced, 1);
    assert_eq!(read_back(&fx.root, "notes.md"), "first line\nthird line\n");

    ops.revert(edited.checkpoint_id).expect("undo");
    assert_eq!(read_back(&fx.root, "notes.md"), "first line\nsecond line\n");
}

#[test]
fn an_edit_leaves_a_file_that_is_not_utf8_untouched() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let original = b"x = 1\r\nname = Gr\xf6\xdfe\r\n";
    fs::write(fx.root.join("legacy.ini"), original).expect("latin-1 file");

    let refused = ops.edit("w1", "legacy.ini", "x = 1", "x = 2", 0, Some("chat-1"));
    assert!(refused.is_err());
    assert_eq!(
        fs::read(fx.root.join("legacy.ini")).expect("read"),
        original
    );
    assert!(ops.store.rows.borrow().is_empty());
}

/// Writes over a file that holds `original` and returns the answer with what is on disk after it.
fn written_over(
    original: &[u8],
    contents: &str,
    chat: Option<&str>,
) -> (Result<Written, FileError>, Vec<u8>) {
    let fx = fixture();
    let ops = ops(&fx.root);
    let file = fx.root.join("legacy.txt");
    fs::write(&file, original).expect("the file");
    let answer = ops.write("w1", "legacy.txt", contents, chat);
    assert_eq!(ops.store.rows.borrow().len(), usize::from(answer.is_ok()));
    (answer, fs::read(&file).expect("read"))
}

#[test]
fn a_write_leaves_a_file_that_is_not_utf8_untouched() {
    let utf16 = |text: &str, bytes: fn(u16) -> [u8; 2]| -> Vec<u8> {
        text.encode_utf16().flat_map(bytes).collect()
    };
    let files = [
        b"Gr\xf6\xdfe = 5 \x80\r\n".to_vec(),
        utf16("\u{feff}x = 1\r\n", u16::to_le_bytes),
        utf16("\u{feff}x = 1\r\n", u16::to_be_bytes),
        utf16("x = 1\r\n", u16::to_le_bytes),
        utf16("\u{feff}\u{4f60}\u{597d}", u16::to_le_bytes),
        [vec![b'a'; 9_000], b"\xe9".to_vec()].concat(),
    ];
    for original in files {
        for chat in [None, Some("chat-1")] {
            let (answer, after) = written_over(&original, "x = 2\n", chat);
            let refused = answer.expect_err("refused").to_string();
            assert!(refused.contains("not UTF-8"), "{refused}");
            assert_eq!(after, original);
        }
    }
}

#[test]
fn a_model_cannot_write_back_text_that_was_read_with_losses() {
    let lossy = "caf\u{fffd}\n";
    let (answer, after) = written_over("caf\u{e9}\n".as_bytes(), lossy, Some("chat-1"));
    assert!(answer.is_err());
    assert_eq!(after, "caf\u{e9}\n".as_bytes());

    // The person's own typing, and a file that has the character already, are no loss.
    for (original, chat) in [("caf\u{e9}\n", None), ("a \u{fffd}\n", Some("chat-1"))] {
        let (answer, after) = written_over(original.as_bytes(), lossy, chat);
        assert!(answer.is_ok());
        assert_eq!(after, lossy.as_bytes());
    }
}

#[test]
fn a_write_keeps_the_byte_order_mark_a_file_has() {
    let marked = "\u{feff}x = 2\n".as_bytes();
    for contents in ["x = 2\n", "\u{feff}x = 2\n"] {
        let (answer, after) = written_over("\u{feff}x = 1\n".as_bytes(), contents, None);
        assert_eq!(answer.expect("written").bytes, marked.len() as u64);
        assert_eq!(after, marked);
    }
    let (_, plain) = written_over(b"x = 1\n", "x = 2\n", None);
    assert_eq!(plain, b"x = 2\n");
}

#[test]
fn an_image_can_be_written_over_a_file_that_is_not_text() {
    let url = "data:image/png;base64,iVBORw0K";
    let (answer, after) = written_over(b"\x89PNG\x00\xff", url, None);
    assert!(answer.is_ok());
    assert_eq!(after, b"\x89PNG\r\n");
}

#[test]
fn a_read_says_whether_the_text_is_the_file_s_own() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let svg =
        |encoding: &str| format!("<?xml encoding=\"{encoding}\"?><svg><text>\u{e9}</text></svg>");
    let latin1: Vec<u8> = svg("ISO-8859-1").chars().map(|c| c as u8).collect();
    let utf16: Vec<u8> = svg("UTF-16")
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    for (name, bytes, whole) in [
        ("plain.txt", "\u{e9}".as_bytes().to_vec(), true),
        ("latin1.txt", b"\xe9".to_vec(), false),
        ("plain.svg", svg("UTF-8").into_bytes(), true),
        ("latin1.svg", latin1, false),
        ("utf16.svg", utf16, false),
        ("logo.png", b"\x89PNG\x00\xff".to_vec(), true),
    ] {
        fs::write(fx.root.join(name), bytes).expect("the file");
        assert_eq!(ops.read("w1", name).expect("read").utf8, whole, "{name}");
    }
}

#[test]
fn a_write_that_created_a_file_is_undone_by_removing_it() {
    let fx = fixture();
    let ops = ops(&fx.root);

    let written = ops
        .write("w1", "docs/deep/new.md", "hello\n", None)
        .expect("write");
    assert!(written.created);
    assert!(fx.root.join("docs/deep/new.md").exists());

    ops.revert(written.checkpoint_id).expect("undo");
    assert!(!fx.root.join("docs/deep/new.md").exists());
}

#[test]
fn a_deleted_image_comes_back_byte_for_byte() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let bytes = [0x89, 0x50, 0x4e, 0x47, 0x00, 0xff, 0xfe, 0x0d];
    fs::write(fx.root.join("logo.png"), bytes).expect("png");

    let removed = ops.remove("w1", "logo.png", None).expect("delete");
    assert!(!fx.root.join("logo.png").exists());

    ops.revert(removed.checkpoint_id).expect("undo");
    assert_eq!(fs::read(fx.root.join("logo.png")).expect("restored"), bytes);
}

#[test]
fn a_move_is_undone_to_where_it_came_from() {
    let fx = fixture();
    let ops = ops(&fx.root);

    let moved = ops
        .move_path("w1", "notes.md", "docs/notes.md", None)
        .expect("move");
    assert_eq!(moved.from, fx.root.join("notes.md"));

    let undone = ops.revert(moved.checkpoint_id).expect("undo");
    assert_eq!(undone.from, Some(fx.root.join("docs/notes.md")));
    assert_eq!(read_back(&fx.root, "notes.md"), "first line\nsecond line\n");
    assert!(!fx.root.join("docs/notes.md").exists());
}

fn hash_of(root: &Path, name: &str) -> OnDisk {
    OnDisk::File(content_hash(
        &fs::read(root.join(name)).expect("file reads"),
    ))
}

#[test]
fn status_reports_each_row_hashes_beside_the_disk() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let edited = ops
        .edit("w1", "notes.md", "second", "third", 0, None)
        .expect("edit");
    let moved = ops
        .move_path("w1", "notes.md", "moved.md", None)
        .expect("move");
    let folder = ops.move_path("w1", "src", "lib", None).expect("move");

    let ids = [
        edited.checkpoint_id,
        moved.checkpoint_id,
        folder.checkpoint_id,
        999,
    ];
    let states = ops.status(&ids).expect("status");
    assert_eq!(states.len(), 3, "an unknown id is left out");
    let [edit, file_move, folder_move] = &states[..] else {
        unreachable!()
    };
    assert_eq!(edit.disk, OnDisk::Missing, "the edited file moved away");
    assert_eq!(
        file_move.after_hash, edit.after_hash,
        "a move keeps the moved file's hash"
    );
    assert_eq!(file_move.disk, hash_of(&fx.root, "moved.md"));
    assert_eq!(file_move.from_disk, Some(OnDisk::Missing));
    assert_eq!(folder_move.after_hash, None);
    assert_eq!(folder_move.disk, OnDisk::Folder);
    assert!(states.iter().all(|state| state.blocked.is_none()));

    fs::write(fx.root.join("moved.md"), "edited by hand\n").expect("hand edit");
    let states = ops.status(&ids).expect("status");
    assert_ne!(
        states[1].disk,
        OnDisk::File(states[1].after_hash.clone().expect("hash"))
    );
}

#[test]
fn status_blocks_a_row_whose_folder_or_old_bytes_are_gone() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let edited = ops
        .edit("w1", "notes.md", "second", "third", 0, None)
        .expect("edit");
    let before = ops.status(&[edited.checkpoint_id]).expect("status")[0]
        .before_hash
        .clone()
        .expect("hash");
    ops.store.blobs.borrow_mut().remove(&before);
    let states = ops.status(&[edited.checkpoint_id]).expect("status");
    assert!(
        states[0]
            .blocked
            .as_deref()
            .is_some_and(|why| why.contains("no longer stored"))
    );

    let elsewhere = ops.write("w1", "new.md", "hi\n", None).expect("write");
    ops.store
        .rows
        .borrow_mut()
        .get_mut(&elsewhere.checkpoint_id)
        .expect("row")
        .workspace_id = "gone".to_owned();
    assert!(
        ops.status(&[elsewhere.checkpoint_id]).expect("status")[0]
            .blocked
            .is_some()
    );
}

#[cfg(unix)]
#[test]
fn status_does_not_read_through_a_link_out_of_the_workspace() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let edited = ops
        .edit("w1", "notes.md", "second", "third", 0, None)
        .expect("edit");
    let outside = fx.root.with_file_name("secret.md");
    fs::write(&outside, "outside\n").expect("outside");
    fs::remove_file(fx.root.join("notes.md")).expect("remove");
    std::os::unix::fs::symlink(&outside, fx.root.join("notes.md")).expect("link");

    let state = &ops.status(&[edited.checkpoint_id]).expect("status")[0];
    assert!(state.blocked.is_some(), "the guard refuses the link");
    assert_eq!(state.disk, OnDisk::Missing);
}

#[test]
fn undoing_a_moved_file_overwrites_a_later_hand_edit_which_status_shows() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let edited = ops
        .edit("w1", "notes.md", "second", "third", 0, None)
        .expect("edit");
    let moved = ops.move_path("w1", "notes.md", "b.md", None).expect("move");
    fs::write(fx.root.join("b.md"), "hand edit\n").expect("hand edit");

    let states = ops.status(&[moved.checkpoint_id]).expect("status");
    assert_ne!(
        states[0].disk,
        OnDisk::File(states[0].after_hash.clone().expect("hash"))
    );

    ops.revert(moved.checkpoint_id).expect("undo move");
    ops.revert(edited.checkpoint_id).expect("undo edit");
    assert_eq!(read_back(&fx.root, "notes.md"), "first line\nsecond line\n");
    assert!(
        !fx.root.join("b.md").exists(),
        "the hand edit is gone, so the plan must warn first"
    );
}

#[test]
fn an_undo_is_refused_once_the_folder_is_out_of_reach() {
    let fx = fixture();
    let folder = fx.root.clone();
    let open = Cell::new(true);
    let ops = FileOps::new(
        Guard::default(),
        MemoryStore::default(),
        Binned,
        |_: &str| {
            if open.get() {
                vec![folder.clone()]
            } else {
                Vec::new()
            }
        },
    );
    let edited = ops
        .edit("w1", "notes.md", "second", "third", 0, None)
        .expect("edit");

    // The project was closed: the row is still there, the reach is not.
    open.set(false);
    assert!(ops.revert(edited.checkpoint_id).is_err());
    assert_eq!(read_back(&fx.root, "notes.md"), "first line\nthird line\n");
}

#[test]
fn a_data_url_is_written_as_the_bytes_it_carries() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let raw = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a];
    let url = format!("data:image/png;base64,{}", STANDARD.encode(raw));

    ops.write("w1", "upload.png", &url, None).expect("write");
    assert_eq!(fs::read(fx.root.join("upload.png")).expect("written"), raw);
}

#[test]
fn an_svg_comes_back_as_a_data_url_and_as_text() {
    let fx = fixture();
    let ops = ops(&fx.root);
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg"><circle r="5"/></svg>"#;
    fs::write(fx.root.join("icon.svg"), svg).expect("svg");

    let opened = ops.read("w1", "icon.svg").expect("read");
    assert_eq!(opened.kind, ContentKind::Image);
    assert_eq!(opened.mime, Some("image/svg+xml"));
    assert_eq!(opened.text, svg);
    assert!(
        opened
            .data_url
            .is_some_and(|url| url.starts_with("data:image/svg+xml;base64,"))
    );
}

#[test]
fn search_skips_credentials_and_generated_folders() {
    let fx = fixture();
    let ops = ops(&fx.root);
    fs::write(fx.root.join(".env"), "API_KEY=hunter2\n").expect("env");
    fs::create_dir_all(fx.root.join("node_modules")).expect("modules");
    fs::write(fx.root.join("node_modules/index.js"), "const answer = 2;\n").expect("module");
    fs::create_dir_all(fx.root.join(".ssh")).expect("ssh");
    fs::write(fx.root.join(".ssh/id_rsa"), "PRIVATE\n").expect("key");

    let by_text = ops
        .search(
            "w1",
            &Query {
                text: "hunter2".into(),
                ..Query::default()
            },
        )
        .expect("search");
    assert!(by_text.hits.is_empty());

    let by_name = ops
        .search(
            "w1",
            &Query {
                name: "id_rsa".into(),
                ..Query::default()
            },
        )
        .expect("search");
    assert!(by_name.hits.is_empty());

    let answers = ops
        .search(
            "w1",
            &Query {
                text: "answer".into(),
                ..Query::default()
            },
        )
        .expect("search");
    assert_eq!(answers.hits.len(), 1);
    assert_eq!(answers.hits[0].line, Some(1));
}

#[cfg(unix)]
#[test]
fn search_skips_storage_named_through_a_link() {
    let fx = fixture();
    let data = fx.root.join("Draggy");
    fs::create_dir_all(&data).expect("data");
    fs::write(data.join("settings.json"), "storage-secret\n").expect("settings");
    let link = fx.root.with_file_name("link");
    std::os::unix::fs::symlink(&fx.root, &link).expect("link");
    // A link inside the project is not followed by the walk, so it cannot reach the storage either.
    std::os::unix::fs::symlink(&data, fx.root.join("shortcut")).expect("shortcut");
    let folder = fx.root.clone();
    let ops = FileOps::new(
        Guard::new([link.join("Draggy")]),
        MemoryStore::default(),
        Binned,
        move |_: &str| vec![folder.clone()],
    );

    let found = ops
        .search(
            "w1",
            &Query {
                text: "storage-secret".into(),
                ..Query::default()
            },
        )
        .expect("search");
    assert!(found.hits.is_empty(), "{:?}", found.hits);
}

/// FileOps for a chat with no project: its folder lies inside Draggy's storage, as `<data>/chats/<id>`.
fn chat_ops(
    data: &Path,
    chat: &Path,
) -> FileOps<MemoryStore, Binned, impl Fn(&str) -> Vec<PathBuf>> {
    let folder = chat.to_path_buf();
    FileOps::new(
        Guard::new([data.to_path_buf()]),
        MemoryStore::default(),
        Binned,
        move |_: &str| vec![folder.clone()],
    )
}

#[test]
fn a_chat_folder_inside_storage_is_written_searched_and_undone() {
    let fx = fixture();
    let data = fx.root.join("Draggy");
    let chat = data.join("chats").join("c1");
    fs::create_dir_all(&chat).expect("chat");
    let ops = chat_ops(&data, &chat);

    let written = ops
        .write("chat:c1", "notes.md", "chat-note\n", None)
        .expect("write");
    let found = ops
        .search(
            "chat:c1",
            &Query {
                text: "chat-note".into(),
                ..Query::default()
            },
        )
        .expect("search");
    assert_eq!(found.hits.len(), 1);
    ops.revert(written.checkpoint_id).expect("undo");
    assert!(!chat.join("notes.md").exists());
}

#[cfg(unix)]
#[test]
fn search_skips_storage_when_the_project_is_named_through_another_link() {
    let fx = fixture();
    fs::create_dir_all(fx.root.join("Draggy")).expect("data");
    fs::write(
        fx.root.join("Draggy").join("settings.json"),
        "storage-secret\n",
    )
    .expect("settings");
    let [one, two] = ["one", "two"].map(|name| fx.root.with_file_name(name));
    std::os::unix::fs::symlink(&fx.root, &one).expect("one");
    std::os::unix::fs::symlink(&fx.root, &two).expect("two");
    let folder = two.clone();
    let ops = FileOps::new(
        Guard::new([one.join("Draggy")]),
        MemoryStore::default(),
        Binned,
        move |_: &str| vec![folder.clone()],
    );

    let found = ops
        .search(
            "w1",
            &Query {
                text: "storage-secret".into(),
                ..Query::default()
            },
        )
        .expect("search");
    assert!(found.hits.is_empty(), "{:?}", found.hits);
}

#[cfg(windows)]
#[test]
fn search_skips_storage_when_the_project_is_spelled_in_lower_case() {
    let fx = fixture();
    let data = fx.root.join("Draggy");
    fs::create_dir_all(&data).expect("data");
    fs::write(data.join("settings.json"), "storage-secret\n").expect("settings");
    let plain = fx
        .root
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .to_owned();
    let folder = PathBuf::from(plain.to_lowercase());
    let ops = FileOps::new(
        Guard::new([PathBuf::from(&plain).join("Draggy")]),
        MemoryStore::default(),
        Binned,
        move |_: &str| vec![folder.clone()],
    );

    let found = ops
        .search(
            "w1",
            &Query {
                text: "storage-secret".into(),
                ..Query::default()
            },
        )
        .expect("search");
    assert!(found.hits.is_empty(), "{:?}", found.hits);
}

#[test]
fn search_stops_at_its_limit_and_never_goes_past_fifty() {
    let fx = fixture();
    let ops = ops(&fx.root);
    for i in 0..60 {
        fs::write(fx.root.join(format!("hit{i:02}.txt")), "needle here\n").expect("hit");
    }

    let capped = ops
        .search(
            "w1",
            &Query {
                text: "needle".into(),
                limit: None,
                ..Query::default()
            },
        )
        .expect("search");
    assert_eq!(capped.hits.len(), 50);

    let asked = ops
        .search(
            "w1",
            &Query {
                text: "needle".into(),
                limit: Some(3.0),
                ..Query::default()
            },
        )
        .expect("search");
    assert_eq!(asked.hits.len(), 3);
    assert_eq!(asked.hits[0].line, Some(1));

    // TS quirk: Number(2.5) is kept, so the walk stops after three hits, not two.
    let fractional = ops
        .search(
            "w1",
            &Query {
                text: "needle".into(),
                limit: Some(2.5),
                ..Query::default()
            },
        )
        .expect("search");
    assert_eq!(fractional.hits.len(), 3);
}

#[test]
fn a_listing_puts_folders_first_and_ignores_case_when_sorting() {
    let fx = fixture();
    let ops = ops(&fx.root);
    fs::write(fx.root.join("Beta.md"), "").expect("beta");
    fs::write(fx.root.join("alpha.md"), "").expect("alpha");

    let listing = ops.list("w1", ".").expect("list");
    let names: Vec<&str> = listing
        .entries
        .iter()
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(names, ["src", "alpha.md", "Beta.md", "notes.md"]);
}

#[test]
fn edits_refuse_missing_and_repeated_text() {
    let text = "same\nsame\n";
    assert!(apply_edit(text, "absent", "x", 0).is_err());
    assert!(apply_edit(text, "same", "x", 0).is_err());
    assert_eq!(
        apply_edit(text, "same", "x", 2).expect("two").next,
        "x\nx\n"
    );
    assert!(apply_edit(text, "", "x", 0).is_err());
}

#[test]
fn a_name_is_the_last_piece_of_the_path() {
    assert_eq!(name_of("/work/project/src/App.tsx"), "App.tsx");
    assert_eq!(name_of("C:\\work\\notes.md"), "notes.md");
    assert_eq!(name_of("/"), "/");
}
