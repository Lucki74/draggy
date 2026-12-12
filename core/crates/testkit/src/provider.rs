//! A scripted OpenAI-compatible provider on 127.0.0.1: each request gets the next reply of the script as a stream.
//! Tests run a real client against it, so no network, no key and no model are needed.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

/// How long a hanging reply keeps the connection open before it gives up, so a test that fails never sticks.
const HANG_LIMIT: Duration = Duration::from_secs(30);

/// One answer of the script.
#[derive(Debug, Clone, PartialEq)]
pub enum Reply {
    /// Streams reasoning, then text, then tool calls, and finishes with `finish`.
    Stream {
        reasoning: Vec<String>,
        text: Vec<String>,
        calls: Vec<(String, Value)>,
        finish: String,
    },
    /// Streams the text and then sends nothing more, holding the connection open.
    Hang(String),
    /// An HTTP error with this status and body.
    Status(u16, String),
    /// One tool call whose arguments come in two chunks, each repeating the name as some servers do.
    NamedTwice(String, Value),
}

impl Reply {
    /// A plain answer, streamed one word at a time.
    pub fn text(answer: &str) -> Self {
        Self::Stream {
            reasoning: Vec::new(),
            text: answer.split_inclusive(' ').map(str::to_owned).collect(),
            calls: Vec::new(),
            finish: "stop".to_owned(),
        }
    }

    /// Reasoning only, cut off by the length limit: a model that spent its budget thinking.
    pub fn only_reasoning(thought: &str) -> Self {
        Self::Stream {
            reasoning: vec![thought.to_owned()],
            text: Vec::new(),
            calls: Vec::new(),
            finish: "length".to_owned(),
        }
    }

    /// One native tool call with these arguments.
    pub fn tool_call(name: &str, arguments: Value) -> Self {
        Self::Stream {
            reasoning: Vec::new(),
            text: Vec::new(),
            calls: vec![(name.to_owned(), arguments)],
            finish: "tool_calls".to_owned(),
        }
    }

    pub fn hang_after(text: &str) -> Self {
        Self::Hang(text.to_owned())
    }

    pub fn status(code: u16, body: &str) -> Self {
        Self::Status(code, body.to_owned())
    }
}

/// The running provider. Its thread serves until the test process exits; dropping this handle does not stop it.
pub struct MockProvider {
    url: String,
    requests: Arc<Mutex<Vec<Value>>>,
    heads: Arc<Mutex<Vec<String>>>,
}

impl MockProvider {
    /// Serves the script in order. A request past its end gets a short answer saying so.
    pub fn start(script: Vec<Reply>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind 127.0.0.1");
        let url = format!(
            "http://127.0.0.1:{}/v1",
            listener.local_addr().expect("local address").port()
        );
        let requests = Arc::new(Mutex::new(Vec::new()));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let script = Arc::new(Mutex::new(VecDeque::from(script)));
        let seen = (Arc::clone(&requests), Arc::clone(&heads));
        std::thread::spawn(move || {
            for socket in listener.incoming().flatten() {
                let seen = (Arc::clone(&seen.0), Arc::clone(&seen.1));
                let script = Arc::clone(&script);
                std::thread::spawn(move || serve(socket, &seen.0, &seen.1, &script));
            }
        });
        Self {
            url,
            requests,
            heads,
        }
    }

    /// The base URL to pass as `--base-url`, ending in `/v1`.
    pub fn url(&self) -> &str {
        &self.url
    }

    /// Every request body received so far, parsed.
    pub fn requests(&self) -> Vec<Value> {
        self.requests
            .lock()
            .map(|seen| seen.clone())
            .unwrap_or_default()
    }

    /// The request line and headers of every request so far, one text each, in the order they came.
    pub fn heads(&self) -> Vec<String> {
        self.heads
            .lock()
            .map(|seen| seen.clone())
            .unwrap_or_default()
    }
}

fn serve(
    socket: TcpStream,
    seen: &Mutex<Vec<Value>>,
    heads: &Mutex<Vec<String>>,
    script: &Mutex<VecDeque<Reply>>,
) {
    let Ok(reader) = socket.try_clone() else {
        return;
    };
    let Some((head, body)) = read_request(&mut BufReader::new(reader)) else {
        return;
    };
    if let Ok(mut heads) = heads.lock() {
        heads.push(head);
    }
    if let Ok(mut seen) = seen.lock() {
        seen.push(serde_json::from_str(&body).unwrap_or(Value::String(body)));
    }
    let reply = script
        .lock()
        .ok()
        .and_then(|mut script| script.pop_front())
        .unwrap_or_else(|| Reply::text("(the script has no more replies)"));
    if let Ok(writer) = socket.try_clone() {
        let _ = respond(writer, &reply);
    }
    // On Windows a child spawned meanwhile can inherit this socket, so a plain close sends no end; its exit then resets.
    let _ = socket.shutdown(Shutdown::Write);
}

/// The head and the body of one request, the body read by its content length.
fn read_request(reader: &mut impl BufRead) -> Option<(String, String)> {
    let mut length = 0usize;
    let mut head = String::new();
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        head.push_str(line);
        head.push('\n');
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().ok()?;
        }
    }
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body).ok()?;
    Some((head, String::from_utf8(body).ok()?))
}

fn respond(mut socket: TcpStream, reply: &Reply) -> std::io::Result<()> {
    let (reasoning, text, calls, finish) = match reply {
        Reply::Status(code, body) => {
            return write!(
                socket,
                "HTTP/1.1 {code} Error\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
        }
        Reply::NamedTwice(name, arguments) => {
            head(&mut socket)?;
            let text = arguments.to_string();
            let (first, rest) = text.split_at(text.len() / 2);
            for piece in [first, rest] {
                let call = json!({
                    "index": 0,
                    "id": "call_0",
                    "type": "function",
                    "function": {"name": name, "arguments": piece},
                });
                event(&mut socket, &json!({"delta": {"tool_calls": [call]}}))?;
            }
            let done =
                json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]});
            return write!(socket, "data: {done}\n\ndata: [DONE]\n\n");
        }
        Reply::Hang(text) => {
            head(&mut socket)?;
            event(&mut socket, &json!({"delta": {"content": text}}))?;
            let started = Instant::now();
            // A comment line each beat finds out when the client has hung up.
            while started.elapsed() < HANG_LIMIT {
                std::thread::sleep(Duration::from_millis(100));
                socket.write_all(b": waiting\n\n")?;
            }
            return Ok(());
        }
        Reply::Stream {
            reasoning,
            text,
            calls,
            finish,
        } => (reasoning, text, calls, finish),
    };
    head(&mut socket)?;
    for piece in reasoning {
        event(&mut socket, &json!({"delta": {"reasoning_content": piece}}))?;
    }
    for piece in text {
        event(&mut socket, &json!({"delta": {"content": piece}}))?;
    }
    for (index, (name, arguments)) in calls.iter().enumerate() {
        let call = json!({
            "index": index,
            "id": format!("call_{index}"),
            "type": "function",
            "function": {"name": name, "arguments": arguments.to_string()},
        });
        event(&mut socket, &json!({"delta": {"tool_calls": [call]}}))?;
    }
    let done = json!({
        "choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
        "usage": {
            "prompt_tokens": 100,
            "completion_tokens": 10 + reasoning.len(),
            "completion_tokens_details": {"reasoning_tokens": reasoning.len()},
        },
    });
    write!(socket, "data: {done}\n\ndata: [DONE]\n\n")
}

/// The headers of a stream whose end is the connection closing.
fn head(socket: &mut TcpStream) -> std::io::Result<()> {
    socket.write_all(
        b"HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\nconnection: close\r\n\r\n",
    )
}

fn event(socket: &mut TcpStream, choice: &Value) -> std::io::Result<()> {
    let mut choice = choice.clone();
    choice["index"] = json!(0);
    let chunk = json!({ "choices": [choice] });
    write!(socket, "data: {chunk}\n\n")?;
    socket.flush()
}
