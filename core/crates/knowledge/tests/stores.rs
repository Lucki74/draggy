//! Round trips against small in-process fakes of Qdrant, Chroma and an OpenAI-style embeddings endpoint.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use draggy_knowledge::{CloudEmbedder, Point, StoreChoice, VectorStore};
use serde_json::{Value, json};

/// What the fake store kept: chunk id, vector, file id and source id of each point.
type Shared = Arc<Mutex<Option<Vec<(i64, Vec<f64>, i64, i64)>>>>;
/// The same for the fake Chroma, keyed by string id.
type Records = Arc<Mutex<Vec<(String, Vec<f64>, i64, i64)>>>;

type Seen = Arc<Mutex<Vec<(String, String, Value, Option<String>)>>>;

/// Serves `respond(method, path, body)` on a loopback port and records every request with its auth header.
fn serve<F>(respond: F) -> (String, Seen)
where
    F: Fn(&str, &str, &Value) -> (u16, Value) + Send + 'static,
{
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let log = seen.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let mut parts = line.split_whitespace();
            let method = parts.next().unwrap_or_default().to_owned();
            let path = parts.next().unwrap_or_default().to_owned();
            let mut length = 0;
            let mut auth = None;
            loop {
                let mut header = String::new();
                reader.read_line(&mut header).unwrap();
                let header = header.trim_end();
                if header.is_empty() {
                    break;
                }
                let (name, value) = header.split_once(':').unwrap_or((header, ""));
                let name = name.to_ascii_lowercase();
                if name == "content-length" {
                    length = value.trim().parse().unwrap_or(0);
                }
                if name == "authorization" || name == "api-key" {
                    auth = Some(value.trim().to_owned());
                }
            }
            let mut body = vec![0; length];
            reader.read_exact(&mut body).unwrap();
            let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
            let (status, answer) = respond(&method, &path, &body);
            log.lock().unwrap().push((method, path, body, auth));
            let text = answer.to_string();
            let reply = format!(
                "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{text}",
                text.len()
            );
            stream.write_all(reply.as_bytes()).unwrap();
        }
    });
    (address, seen)
}

fn cosine(a: &[f64], b: &[f64]) -> f64 {
    let dot: f64 = a.iter().zip(b).map(|(x, y)| x * y).sum();
    let norm = |v: &[f64]| v.iter().map(|x| x * x).sum::<f64>().sqrt();
    dot / (norm(a) * norm(b))
}

fn numbers(value: &Value) -> Vec<f64> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_f64().unwrap())
        .collect()
}

fn points() -> Vec<Point> {
    vec![
        Point {
            chunk_id: 1,
            file_id: 10,
            source_id: 100,
            vector: vec![1.0, 0.0],
        },
        Point {
            chunk_id: 2,
            file_id: 11,
            source_id: 100,
            vector: vec![0.0, 1.0],
        },
        Point {
            chunk_id: 3,
            file_id: 12,
            source_id: 200,
            vector: vec![0.9, 0.1],
        },
    ]
}

/// A Qdrant that keeps points as (id, vector, file, source).
fn fake_qdrant() -> (String, Seen) {
    let stored: Shared = Arc::default();
    serve(move |method, path, body| {
        let mut stored = stored.lock().unwrap();
        match (method, path) {
            ("GET", "/collections/docs") if stored.is_none() => {
                (404, json!({ "status": "not found" }))
            }
            ("GET", "/collections/docs") => (200, json!({ "result": {} })),
            ("PUT", "/collections/docs") => {
                assert_eq!(body["vectors"]["distance"], "Cosine");
                *stored = Some(Vec::new());
                (200, json!({ "result": true }))
            }
            ("DELETE", "/collections/docs") => {
                *stored = None;
                (200, json!({ "result": true }))
            }
            ("PUT", "/collections/docs/points?wait=true") => {
                let list = stored.as_mut().unwrap();
                for point in body["points"].as_array().unwrap() {
                    let id = point["id"].as_i64().unwrap();
                    list.retain(|entry| entry.0 != id);
                    let payload = &point["payload"];
                    list.push((
                        id,
                        numbers(&point["vector"]),
                        payload["file_id"].as_i64().unwrap(),
                        payload["source_id"].as_i64().unwrap(),
                    ));
                }
                (200, json!({ "result": { "status": "completed" } }))
            }
            ("POST", "/collections/docs/points/delete?wait=true") => {
                let file = body["filter"]["must"][0]["match"]["value"]
                    .as_i64()
                    .unwrap();
                stored.as_mut().unwrap().retain(|entry| entry.2 != file);
                (200, json!({ "result": {} }))
            }
            ("POST", "/collections/docs/points/search") => {
                let Some(list) = stored.as_ref() else {
                    return (404, json!({}));
                };
                let query = numbers(&body["vector"]);
                let sources: Vec<i64> = body["filter"]["must"][0]["match"]["any"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_i64)
                    .collect();
                let mut hits: Vec<(i64, f64)> = list
                    .iter()
                    .filter(|entry| sources.contains(&entry.3))
                    .map(|entry| (entry.0, cosine(&query, &entry.1)))
                    .collect();
                hits.sort_by(|a, b| b.1.total_cmp(&a.1));
                hits.truncate(body["limit"].as_u64().unwrap() as usize);
                let result: Vec<Value> = hits
                    .iter()
                    .map(|(id, score)| json!({ "id": id, "score": score }))
                    .collect();
                (200, json!({ "result": result }))
            }
            _ => (404, json!({ "error": format!("{method} {path}") })),
        }
    })
}

#[tokio::test]
async fn qdrant_ingests_searches_and_drops_a_file() {
    let (address, seen) = fake_qdrant();
    let choice = StoreChoice::Qdrant {
        url: address,
        collection: "docs".into(),
    };
    let store = VectorStore::from_choice(&choice, Some("secret".into()))
        .unwrap()
        .unwrap();
    store.upsert(&points()).await.unwrap();

    let hits = store.search(&[1.0, 0.0], 5, &[100]).await.unwrap();
    assert_eq!(
        hits.iter().map(|hit| hit.0).collect::<Vec<_>>(),
        vec![1, 2],
        "source 200 stays out"
    );
    assert!(hits[0].1 > 0.99);

    store.delete_file(10).await.unwrap();
    let hits = store.search(&[1.0, 0.0], 5, &[100, 200]).await.unwrap();
    assert_eq!(hits.iter().map(|hit| hit.0).collect::<Vec<_>>(), vec![3, 2]);

    store.reset().await.unwrap();
    assert!(
        store
            .search(&[1.0, 0.0], 5, &[100])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|request| request.3.as_deref() == Some("secret"))
    );
}

#[tokio::test]
async fn chroma_ingests_and_searches_by_source() {
    let stored: Records = Arc::default();
    let root = "/api/v2/tenants/default_tenant/databases/default_database/collections";
    let (address, seen) = serve(move |method, path, body| {
        let mut stored = stored.lock().unwrap();
        if method == "POST" && path == root {
            assert_eq!(body["name"], "notes");
            assert_eq!(body["get_or_create"], true);
            return (200, json!({ "id": "c-1", "name": "notes" }));
        }
        match path.strip_prefix(&format!("{root}/c-1/")) {
            Some("upsert") => {
                let ids = body["ids"].as_array().unwrap();
                for (index, id) in ids.iter().enumerate() {
                    let meta = &body["metadatas"][index];
                    stored.push((
                        id.as_str().unwrap().to_owned(),
                        numbers(&body["embeddings"][index]),
                        meta["file_id"].as_i64().unwrap(),
                        meta["source_id"].as_i64().unwrap(),
                    ));
                }
                (200, json!({}))
            }
            Some("query") => {
                let query = numbers(&body["query_embeddings"][0]);
                let sources: Vec<i64> = body["where"]["source_id"]["$in"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .filter_map(Value::as_i64)
                    .collect();
                let mut hits: Vec<(String, f64)> = stored
                    .iter()
                    .filter(|entry| sources.contains(&entry.3))
                    .map(|entry| (entry.0.clone(), 1.0 - cosine(&query, &entry.1)))
                    .collect();
                hits.sort_by(|a, b| a.1.total_cmp(&b.1));
                let ids: Vec<&String> = hits.iter().map(|hit| &hit.0).collect();
                let distances: Vec<f64> = hits.iter().map(|hit| hit.1).collect();
                (200, json!({ "ids": [ids], "distances": [distances] }))
            }
            Some("delete") => {
                let file = body["where"]["file_id"].as_i64().unwrap();
                stored.retain(|entry| entry.2 != file);
                (200, json!({}))
            }
            _ => (404, json!({})),
        }
    });
    let choice = StoreChoice::Chroma {
        url: address,
        collection: "notes".into(),
    };
    let store = VectorStore::from_choice(&choice, Some("tok".into()))
        .unwrap()
        .unwrap();
    store.upsert(&points()).await.unwrap();
    let hits = store.search(&[0.0, 1.0], 5, &[100]).await.unwrap();
    assert_eq!(hits[0].0, 2);
    assert_eq!(hits.len(), 2);
    store.delete_file(11).await.unwrap();
    let hits = store.search(&[0.0, 1.0], 5, &[100]).await.unwrap();
    assert_eq!(hits.iter().map(|hit| hit.0).collect::<Vec<_>>(), vec![1]);
    assert!(
        seen.lock()
            .unwrap()
            .iter()
            .all(|request| request.3.as_deref() == Some("Bearer tok"))
    );
}

#[tokio::test]
async fn the_cloud_embedder_batches_and_keeps_order() {
    let (address, seen) = serve(|method, path, body| {
        assert_eq!((method, path), ("POST", "/v1/embeddings"));
        assert_eq!(body["model"], "embed-small");
        let data: Vec<Value> = body["input"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .rev()
            .map(|(index, text)| json!({ "index": index, "embedding": [text.as_str().unwrap().len() as f64, 1.0] }))
            .collect();
        (200, json!({ "data": data }))
    });
    let embedder =
        CloudEmbedder::new(&format!("{address}/v1"), "embed-small", Some("k".into())).unwrap();
    let texts: Vec<String> = (0..70).map(|n| "x".repeat(n)).collect();
    let vectors = embedder.embed(&texts).await.unwrap();
    assert_eq!(vectors.len(), 70);
    assert_eq!(vectors[69], vec![69.0, 1.0]);
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 2, "70 texts go in two batches");
    assert_eq!(seen[0].3.as_deref(), Some("Bearer k"));
}

#[tokio::test]
async fn an_error_answer_reaches_the_caller() {
    let (address, _) = serve(|_, _, _| (401, json!({ "error": "bad key" })));
    let embedder = CloudEmbedder::new(&address, "m", None).unwrap();
    let error = embedder.embed(&["a".into()]).await.unwrap_err();
    assert!(error.contains("401"), "{error}");
}

#[test]
fn a_store_on_the_local_network_is_refused() {
    let choice = StoreChoice::Qdrant {
        url: "http://192.168.1.50:6333".into(),
        collection: "docs".into(),
    };
    assert!(VectorStore::from_choice(&choice, None).is_err());
    let loopback = StoreChoice::Chroma {
        url: "http://[::1]:8000".into(),
        collection: "docs".into(),
    };
    assert!(VectorStore::from_choice(&loopback, None).unwrap().is_some());
    assert!(
        VectorStore::from_choice(&StoreChoice::Embedded, None)
            .unwrap()
            .is_none()
    );
}

const EMPTY_ANSWER: &str = "HTTP/1.1 200 OK\r\ncontent-length: 0\r\n\r\n";

/// Reads one request, or returns false once the client has closed the connection.
fn read_request(reader: &mut BufReader<TcpStream>) -> bool {
    let mut length = 0;
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header).unwrap_or(0) == 0 {
            return false;
        }
        let header = header.trim_end().to_ascii_lowercase();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.strip_prefix("content-length:") {
            length = value.trim().parse().unwrap();
        }
    }
    reader.read_exact(&mut vec![0; length]).is_ok()
}

/// Keeps connections alive and counts them. Each one closes unannounced after `answers_per_connection` answers.
fn serve_keep_alive(answer: String, answers_per_connection: usize) -> (String, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}", listener.local_addr().unwrap());
    let connections: Arc<AtomicUsize> = Arc::default();
    let opened = connections.clone();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            opened.fetch_add(1, Ordering::SeqCst);
            let answer = answer.clone();
            thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                for _ in 0..answers_per_connection {
                    if !read_request(&mut reader) || stream.write_all(answer.as_bytes()).is_err() {
                        return;
                    }
                }
            });
        }
    });
    (address, connections)
}

fn qdrant_at(address: &str) -> VectorStore {
    let choice = StoreChoice::Qdrant {
        url: address.to_owned(),
        collection: "docs".into(),
    };
    VectorStore::from_choice(&choice, None).unwrap().unwrap()
}

#[tokio::test]
async fn store_requests_reuse_connections() {
    let (address, connections) = serve_keep_alive(EMPTY_ANSWER.into(), usize::MAX);
    for _ in 0..40 {
        qdrant_at(&address).reset().await.unwrap();
    }
    let opened = connections.load(Ordering::SeqCst);
    assert!(opened <= 10, "40 requests opened {opened} connections");
}

#[tokio::test]
async fn embedder_requests_reuse_connections() {
    let body = json!({ "data": [{ "index": 0, "embedding": [1.0] }] }).to_string();
    let answer = format!(
        "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}",
        body.len()
    );
    let (address, connections) = serve_keep_alive(answer, usize::MAX);
    for _ in 0..40 {
        let embedder = CloudEmbedder::new(&address, "m", None).unwrap();
        assert_eq!(embedder.embed(&["a".into()]).await.unwrap(), [[1.0]]);
    }
    let opened = connections.load(Ordering::SeqCst);
    assert!(opened <= 10, "40 requests opened {opened} connections");
}

#[tokio::test(flavor = "multi_thread")]
async fn concurrent_requests_share_the_pool() {
    let (address, connections) = serve_keep_alive(EMPTY_ANSWER.into(), usize::MAX);
    let store = Arc::new(qdrant_at(&address));
    let workers: Vec<_> = (0..10)
        .map(|_| {
            let store = store.clone();
            tokio::spawn(async move {
                for _ in 0..20 {
                    store.reset().await.unwrap();
                }
            })
        })
        .collect();
    for worker in workers {
        worker.await.unwrap();
    }
    let opened = connections.load(Ordering::SeqCst);
    assert!(opened <= 100, "200 requests opened {opened} connections");
}

#[tokio::test]
async fn a_connection_the_server_dropped_is_replaced() {
    let (address, connections) = serve_keep_alive(EMPTY_ANSWER.into(), 1);
    let store = qdrant_at(&address);
    for _ in 0..5 {
        store.reset().await.unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(connections.load(Ordering::SeqCst) >= 5);
}

#[test]
fn a_later_runtime_can_use_the_shared_client() {
    let (address, _) = serve_keep_alive(EMPTY_ANSWER.into(), usize::MAX);
    let store = qdrant_at(&address);
    for _ in 0..3 {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(store.reset())
            .unwrap();
    }
}

#[test]
fn a_store_on_this_computer_is_reached_without_the_proxy() {
    // Nobody listens on port 1, so a request to this proxy fails.
    let output = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args(["--exact", "a_later_runtime_can_use_the_shared_client"])
        .env("HTTP_PROXY", "http://127.0.0.1:1")
        .env("http_proxy", "http://127.0.0.1:1")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .expect("the child runs");
    let said = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && said.contains("1 passed"),
        "{said}"
    );
}

#[tokio::test]
async fn a_redirect_is_not_followed() {
    let (target, reached) = serve_keep_alive(EMPTY_ANSWER.into(), usize::MAX);
    let answer = format!(
        "HTTP/1.1 307 Temporary Redirect\r\nlocation: {target}/\r\ncontent-length: 0\r\n\r\n"
    );
    let (address, _) = serve_keep_alive(answer, usize::MAX);
    let error = qdrant_at(&address).reset().await.unwrap_err();
    assert!(error.contains("307"), "{error}");
    let embedder = CloudEmbedder::new(&address, "m", None).unwrap();
    let error = embedder.embed(&["a".into()]).await.unwrap_err();
    assert!(error.contains("307"), "{error}");
    assert_eq!(reached.load(Ordering::SeqCst), 0);
}
