//! The client against a fake language server over in-memory pipes: it answers `initialize`, asks for settings,
//! and publishes a type error for any text that assigns a string to `n`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use draggy_lsp::{Checked, Client, SERVERS, Severity, client::path_uri};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader, DuplexStream};

async fn read(reader: &mut BufReader<DuplexStream>) -> Option<Value> {
    let mut length = 0;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).await.ok()? == 0 {
            return None;
        }
        if line.trim().is_empty() {
            break;
        }
        if let Some(value) = line.trim().strip_prefix("Content-Length: ") {
            length = value.parse().ok()?;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).await.ok()?;
    serde_json::from_slice(&body).ok()
}

async fn write(writer: &mut DuplexStream, message: Value) {
    let body = message.to_string();
    let _ = writer
        .write_all(format!("Content-Length: {}\r\n\r\n{body}", body.len()).as_bytes())
        .await;
}

/// Runs the fake server; it records every method it was sent.
fn fake(
    mut to_client: DuplexStream,
    from_client: DuplexStream,
) -> tokio::task::JoinHandle<Vec<String>> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(from_client);
        let mut seen = Vec::new();
        while let Some(message) = read(&mut reader).await {
            let method = message["method"].as_str().unwrap_or("<answer>").to_owned();
            seen.push(method.clone());
            match method.as_str() {
                "initialize" => {
                    // Ask for settings first, as many servers do; the client must answer it.
                    write(&mut to_client, json!({"jsonrpc": "2.0", "id": 99, "method": "workspace/configuration", "params": {"items": [{}]}})).await;
                    write(&mut to_client, json!({"jsonrpc": "2.0", "id": message["id"], "result": {"capabilities": {}}})).await;
                }
                "textDocument/didOpen" | "textDocument/didChange" => {
                    let uri = message["params"]["textDocument"]["uri"].clone();
                    let text = message["params"]["textDocument"]["text"]
                        .as_str()
                        .or(message["params"]["contentChanges"][0]["text"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    let diagnostics: Vec<Value> = text
                        .lines()
                        .enumerate()
                        .filter(|(_, line)| line.contains("n = \""))
                        .map(|(index, _)| json!({
                            "range": {"start": {"line": index, "character": 0}, "end": {"line": index, "character": 1}},
                            "severity": 1, "code": 2322, "source": "ts",
                            "message": "Type 'string' is not assignable to type 'number'.",
                        }))
                        .collect();
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    write(&mut to_client, json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": diagnostics}})).await;
                }
                "shutdown" => {
                    write(
                        &mut to_client,
                        json!({"jsonrpc": "2.0", "id": message["id"], "result": null}),
                    )
                    .await
                }
                "exit" => break,
                _ => {}
            }
        }
        seen
    })
}

fn project() -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(r"C:\project")
    } else {
        PathBuf::from("/project")
    }
}

#[tokio::test]
async fn an_edit_hears_the_type_error_and_then_that_it_is_gone() {
    let (client_out, server_in) = tokio::io::duplex(1 << 16);
    let (server_out, client_in) = tokio::io::duplex(1 << 16);
    let seen = fake(server_out, server_in);
    let server = SERVERS
        .iter()
        .find(|server| server.id == "typescript-language-server")
        .expect("ts");
    let client = Client::over(server, Box::new(client_out), client_in);
    client.initialize(&project()).await.expect("initialized");

    let file = project().join("src").join("a.ts");
    client
        .sync(&file, "let n: number = 1;\nn = \"two\";\n")
        .await
        .expect("opened");
    let found = client
        .diagnostics(
            std::slice::from_ref(&file),
            Instant::now() + Duration::from_secs(3),
        )
        .await;
    assert!(found.unanswered.is_empty());
    let found = found.diagnostics;
    assert_eq!(found.len(), 1);
    assert_eq!((found[0].line, found[0].severity), (2, Severity::Error));
    assert_eq!(found[0].path, file);

    client
        .sync(&file, "let n: number = 1;\nn = 2;\n")
        .await
        .expect("changed");
    let found = client
        .diagnostics(
            std::slice::from_ref(&file),
            Instant::now() + Duration::from_secs(3),
        )
        .await;
    assert_eq!(found, Checked::default());

    client.stop().await;
    let seen = seen.await.expect("fake ran");
    assert_eq!(
        seen,
        [
            "initialize",
            "<answer>",
            "initialized",
            "textDocument/didOpen",
            "textDocument/didChange",
            "shutdown",
            "exit"
        ]
    );
    assert!(path_uri(Path::new(&file)).starts_with("file:///"));
}

#[tokio::test]
async fn a_server_that_never_publishes_gives_up_at_the_deadline() {
    let (client_out, _server_in) = tokio::io::duplex(1 << 16);
    let (_server_out, client_in) = tokio::io::duplex(1 << 16);
    let client = Client::over(&SERVERS[0], Box::new(client_out), client_in);
    let file = project().join("main.rs");
    client.sync(&file, "fn main() {}").await.expect("opened");
    let started = Instant::now();
    let found = client
        .diagnostics(
            std::slice::from_ref(&file),
            started + Duration::from_millis(300),
        )
        .await;
    assert_eq!(
        found,
        Checked {
            diagnostics: Vec::new(),
            unanswered: vec![file],
        }
    );
    assert!(started.elapsed() < Duration::from_secs(2));
}

#[tokio::test]
async fn an_answer_about_older_text_is_not_given_for_the_new_one() {
    let (client_out, _server_in) = tokio::io::duplex(1 << 16);
    let (mut server_out, client_in) = tokio::io::duplex(1 << 16);
    let client = Client::over(&SERVERS[0], Box::new(client_out), client_in);
    let file = project().join("main.rs");
    client.sync(&file, "fn main() { x }").await.expect("opened");
    let error = json!({
        "range": {"start": {"line": 0, "character": 12}, "end": {"line": 0, "character": 13}},
        "severity": 1, "message": "cannot find value `x`",
    });
    write(&mut server_out, json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": path_uri(&file), "diagnostics": [error]}})).await;
    let soon = || Instant::now() + Duration::from_millis(500);
    let found = client
        .diagnostics(std::slice::from_ref(&file), soon())
        .await;
    assert_eq!((found.diagnostics.len(), found.unanswered.len()), (1, 0));

    client.sync(&file, "fn main() {}").await.expect("changed");
    let found = client
        .diagnostics(std::slice::from_ref(&file), soon())
        .await;
    assert_eq!((found.diagnostics.len(), found.unanswered.len()), (0, 1));
}
