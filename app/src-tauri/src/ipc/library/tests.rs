use super::*;
use std::sync::atomic::AtomicUsize;

#[test]
fn an_argument_the_window_left_out_is_empty() {
    assert_eq!(given(None), "");
    assert_eq!(given(Some(&Value::Null)), "");
    assert_eq!(given(Some(&json!("qwen"))), "qwen");
}

/// The tests share one store, so a test that writes passages holds this while another counts them.
static WRITES: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Returns a vector per input without touching a server; counts the calls.
struct Fake {
    calls: AtomicUsize,
    fail: bool,
}

impl Embedder for Fake {
    fn available<'a>(&'a self, _model: &'a str) -> Pending<'a, bool> {
        Box::pin(async { true })
    }

    fn embed<'a>(
        &'a self,
        _model: &'a str,
        inputs: Vec<String>,
    ) -> Pending<'a, Result<Vec<Vec<f32>>, String>> {
        Box::pin(async move {
            self.calls.fetch_add(1, Ordering::SeqCst);
            if self.fail {
                return Err("Embedding failed (500): boom".to_owned());
            }
            Ok(inputs
                .iter()
                .map(|text| vec![text.len() as f32, 1.0])
                .collect())
        })
    }
}

fn passage(heading: &str, text: &str) -> Chunk {
    Chunk {
        heading: heading.to_owned(),
        text: text.to_owned(),
    }
}

#[test]
fn heading_is_embedded_above_body() {
    assert_eq!(
        embed_input(&passage("Terms", "Net 30"), "text: "),
        "text: Terms\n\nNet 30"
    );
    assert_eq!(embed_input(&passage("", "Net 30"), ""), "Net 30");
}

#[test]
fn passages_batch_in_order_by_sixteen() {
    let passages: Vec<Chunk> = (0..35).map(|i| passage("", &i.to_string())).collect();
    let batches = embed_batches(&passages, "");
    let sizes: Vec<usize> = batches.iter().map(Vec::len).collect();
    assert_eq!(sizes, vec![16, 16, 3]);
    let flat: Vec<String> = batches.into_iter().flatten().collect();
    let expected: Vec<String> = (0..35).map(|i| i.to_string()).collect();
    assert_eq!(flat, expected);
}

#[tokio::test]
async fn index_file_stores_one_vector_per_passage() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let file_path = dir.path().join("notes.md");
    let body = "Payment is due within thirty days of the invoice date. ".repeat(40);
    std::fs::write(&file_path, format!("# Terms\n\n{body}")).expect("write note");
    let size = std::fs::metadata(&file_path).expect("stat").len();
    let info = FileInfo {
        path: file_path,
        mtime: 1,
        size,
    };
    let source_id = db(dir.path(), |s| s.ensure_source("/notes", "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };

    let outcome = index_file(dir.path(), &fake, None, source_id, &info, "nomic", None).await;
    assert!(matches!(outcome, Ok((false, count)) if count > 0));
    assert!(fake.calls.load(Ordering::SeqCst) >= 1);
}

/// Writes `names` as notes in `dir` and returns them as the walk would.
fn notes(dir: &Path, names: &[&str]) -> Vec<FileInfo> {
    let body = "Payment is due within thirty days of the invoice date. ".repeat(4);
    names
        .iter()
        .map(|name| {
            let path = dir.join(name);
            std::fs::write(&path, &body).expect("write note");
            FileInfo {
                path,
                mtime: 1,
                size: body.len() as u64,
            }
        })
        .collect()
}

#[tokio::test]
async fn a_full_library_keeps_the_rows_of_unchanged_files() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let key = dir.path().to_string_lossy().into_owned();
    let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let mut files = notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let stored = || db(dir.path(), move |s| s.existing_files(source_id));
    index_files(
        dir.path(),
        &fake,
        None,
        source_id,
        &files,
        "nomic",
        i64::MAX,
        |_, _| {},
    )
    .await
    .expect("first run");
    assert_eq!(stored().await.expect("rows").len(), 3);

    // A ceiling of nothing: the library is full before the run starts.
    files.extend(notes(dir.path(), &["d.md"]));
    let outcome = index_files(
        dir.path(),
        &fake,
        None,
        source_id,
        &files,
        "nomic",
        0,
        |_, _| {},
    )
    .await
    .expect("full run");
    assert_eq!(outcome["skipped"], json!(3));
    assert_eq!(outcome["indexed"], json!(0));
    assert_eq!(outcome["ceiling"], json!(true));
    assert_eq!(stored().await.expect("rows").len(), 3);
}

#[tokio::test]
async fn only_files_that_are_really_gone_lose_their_rows() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let root = dir.path().join("shared");
    let held = root.join("held");
    std::fs::create_dir_all(&held).expect("folders");
    let key = root.to_string_lossy().into_owned();
    let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    notes(&root, &["a.md", "b.md"]);
    notes(&held, &["c.md"]);
    let files = scan::walk(&root).files;
    index_files(
        dir.path(),
        &fake,
        None,
        source_id,
        &files,
        "nomic",
        i64::MAX,
        |_, _| {},
    )
    .await
    .expect("run");
    let forget = async |walked: &Walked| {
        forget_gone_files(dir.path(), None, source_id, &root, walked)
            .await
            .expect("looked")
    };
    let rows = async || {
        db(dir.path(), move |s| s.existing_files(source_id))
            .await
            .expect("rows")
            .len()
    };
    assert_eq!(rows().await, 3);

    // The folder can't be read, or stands empty because its drive is not connected.
    let unread = Walked {
        unread: vec![root.clone()],
        ..Walked::default()
    };
    assert!(!forget(&unread).await);
    let elsewhere = dir.path().join("elsewhere");
    std::fs::rename(&root, &elsewhere).expect("disconnect");
    std::fs::create_dir(&root).expect("empty place");
    assert!(!forget(&scan::walk(&root)).await);
    assert_eq!(rows().await, 3);
    std::fs::remove_dir(&root).expect("empty place");
    std::fs::rename(&elsewhere, &root).expect("connect");

    // One folder inside can't be read: its file stays, and a deleted one goes.
    std::fs::remove_file(root.join("a.md")).expect("delete");
    let mut walked = scan::walk(&root);
    walked.files.retain(|file| !file.path.starts_with(&held));
    walked.unread.push(held.clone());
    assert!(forget(&walked).await);
    assert_eq!(rows().await, 2);
    std::fs::remove_dir_all(&held).expect("delete");
    assert!(forget(&scan::walk(&root)).await);
    assert_eq!(rows().await, 1);
}

#[tokio::test]
async fn a_run_that_did_not_work_leaves_the_model_searches_use() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let named = async || {
        db(dir.path(), |s| s.meta("embed_model"))
            .await
            .expect("read")
    };
    for (model, worked, expected) in [
        ("nomic", false, "nomic"),
        ("mxbai", false, "nomic"),
        ("mxbai", true, "mxbai"),
    ] {
        keep_model(dir.path(), model, worked).await.expect("saved");
        assert_eq!(named().await.as_deref(), Some(expected));
    }
}

#[tokio::test]
async fn a_new_embedding_model_embeds_unchanged_files_again() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let key = dir.path().to_string_lossy().into_owned();
    let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let files = notes(dir.path(), &["a.md"]);
    let run = |model: &'static str| {
        index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            model,
            i64::MAX,
            |_, _| {},
        )
    };
    run("nomic").await.expect("first model");
    assert_eq!(run("nomic").await.expect("same model")["skipped"], json!(1));
    let outcome = run("mxbai").await.expect("new model");
    assert_eq!(outcome["indexed"], json!(1));
    let rows = db(dir.path(), move |s| s.existing_files(source_id))
        .await
        .expect("rows");
    assert_eq!(
        rows.values().next().and_then(|row| row.model.as_deref()),
        Some("mxbai")
    );
}

/// The vector size a store was made with, and how many points went in.
type Kept = Arc<Mutex<(Option<usize>, usize)>>;

/// A Qdrant that takes only vectors of the size it was made with.
fn one_size_qdrant() -> (VectorStore, Kept) {
    use std::io::{BufRead, BufReader, Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    let kept = Arc::new(Mutex::new((None, 0)));
    let shared = Arc::clone(&kept);
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().expect("clone"));
            let (mut head, mut length) = (String::new(), 0);
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).expect("line");
                if let Some(size) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = size.trim().parse().expect("length");
                }
                if line.trim().is_empty() {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).expect("body");
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let mut kept = shared.lock().expect("kept");
            let ok = if head.starts_with("DELETE") {
                *kept = (None, 0);
                true
            } else if head.starts_with("GET") {
                kept.0.is_some()
            } else if let Some(points) = body["points"].as_array() {
                let fits = |point: &Value| point["vector"].as_array().map(Vec::len) == kept.0;
                let fit = points.iter().all(fits);
                kept.1 += if fit { points.len() } else { 0 };
                fit
            } else {
                if let Some(size) = body["vectors"]["size"].as_u64() {
                    kept.0 = Some(size as usize);
                }
                true
            };
            let status = if ok { "200 OK" } else { "400 Bad Request" };
            let reply =
                format!("HTTP/1.1 {status}\r\ncontent-length: 2\r\nconnection: close\r\n\r\n{{}}");
            stream.write_all(reply.as_bytes()).expect("reply");
        }
    });
    let choice = draggy_knowledge::StoreChoice::Qdrant {
        url,
        collection: "draggy".into(),
    };
    let store = VectorStore::from_choice(&choice, None).expect("store");
    (store.expect("external"), kept)
}

#[tokio::test]
async fn an_external_store_starts_over_for_a_model_with_longer_vectors() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let key = dir.path().to_string_lossy().into_owned();
    let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let files = notes(dir.path(), &["a.md", "b.md"]);
    let (store, kept) = one_size_qdrant();
    let run = |model: &'static str| {
        let (dir, fake, store, files) = (dir.path(), &fake, &store, &files);
        async move {
            index_files(
                dir,
                fake,
                Some(store),
                source_id,
                files,
                model,
                i64::MAX,
                |_, _| {},
            )
            .await
            .expect("runs")
        }
    };
    run("short").await;
    // Two numbers a vector is what the fake makes, so the old collection is told it holds three.
    kept.lock().expect("kept").0 = Some(3);
    assert_eq!(run("long").await["failed"], json!(2), "without room");
    assert_eq!(run("long").await["skipped"], json!(0), "and tried again");
    make_room(dir.path(), &store, "long").await.expect("resets");
    assert_eq!(run("long").await["indexed"], json!(2));
    let points = kept.lock().expect("kept").1;
    assert!(points >= 2);
    make_room(dir.path(), &store, "long").await.expect("keeps");
    assert_eq!(kept.lock().expect("kept").1, points, "only once");
}

#[tokio::test]
async fn a_new_embedding_model_embeds_files_again_in_a_full_library() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let key = dir.path().to_string_lossy().into_owned();
    let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let files = notes(dir.path(), &["a.md", "b.md"]);
    index_files(
        dir.path(),
        &fake,
        None,
        source_id,
        &files,
        "nomic",
        i64::MAX,
        |_, _| {},
    )
    .await
    .expect("first model");
    // The library is exactly full with the first model's passages.
    let ceiling = db(dir.path(), |s| s.total_chunks()).await.expect("total");
    let outcome = index_files(
        dir.path(),
        &fake,
        None,
        source_id,
        &files,
        "mxbai",
        ceiling,
        |_, _| {},
    )
    .await
    .expect("new model");
    assert_eq!(outcome["indexed"], json!(2));
    assert_eq!(outcome["ceiling"], json!(false));
}

#[tokio::test]
async fn a_fixture_folder_is_ingested_and_a_passage_found_at_its_line() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let key = dir.path().to_string_lossy().into_owned();
    let source_id = db(dir.path(), move |s| s.ensure_source(&key, "project-a"))
        .await
        .expect("source");
    let write = |name: &str, body: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, body).expect("write");
        FileInfo {
            path,
            mtime: 1,
            size: body.len() as u64,
        }
    };
    let files = vec![
        write(
            "terms.md",
            "# Terms\n\nPayment is due within thirty days of the invoice date and late fees apply.\n",
        ),
        write(
            "shipping.md",
            "# Shipping\n\nIntro.\n\nParcels leave by courier every weekday morning from the north depot.\n",
        ),
    ];
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let outcome = index_files(
        dir.path(),
        &fake,
        None,
        source_id,
        &files,
        "nomic",
        i64::MAX,
        |_, _| {},
    )
    .await
    .expect("index");
    assert_eq!(outcome["indexed"], json!(2));
    let mut hits = db(dir.path(), move |s| {
        let allowed = s.scope_ids("project-a")?;
        let keyword = s.keyword_candidates("courier depot", &allowed, CANDIDATE_DEPTH);
        s.hydrate(&fuse(&[], &keyword, 5))
    })
    .await
    .expect("search");
    assert_eq!(hits.len(), 1);
    assert!(hits[0].path.ends_with("shipping.md"));
    stack::add_lines(&mut hits).await;
    assert_eq!(
        hits[0].line, 3,
        "the passage starts at the paragraph under its heading"
    );
    assert_eq!(hits[0].to_json()["line"], json!(3));
    let other = db(dir.path(), |s| s.scope_ids("project-b"))
        .await
        .expect("scope");
    assert!(
        !other.contains(&source_id),
        "another project does not see these documents"
    );
}

#[tokio::test]
async fn switching_the_embedder_rebuilds_the_index() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let key = dir.path().to_string_lossy().into_owned();
    let source_id = db(dir.path(), move |s| s.ensure_source(&key, "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let files = notes(dir.path(), &["a.md", "b.md"]);
    let local = draggy_knowledge::Settings::default();
    let cloud = draggy_knowledge::Settings {
        embedder: draggy_knowledge::EmbedderChoice::Cloud {
            url: "https://api.example.com/v1".into(),
            model: "embed-3".into(),
        },
        ..Default::default()
    };
    let run = |key: String| {
        let (fake, files, root) = (&fake, &files, dir.path());
        async move {
            index_files(
                root,
                fake,
                None,
                source_id,
                files,
                &key,
                i64::MAX,
                |_, _| {},
            )
            .await
            .expect("run")
        }
    };
    assert_eq!(run(local.index_key("nomic")).await["indexed"], json!(2));
    assert_eq!(run(local.index_key("nomic")).await["skipped"], json!(2));
    assert_eq!(run(cloud.index_key("nomic")).await["indexed"], json!(2));
    assert_eq!(run(cloud.index_key("nomic")).await["skipped"], json!(2));
}

#[tokio::test]
async fn index_file_reports_embedding_failure() {
    let dir = tempfile::tempdir().expect("temp dir");
    let file_path = dir.path().join("broken.txt");
    let body = "Payment is due within thirty days of the invoice date. ".repeat(4);
    std::fs::write(&file_path, &body).expect("write");
    let info = FileInfo {
        path: file_path,
        mtime: 1,
        size: body.len() as u64,
    };
    let source_id = db(dir.path(), |s| s.ensure_source("/broken", "default"))
        .await
        .expect("source");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: true,
    };

    let outcome = index_file(dir.path(), &fake, None, source_id, &info, "nomic", None).await;
    assert!(matches!(outcome, Err(Failure::Embed(ref m)) if m.contains("500")));
}

#[tokio::test]
async fn a_folder_inside_an_indexed_one_gets_its_files_too() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let files = notes(dir.path(), &["a.md", "b.md"]);
    for folder in ["/outer", "/outer/inner"] {
        let source_id = db(dir.path(), move |s| s.ensure_source(folder, "nested"))
            .await
            .expect("source");
        let outcome = index_files(
            dir.path(),
            &fake,
            None,
            source_id,
            &files,
            "nomic",
            i64::MAX,
            |_, _| {},
        )
        .await
        .expect("run");
        assert_eq!(
            (&outcome["indexed"], &outcome["failed"]),
            (&json!(2), &json!(0))
        );
    }

    // Both folders hold the passage, and a search shows it once.
    let (hits, allowed) = db(dir.path(), |s| {
        let allowed = s.scope_ids("nested")?;
        let found = s.keyword_candidates("payment", &allowed, 10);
        Ok((s.hydrate(&fuse(&[], &found, 10))?, allowed))
    })
    .await
    .expect("hits");
    assert_eq!(hits.len(), 4);
    assert_eq!(shown(hits, &allowed, 10).len(), 2);
}

#[tokio::test]
async fn a_run_stops_when_its_folder_was_removed_meanwhile() {
    let _writes = WRITES.lock().await;
    let dir = tempfile::tempdir().expect("temp dir");
    let fake = Fake {
        calls: AtomicUsize::new(0),
        fail: false,
    };
    let files = notes(dir.path(), &["a.md", "b.md", "c.md"]);
    let source_id = db(dir.path(), |s| s.ensure_source("/removed", "default"))
        .await
        .expect("source");
    let outcome = index_files(
        dir.path(),
        &fake,
        None,
        source_id,
        &files,
        "nomic",
        i64::MAX,
        |position, _| {
            if position == 2 {
                let mut store = STORE.lock().expect("store");
                let store = store.as_mut().expect("open");
                store.remove_source(source_id).expect("remove");
            }
        },
    )
    .await
    .expect("run");
    assert_eq!(
        (&outcome["indexed"], &outcome["failed"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(fake.calls.load(Ordering::SeqCst), 1);
}

#[test]
fn a_chat_database_that_was_damaged_once_is_remembered() {
    let folder = tempfile::tempdir().expect("folder");
    let file = |name: &str| std::fs::write(folder.path().join(name), "x").expect("write");
    file("draggy.db");
    file("library.db.corrupt-1");
    assert!(!was_damaged(folder.path()));
    file("draggy.db.corrupt-2026-12-27");
    assert!(was_damaged(folder.path()));
    assert!(was_damaged(&folder.path().join("missing")));
}
