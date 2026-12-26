use std::collections::{BTreeMap, HashMap, VecDeque};
use std::sync::Mutex;

use draggy_models::download::{Reply, TransportError};

use super::*;

struct Chunks(VecDeque<Vec<u8>>);

impl Body for Chunks {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        Ok(self.0.pop_front())
    }
}

/// Serves fixed bodies by URL. `link` is sent as the Link header of that page.
#[derive(Default)]
struct Fake {
    routes: HashMap<String, (Vec<u8>, Option<String>)>,
    ignore_range: bool,
    ranges: Mutex<Vec<String>>,
}

impl HttpClient for Fake {
    type Body = Chunks;

    async fn get(
        &self,
        url: &str,
        headers: &[(String, String)],
        _stall: Option<Duration>,
    ) -> Result<Reply<Chunks>, TransportError> {
        let Some((bytes, link)) = self.routes.get(url) else {
            return Ok(Reply {
                status: 404,
                headers: BTreeMap::new(),
                body: Chunks(VecDeque::new()),
            });
        };
        let start = headers
            .iter()
            .find(|(name, _)| name == "Range")
            .and_then(|(_, value)| value.strip_prefix("bytes="))
            .and_then(|value| value.strip_suffix('-'))
            .and_then(|value| value.parse::<usize>().ok());
        if let Some(start) = start {
            self.ranges.lock().unwrap().push(format!("{start}"));
        }
        let (status, body) = match start {
            Some(start) if !self.ignore_range => (206, bytes[start.min(bytes.len())..].to_vec()),
            _ => (200, bytes.clone()),
        };
        let mut reply_headers = BTreeMap::new();
        if let Some(link) = link {
            reply_headers.insert("link".to_owned(), link.clone());
        }
        Ok(Reply {
            status,
            headers: reply_headers,
            body: Chunks(VecDeque::from([body])),
        })
    }
}

fn file(path: &str, size: u64) -> RepoFile {
    RepoFile {
        path: path.to_owned(),
        size,
        sha256: None,
    }
}

fn drive(volume: &Path, free: u64, removable: bool) -> Drive {
    Drive {
        volume: volume.to_path_buf(),
        free_bytes: free,
        removable,
    }
}

fn sha(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn sink() -> (ProgressSink, Arc<Mutex<Vec<Value>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let writer = seen.clone();
    (
        Arc::new(move |value| writer.lock().unwrap().push(value)),
        seen,
    )
}

fn request(dest: PathBuf, files: Vec<RepoFile>, progress: ProgressSink) -> Request {
    Request {
        repo: "acme/tiny".to_owned(),
        files,
        dest,
        bandwidth_bps: 0,
        cancel: Arc::new(Cancel::new()),
        diag: None,
        progress,
    }
}

#[test]
fn manifest_reads_files_sizes_and_lfs_hashes_and_drops_folders_and_unsafe_paths() {
    let hash = "a".repeat(64);
    let entries = json!([
        { "type": "directory", "path": "experts" },
        { "type": "file", "path": "config.json", "size": 120 },
        { "type": "file", "path": "experts/0.bin", "size": 134, "lfs": { "oid": hash, "size": 9000 } },
        { "type": "file", "path": "../escape", "size": 1 },
    ]);
    let files = parse_manifest(&entries);
    assert_eq!(
        files,
        vec![
            file("config.json", 120),
            RepoFile {
                path: "experts/0.bin".into(),
                size: 9000,
                sha256: Some(hash)
            },
        ]
    );
    assert_eq!(total_bytes(&files), 9120);
    assert!(parse_manifest(&Value::Null).is_empty());
}

#[tokio::test]
async fn fetch_manifest_follows_next_links_and_refuses_a_bad_repo_id() {
    let mut fake = Fake::default();
    let first = "https://huggingface.co/api/models/acme/tiny/tree/main?recursive=true";
    let second = "https://huggingface.co/page-2";
    fake.routes.insert(
        first.to_owned(),
        (
            json!([{ "type": "file", "path": "a.bin", "size": 1 }])
                .to_string()
                .into_bytes(),
            Some(format!("<{second}>; rel=\"next\"")),
        ),
    );
    fake.routes.insert(
        second.to_owned(),
        (
            json!([{ "type": "file", "path": "b.bin", "size": 2 }])
                .to_string()
                .into_bytes(),
            None,
        ),
    );
    let files = fetch_manifest(&fake, "acme/tiny").await.unwrap();
    assert_eq!(files, vec![file("a.bin", 1), file("b.bin", 2)]);
    assert!(fetch_manifest(&fake, "not a repo").await.is_err());
}

#[test]
fn choosing_a_drive_refuses_usb_and_no_room_and_takes_the_one_with_room() {
    let files = vec![file("m.bin", 1000)];
    let roomy = Path::new("D:\\");
    let small = Path::new("E:\\");
    let usb = Path::new("F:\\");
    let drives = [
        drive(small, 500, false),
        drive(roomy, 5000, false),
        drive(usb, 9999, true),
    ];
    assert_eq!(
        choose_volume(&files, &drives),
        Target::Found {
            volume: roomy.into(),
            need_bytes: 1100,
            resume: false
        }
    );
    assert_eq!(
        choose_volume(&files, &[drive(usb, 9999, true)]),
        Target::Refused {
            reason: "usb-drive",
            need_bytes: None
        }
    );
    assert_eq!(
        choose_volume(&files, &[drive(small, 500, false)]),
        Target::Refused {
            reason: "no-space",
            need_bytes: Some(1100)
        }
    );
}

#[test]
fn a_started_copy_stays_on_its_drive_and_asks_room_for_only_the_rest() {
    let volume = tempfile::tempdir().unwrap();
    let files = vec![file("m.bin", 100)];
    let dir = default_dir(volume.path(), "acme/tiny");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join(PARTIAL_MARKER), "{}").unwrap();
    fs::write(dir.join("m.bin.partial"), vec![0u8; 40]).unwrap();
    let drives = [drive(volume.path(), 100, false)];
    assert_eq!(
        plan_target("acme/tiny", &files, &drives),
        Target::Found {
            volume: volume.path().into(),
            need_bytes: 66,
            resume: true
        }
    );
    let fresh = tempfile::tempdir().unwrap();
    assert_eq!(
        plan_target("acme/tiny", &files, &[drive(fresh.path(), 1000, false)]),
        Target::Found {
            volume: fresh.path().into(),
            need_bytes: 110,
            resume: false
        }
    );
    assert_eq!(
        locate("acme/tiny", [volume.path()].into_iter()),
        Some((dir.clone(), false))
    );
    fs::remove_file(dir.join(PARTIAL_MARKER)).unwrap();
    assert_eq!(
        locate("acme/tiny", [volume.path()].into_iter()),
        Some((dir, true))
    );
}

#[tokio::test]
async fn downloads_every_file_and_clears_the_marker_only_when_all_are_in_place() {
    let dest = tempfile::tempdir().unwrap();
    let mut fake = Fake::default();
    let files = vec![file("a.bin", 5), file("sub/b.bin", 3)];
    fake.routes
        .insert(hf_url("acme/tiny", &files[0]), (b"hello".to_vec(), None));
    fake.routes
        .insert(hf_url("acme/tiny", &files[1]), (b"abc".to_vec(), None));
    let (progress, seen) = sink();
    let out = download_repo(
        Arc::new(fake),
        request(dest.path().join("m"), files, progress),
    )
    .await;
    assert_eq!(out["ok"], json!(true));
    assert_eq!(out["doneBytes"], json!(8));
    assert_eq!(fs::read(dest.path().join("m/sub/b.bin")).unwrap(), b"abc");
    assert!(!dest.path().join("m").join(PARTIAL_MARKER).exists());
    assert!(!seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn resumes_a_partial_file_and_starts_over_when_the_server_ignores_the_range() {
    let dest = tempfile::tempdir().unwrap();
    let files = vec![file("a.bin", 5)];
    let target_dir = dest.path().join("m");
    fs::create_dir_all(&target_dir).unwrap();
    fs::write(target_dir.join("a.bin.partial"), b"he").unwrap();
    let mut fake = Fake::default();
    fake.routes
        .insert(hf_url("acme/tiny", &files[0]), (b"hello".to_vec(), None));
    let (progress, _) = sink();
    let fake = Arc::new(fake);
    let out = download_repo(
        fake.clone(),
        request(target_dir.clone(), files.clone(), progress),
    )
    .await;
    assert_eq!(out["ok"], json!(true));
    assert_eq!(fs::read(target_dir.join("a.bin")).unwrap(), b"hello");
    assert_eq!(fake.ranges.lock().unwrap().as_slice(), ["2"]);

    fs::write(target_dir.join("a.bin.partial"), b"he").unwrap();
    fs::remove_file(target_dir.join("a.bin")).unwrap();
    let mut ignoring = Fake {
        ignore_range: true,
        ..Fake::default()
    };
    ignoring
        .routes
        .insert(hf_url("acme/tiny", &files[0]), (b"hello".to_vec(), None));
    let (progress, _) = sink();
    let out = download_repo(
        Arc::new(ignoring),
        request(target_dir.clone(), files, progress),
    )
    .await;
    assert_eq!(out["ok"], json!(true));
    assert_eq!(fs::read(target_dir.join("a.bin")).unwrap(), b"hello");
}

#[tokio::test]
async fn a_file_that_keeps_failing_its_hash_fails_and_leaves_the_marker() {
    let dest = tempfile::tempdir().unwrap();
    let mut bad = file("a.bin", 5);
    bad.sha256 = Some(sha(b"other"));
    let mut fake = Fake::default();
    fake.routes
        .insert(hf_url("acme/tiny", &bad), (b"hello".to_vec(), None));
    let target_dir = dest.path().join("m");
    let (progress, _) = sink();
    let out = download_repo(
        Arc::new(fake),
        request(target_dir.clone(), vec![bad], progress),
    )
    .await;
    assert_eq!(out["ok"], json!(false));
    assert_eq!(out["error"], json!("Checksum mismatch for a.bin"));
    assert!(target_dir.join(PARTIAL_MARKER).exists());
    assert!(!target_dir.join("a.bin").exists());
}

#[tokio::test]
async fn a_missing_file_fails_the_download() {
    let dest = tempfile::tempdir().unwrap();
    let (progress, _) = sink();
    let out = download_repo(
        Arc::new(Fake::default()),
        request(dest.path().join("m"), vec![file("a.bin", 5)], progress),
    )
    .await;
    assert_eq!(out["ok"], json!(false));
}

#[test]
fn waits_once_a_stream_goes_over_the_cap() {
    let throttle = Throttle::new(1000, 0.0).unwrap();
    assert_eq!(throttle.pause_for(500, 1000.0), 0.0);
    assert_eq!(throttle.pause_for(1500, 1000.0), 1000.0);
    assert!(Throttle::new(0, 0.0).is_none());
}

#[test]
fn keeps_mirror_paths_per_model_across_restarts() {
    let dir = tempfile::tempdir().unwrap();
    let paths = [json!("E:\\m"), json!("E:\\m"), json!("F:\\m")];
    Mirrors::new(dir.path()).set("glm-5.2", &paths).unwrap();
    assert_eq!(
        Mirrors::new(dir.path()).get("glm-5.2"),
        json!(["E:\\m", "F:\\m"])
    );
    Mirrors::new(dir.path()).set("glm-5.2", &[]).unwrap();
    assert_eq!(Mirrors::new(dir.path()).get("glm-5.2"), json!([]));
}

#[test]
fn builds_hugging_face_file_addresses() {
    assert_eq!(
        hf_url("o/m", &file("experts/a b.bin", 0)),
        "https://huggingface.co/o/m/resolve/main/experts/a%20b.bin?download=true"
    );
}
