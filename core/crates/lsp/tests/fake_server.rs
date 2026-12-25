//! The client against a fake language server over in-memory pipes: it answers `initialize`, asks for settings,
//! and publishes a type error for any text that assigns a string to `n`.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use draggy_lsp::{Checked, Client, SERVERS, Server, Severity, client::path_uri};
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

/// How the fake server tells what it found.
#[derive(Clone, Copy, PartialEq)]
enum Tells {
    /// Publishes after every change, as gopls, pyright and clangd do.
    Always,
    /// As rust-analyzer does: publishes only a changed result, answers `textDocument/diagnostic`, with an empty report
    /// until it has loaded the project, and cancels the first request after that.
    WhenPulled,
    /// As typescript-language-server does: publishes nothing for a clean file that stays clean, and passes tsserver's
    /// own requests on.
    WhenAsked,
}

/// The type errors of a text: every line that assigns a string to `n`.
fn errors(text: &str) -> Vec<Value> {
    text.lines()
        .enumerate()
        .filter(|(_, line)| line.contains("n = \""))
        .map(|(index, _)| {
            json!({
                "range": {"start": {"line": index, "character": 0}, "end": {"line": index, "character": 1}},
                "severity": 1, "code": 2322, "source": "ts", "message": MISMATCH,
            })
        })
        .collect()
}

const MISMATCH: &str = "Type 'string' is not assignable to type 'number'.";

fn capabilities(tells: Tells) -> Value {
    match tells {
        Tells::Always => json!({}),
        Tells::WhenPulled => json!({"diagnosticProvider": {"interFileDependencies": true}}),
        Tells::WhenAsked => {
            json!({"executeCommandProvider": {"commands": ["typescript.tsserverRequest"]}})
        }
    }
}

/// Runs the fake server; it records every method it was sent.
fn fake(
    mut to_client: DuplexStream,
    from_client: DuplexStream,
    tells: Tells,
) -> tokio::task::JoinHandle<Vec<String>> {
    tokio::spawn(async move {
        let mut reader = BufReader::new(from_client);
        let mut seen = Vec::new();
        let mut text = String::new();
        let mut last: Option<Vec<Value>> = None;
        let mut pulls = 0;
        while let Some(message) = read(&mut reader).await {
            let method = message["method"].as_str().unwrap_or("<answer>").to_owned();
            seen.push(method.clone());
            let reply =
                |result: Value| json!({"jsonrpc": "2.0", "id": message["id"], "result": result});
            match method.as_str() {
                "initialize" => {
                    // Ask for settings first, as many servers do; the client must answer it.
                    write(&mut to_client, json!({"jsonrpc": "2.0", "id": 99, "method": "workspace/configuration", "params": {"items": [{}]}})).await;
                    write(
                        &mut to_client,
                        reply(json!({"capabilities": capabilities(tells)})),
                    )
                    .await;
                }
                "textDocument/didOpen" | "textDocument/didChange" => {
                    let uri = message["params"]["textDocument"]["uri"].clone();
                    text = message["params"]["textDocument"]["text"]
                        .as_str()
                        .or(message["params"]["contentChanges"][0]["text"].as_str())
                        .unwrap_or_default()
                        .to_owned();
                    let found = errors(&text);
                    let same = last.as_ref() == Some(&found);
                    last = Some(found.clone());
                    if tells == Tells::WhenPulled || (tells == Tells::WhenAsked && same) {
                        continue;
                    }
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    write(&mut to_client, json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {"uri": uri, "diagnostics": found}})).await;
                }
                "textDocument/diagnostic" => {
                    pulls += 1;
                    if pulls == 1 {
                        write(&mut to_client, json!({"jsonrpc": "2.0", "id": message["id"], "error": {"code": -32802, "message": "server cancelled the request"}})).await;
                    } else {
                        write(
                            &mut to_client,
                            reply(json!({"kind": "full", "items": errors(&text)})),
                        )
                        .await;
                    }
                }
                "workspace/executeCommand" => {
                    let asked = &message["params"]["arguments"];
                    assert!(
                        asked[1]["file"]
                            .as_str()
                            .is_some_and(|file| file.starts_with("file://"))
                    );
                    // tsserver counts lines and columns from one.
                    let body: Vec<Value> = if asked[0] == "semanticDiagnosticsSync" {
                        errors(&text)
                            .iter()
                            .map(|found| json!({
                                "start": {"line": found["range"]["start"]["line"].as_u64().unwrap_or(0) + 1, "offset": 1},
                                "text": MISMATCH, "code": 2322, "category": "error",
                            }))
                            .collect()
                    } else {
                        Vec::new()
                    };
                    write(
                        &mut to_client,
                        reply(json!({"type": "response", "success": true, "body": body})),
                    )
                    .await;
                }
                "shutdown" => write(&mut to_client, reply(Value::Null)).await,
                "exit" => break,
                _ => {}
            }
        }
        seen
    })
}

fn server(id: &str) -> &'static Server {
    SERVERS
        .iter()
        .find(|server| server.id == id)
        .expect("a known server")
}

/// What a check of one file finds: how many errors, or None when the server gave no answer.
async fn check(client: &Client, file: &PathBuf, text: &str) -> Option<usize> {
    client.sync(file, text).await.expect("sent");
    let soon = Instant::now() + Duration::from_millis(1500);
    let found = client.diagnostics(std::slice::from_ref(file), soon).await;
    found
        .unanswered
        .is_empty()
        .then_some(found.diagnostics.len())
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
    let seen = fake(server_out, server_in, Tells::Always);
    let client = Client::over(server("gopls"), Box::new(client_out), client_in);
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

/// The three checks a server may answer with silence: an error that stays where it was, a clean file that stays clean,
/// and the same text again.
async fn answers_when_nothing_changed(client: &Client) {
    let file = project().join("src").join("a.ts");
    let broken = "let n: number = 1;\nn = \"two\";\n";
    assert_eq!(check(client, &file, broken).await, Some(1));
    assert_eq!(
        check(client, &file, &format!("{broken}let m = 3;\n")).await,
        Some(1),
        "the error is still there after an edit elsewhere"
    );
    assert_eq!(check(client, &file, "let n = 1;\n").await, Some(0));
    assert_eq!(
        check(client, &file, "let n = 2;\n").await,
        Some(0),
        "a clean file stays clean"
    );
    assert_eq!(
        check(client, &file, "let n = 2;\n").await,
        Some(0),
        "the same text again"
    );
}

#[tokio::test]
async fn a_server_that_is_silent_when_nothing_changed_is_asked() {
    for (id, tells) in [
        ("rust-analyzer", Tells::WhenPulled),
        ("typescript-language-server", Tells::WhenAsked),
    ] {
        let (client_out, server_in) = tokio::io::duplex(1 << 16);
        let (mut server_out, client_in) = tokio::io::duplex(1 << 16);
        if tells == Tells::WhenPulled {
            write(&mut server_out, json!({"jsonrpc": "2.0", "method": "experimental/serverStatus", "params": {"health": "ok", "quiescent": true}})).await;
        }
        let seen = fake(server_out, server_in, tells);
        let client = Client::over(server(id), Box::new(client_out), client_in);
        client.initialize(&project()).await.expect("initialized");
        answers_when_nothing_changed(&client).await;
        client.stop().await;
        let seen = seen.await.expect("fake ran");
        assert_eq!(
            seen.iter()
                .filter(|method| *method == "textDocument/didChange")
                .count(),
            3,
            "the same text is not sent again to {id}"
        );
    }
}

#[tokio::test]
async fn the_same_text_keeps_the_answer_of_a_server_that_only_publishes() {
    let (client_out, server_in) = tokio::io::duplex(1 << 16);
    let (server_out, client_in) = tokio::io::duplex(1 << 16);
    let _seen = fake(server_out, server_in, Tells::Always);
    let client = Client::over(server("gopls"), Box::new(client_out), client_in);
    client.initialize(&project()).await.expect("initialized");
    answers_when_nothing_changed(&client).await;
}

#[tokio::test]
async fn an_empty_report_from_a_server_that_is_still_loading_is_no_answer() {
    let (client_out, server_in) = tokio::io::duplex(1 << 16);
    let (mut server_out, client_in) = tokio::io::duplex(1 << 16);
    let client = Client::over(server("rust-analyzer"), Box::new(client_out), client_in);
    let mut asked = BufReader::new(server_in);
    let root = project();
    let (started, ()) = tokio::join!(client.initialize(&root), async {
        let request = read(&mut asked).await.expect("asked to start");
        write(&mut server_out, json!({"jsonrpc": "2.0", "id": request["id"], "result": {"capabilities": capabilities(Tells::WhenPulled)}})).await;
    });
    started.expect("initialized");

    let file = root.join("main.rs");
    let status = |quiescent: bool, health: &str| json!({"jsonrpc": "2.0", "method": "experimental/serverStatus", "params": {"health": health, "quiescent": quiescent}});
    write(&mut server_out, status(false, "ok")).await;
    assert_eq!(check(&client, &file, "fn main() {}").await, None);
    // It gave up on the project, so an empty report would say nothing about the code.
    write(&mut server_out, status(true, "error")).await;
    assert_eq!(check(&client, &file, "fn main() {}").await, None);

    drop(client);
    let mut sent = Vec::new();
    while let Ok(Some(message)) =
        tokio::time::timeout(Duration::from_millis(200), read(&mut asked)).await
    {
        sent.push(message["method"].as_str().unwrap_or_default().to_owned());
    }
    assert_eq!(
        sent,
        ["initialized", "textDocument/didOpen"],
        "nothing is asked before the project has loaded"
    );
}
