use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

use super::*;

type Chunks = VecDeque<Result<Vec<u8>, TransportError>>;

struct FakeBody {
    chunks: Chunks,
    /// Cancels once the chunks run out, and then never ends.
    cancel_at_end: Option<Cancel>,
}

impl Body for FakeBody {
    async fn next_chunk(&mut self) -> Result<Option<Vec<u8>>, TransportError> {
        match self.chunks.pop_front() {
            Some(chunk) => chunk.map(Some),
            None => match &self.cancel_at_end {
                Some(cancel) => {
                    cancel.cancel();
                    std::future::pending().await
                }
                None => Ok(None),
            },
        }
    }
}

struct Answer {
    status: u16,
    location: Option<&'static str>,
    chunks: Vec<Result<Vec<u8>, TransportError>>,
    cancel_at_end: Option<Cancel>,
}

fn body(chunks: &[&[u8]]) -> Answer {
    Answer {
        status: 200,
        location: None,
        chunks: chunks.iter().map(|chunk| Ok(chunk.to_vec())).collect(),
        cancel_at_end: None,
    }
}

fn redirect(location: &'static str) -> Answer {
    Answer {
        status: 302,
        location: Some(location),
        ..body(&[])
    }
}

/// Gives its answers in order and keeps the addresses it was asked for.
struct FakeHub {
    answers: Mutex<VecDeque<Answer>>,
    asked: Mutex<Vec<String>>,
}

impl FakeHub {
    fn new(answers: Vec<Answer>) -> Self {
        Self {
            answers: Mutex::new(answers.into()),
            asked: Mutex::default(),
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().unwrap().clone()
    }
}

impl HttpClient for FakeHub {
    type Body = FakeBody;

    async fn get(
        &self,
        url: &str,
        _headers: &[(String, String)],
        _stall: Option<Duration>,
    ) -> Result<Reply<FakeBody>, TransportError> {
        self.asked.lock().unwrap().push(url.to_owned());
        let answer = self
            .answers
            .lock()
            .unwrap()
            .pop_front()
            .expect("asked too often");
        Ok(Reply {
            status: answer.status,
            headers: answer
                .location
                .map(|location| ("location".to_owned(), location.to_owned()))
                .into_iter()
                .collect::<BTreeMap<_, _>>(),
            body: FakeBody {
                chunks: answer.chunks.into(),
                cancel_at_end: answer.cancel_at_end,
            },
        })
    }
}

/// A pinned file to borrow the repository of.
const SMALL: &str = "phonon-31m-en/generation_config.json";

/// A pin for `content`, so tests need no model files.
fn pin(path: &'static str, content: &[u8]) -> PinnedFile {
    let mut hasher = Sha256::new();
    hasher.update(content);
    let known = FILES.iter().find(|file| file.path == SMALL).unwrap();
    known.repinned(
        path,
        content.len() as u64,
        Box::leak(hex(hasher).into_boxed_str()),
    )
}

fn pins(files: Vec<PinnedFile>) -> &'static [PinnedFile] {
    Vec::leak(files)
}

struct Run {
    folder: tempfile::TempDir,
    cancel: Cancel,
    progress: Mutex<Vec<Progress>>,
}

impl Run {
    fn new() -> Self {
        Self {
            folder: tempfile::tempdir().expect("temp"),
            cancel: Cancel::new(),
            progress: Mutex::default(),
        }
    }

    async fn fetch(
        &self,
        hub: &FakeHub,
        files: &'static [PinnedFile],
    ) -> Result<(), DownloadError> {
        let on_progress = |progress| self.progress.lock().unwrap().push(progress);
        download_files(hub, files, self.folder.path(), &self.cancel, &on_progress).await
    }

    /// Every file under the folder, with its content.
    fn found(&self) -> Vec<(String, Vec<u8>)> {
        let mut found = Vec::new();
        let mut folders = vec![self.folder.path().to_path_buf()];
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    let name = path.strip_prefix(self.folder.path()).unwrap();
                    found.push((
                        name.to_string_lossy().replace('\\', "/"),
                        fs::read(&path).unwrap(),
                    ));
                }
            }
        }
        found.sort();
        found
    }
}

#[tokio::test]
async fn files_are_fetched_checked_and_named_with_progress_over_all_of_them() {
    let run = Run::new();
    let files = pins(vec![
        pin("a.bin", b"hello world"),
        pin("voices/b.bin", b"x"),
    ]);
    let hub = FakeHub::new(vec![body(&[b"hello ", b"world"]), body(&[b"x"])]);
    run.fetch(&hub, files).await.unwrap();
    assert_eq!(
        run.found(),
        [
            ("a.bin".into(), b"hello world".to_vec()),
            ("voices/b.bin".into(), b"x".to_vec())
        ]
    );
    let progress = run.progress.lock().unwrap();
    assert!(
        progress
            .windows(2)
            .all(|pair| pair[0].loaded <= pair[1].loaded)
    );
    let last = progress.last().unwrap();
    assert_eq!(
        (last.loaded, last.total, last.files_done, last.files_total),
        (12, 12, 2, 2)
    );
    assert_eq!(last.percent, 100.0);
}

#[tokio::test]
async fn a_right_file_is_kept_and_a_wrong_one_of_the_same_size_is_replaced() {
    let run = Run::new();
    let files = pins(vec![pin("right.bin", b"right"), pin("wrong.bin", b"wrong")]);
    fs::write(run.folder.path().join("right.bin"), b"right").unwrap();
    fs::write(run.folder.path().join("wrong.bin"), b"other").unwrap();
    let hub = FakeHub::new(vec![body(&[b"wrong"])]);
    run.fetch(&hub, files).await.unwrap();
    assert_eq!(hub.asked().len(), 1);
    assert_eq!(
        run.found(),
        [
            ("right.bin".into(), b"right".to_vec()),
            ("wrong.bin".into(), b"wrong".to_vec())
        ]
    );
}

#[tokio::test]
async fn a_file_that_is_not_the_pinned_one_leaves_nothing_behind() {
    for sent in [&b"hellO"[..], b"hello and more"] {
        let run = Run::new();
        let hub = FakeHub::new(vec![body(&[sent])]);
        let result = run.fetch(&hub, pins(vec![pin("a.bin", b"hello")])).await;
        assert!(matches!(result, Err(DownloadError::Mismatch("a.bin"))));
        assert!(run.found().is_empty());
        assert_eq!(hub.asked().len(), 1, "a wrong file was asked for again");
    }
}

#[tokio::test]
async fn cancelling_stops_a_waiting_download_and_removes_its_partial_file() {
    let run = Run::new();
    let hub = FakeHub::new(vec![Answer {
        cancel_at_end: Some(run.cancel.clone()),
        ..body(&[b"hel"])
    }]);
    let result = run.fetch(&hub, pins(vec![pin("a.bin", b"hello")])).await;
    assert!(matches!(result, Err(DownloadError::Cancelled)));
    assert!(run.found().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_broken_connection_is_tried_three_times_in_all() {
    let broken = || Answer {
        chunks: vec![
            Ok(b"hel".to_vec()),
            Err(TransportError {
                message: "reset".into(),
                timed_out: false,
            }),
        ],
        ..body(&[])
    };
    let run = Run::new();
    let files = pins(vec![pin("a.bin", b"hello")]);
    let hub = FakeHub::new(vec![broken(), body(&[b"hell"]), body(&[b"hello"])]);
    run.fetch(&hub, files).await.unwrap();
    assert_eq!(run.found(), [("a.bin".into(), b"hello".to_vec())]);

    let run = Run::new();
    let hub = FakeHub::new(vec![broken(), broken(), broken()]);
    let result = run.fetch(&hub, files).await;
    assert!(matches!(result, Err(DownloadError::Network(_))));
    assert_eq!(hub.asked().len(), 3);
}

#[tokio::test]
async fn redirects_stay_on_the_hubs_own_hosts() {
    let files = pins(vec![pin("a.bin", b"hello")]);
    let run = Run::new();
    let hub = FakeHub::new(vec![
        redirect("/api/resolve-cache/a.bin"),
        redirect("https://cas-bridge.xethub.hf.co/a?signed=1"),
        body(&[b"hello"]),
    ]);
    run.fetch(&hub, files).await.unwrap();
    let asked = hub.asked();
    assert!(asked[0].starts_with("https://huggingface.co/gradium/phonon-31m-en/resolve/0a16041"));
    assert_eq!(asked[1], "https://huggingface.co/api/resolve-cache/a.bin");
    assert_eq!(asked[2], "https://cas-bridge.xethub.hf.co/a?signed=1");

    for elsewhere in [
        "https://example.com/a",
        "http://huggingface.co/a",
        "https://evilhf.co/a",
        "https://huggingface.co.example.com/a",
        "https://huggingface.co:8443/a",
    ] {
        let run = Run::new();
        let hub = FakeHub::new(vec![redirect(elsewhere)]);
        let result = run.fetch(&hub, files).await;
        assert!(
            matches!(result, Err(DownloadError::Refused)),
            "{elsewhere} was followed"
        );
        assert_eq!(hub.asked().len(), 1);
    }
}
