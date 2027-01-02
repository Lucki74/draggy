use std::time::Instant;

use draggy_agent::agent_loop::{DraggyRef, PromptProgress};
use draggy_agent::tool_channel::ToolDefinition;

use super::*;
use crate::agent::tests::{Answer, Gateway, frame, no_port, text_delta};

fn client(gateway: &Gateway) -> GatewayModelClient {
    GatewayModelClient {
        serve: gateway.serve(),
        port: no_port(),
        cancel: CancelSignal::new(),
        sampling: Map::new(),
        errors: ErrorText::default(),
    }
}

fn request(model: &str, messages: Vec<WireMessage>) -> ChatRequest {
    ChatRequest {
        model: model.to_owned(),
        num_ctx: 8192,
        messages,
        tools: None,
        think: None,
        thinking_level: None,
        thinking_budget: None,
        grammar: None,
    }
}

#[test]
fn a_request_is_shaped_as_the_renderer_sends_it() {
    let messages = vec![
        WireMessage {
            images: vec!["iVBORw0".to_owned()],
            draggy_ref: Some(DraggyRef {
                id: "u1".to_owned(),
                hash: "h".to_owned(),
            }),
            ..WireMessage::text("user", "Look")
        },
        WireMessage {
            thinking: Some("hmm".to_owned()),
            tool_calls: vec![ToolCall {
                id: Some("c1".to_owned()),
                name: "read_file".to_owned(),
                arguments: json!({"path": "a"}),
            }],
            ..WireMessage::text("assistant", "")
        },
        WireMessage {
            tool_call_id: Some("c1".to_owned()),
            tool_name: Some("read_file".to_owned()),
            ..WireMessage::text("tool", "contents")
        },
        WireMessage::text("assistant", "  "),
    ];
    let mut local = request("gguf:qwen.gguf", messages);
    local.think = Some(true);
    local.grammar = Some("root ::= x".to_owned());
    local.tools = Some(Vec::<ToolDefinition>::new());
    let sampling = Map::from_iter([("temperature".to_owned(), json!(0.2))]);
    let body = chat_body(&local, &sampling);
    assert_eq!(
        body,
        json!({
            "model": "qwen.gguf",
            "stream": true,
            "stream_options": {"include_usage": true},
            "options": {"num_ctx": 8192, "num_predict": -1},
            "temperature": 0.2,
            "messages": [
                {"role": "user", "content": [
                    {"type": "text", "text": "Look"},
                    {"type": "image_url", "image_url": {"url": "data:image/png;base64,iVBORw0"}}],
                 "draggy_ref": {"id": "u1", "hash": "h"}},
                {"role": "assistant", "content": "", "thinking": "hmm",
                 "tool_calls": [{"type": "function", "id": "c1",
                    "function": {"name": "read_file", "arguments": {"path": "a"}}}],
                 "reasoning_content": "hmm"},
                {"role": "tool", "content": "contents", "tool_call_id": "c1", "tool_name": "read_file"},
                {"role": "assistant", "content": " "},
            ],
            "cache_prompt": true,
            "return_progress": true,
            "think": true,
            "chat_template_kwargs": {"enable_thinking": true},
            "tools": [],
            "parallel_tool_calls": true,
            "grammar": "root ::= x",
        })
    );
    let mut remote = request("@openai/gpt", Vec::new());
    remote.think = Some(false);
    remote.thinking_level = Some("low".to_owned());
    let body = chat_body(&remote, &Map::new());
    assert_eq!(body["model"], "@openai/gpt");
    assert_eq!(body["thinking_level"], "low");
    assert!(body.get("cache_prompt").is_none() && body.get("tools").is_none());
    assert!(body.get("return_progress").is_none());
}

#[test]
fn the_engines_prompt_progress_is_a_chunk_of_its_own() {
    let recorded = frame(&json!({
        "choices": [{"finish_reason": null, "index": 0, "delta": {"role": "assistant", "content": null}}],
        "prompt_progress": {"total": 5944, "cache": 4440, "processed": 4952, "time_ms": 3735},
    }));
    let chunks = SseDecoder::default().push(&recorded);
    assert_eq!(
        chunks,
        [ModelChunk {
            prompt_progress: Some(PromptProgress {
                total: 5944,
                cache: 4440,
                processed: 4952,
                time_ms: 3735,
            }),
            ..ModelChunk::default()
        }]
    );
}

#[test]
fn events_split_anywhere_read_the_same() {
    let stream = [
            frame(&json!({"choices": [{"index": 0, "delta": {"reasoning_content": "Let me "}}]})),
            frame(&json!({"choices": [{"index": 0, "delta": {"reasoning": "think."}}]})),
            text_delta("Hé"),
            frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                {"index": 0, "id": "c1", "function": {"name": "read_file", "arguments": "{\"pa"}}]}}]})),
            frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [
                {"index": 0, "function": {"arguments": "th\": \"x\"}"}}]}}]})),
            frame(&json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}],
                "timings": {"prompt_n": 10, "prompt_ms": 5.0, "predicted_n": 4, "predicted_ms": 20.0}})),
            "data: [DONE]\n\n".to_owned(),
        ]
        .concat()
        .replace("\n\n", "\r\n\r\n");
    // Five characters at a time splits frames, lines and the CR LF pairs between them.
    let characters: Vec<char> = stream.chars().collect();
    let pieces: Vec<String> = characters
        .chunks(5)
        .map(|piece| piece.iter().collect())
        .collect();
    let mut chunks = Vec::new();
    let mut decoder = SseDecoder::default();
    for piece in &pieces {
        chunks.extend(decoder.push(piece));
    }
    chunks.extend(decoder.close());
    let thinking: String = chunks.iter().map(|chunk| chunk.thinking.as_str()).collect();
    let content: String = chunks.iter().map(|chunk| chunk.content.as_str()).collect();
    assert_eq!(
        (thinking.as_str(), content.as_str()),
        ("Let me think.", "Hé")
    );
    let calls: Vec<&ToolCall> = chunks.iter().flat_map(|chunk| &chunk.tool_calls).collect();
    assert_eq!(
        calls,
        [&ToolCall {
            id: Some("c1".to_owned()),
            name: "read_file".to_owned(),
            arguments: json!({"path": "x"}),
        }]
    );
    let streaming = chunks
        .iter()
        .filter_map(|chunk| chunk.streaming_calls.as_ref())
        .next_back()
        .expect("partial calls");
    assert_eq!(streaming[0].args_string, "{\"path\": \"x\"}");
    let done: Vec<&FinalCounts> = chunks
        .iter()
        .filter_map(|chunk| chunk.done.as_ref())
        .collect();
    assert_eq!(
        done.len(),
        1,
        "one finish, and [DONE] adds none after the metrics"
    );
    assert_eq!(done[0].done_reason.as_deref(), Some("tool_calls"));
    assert_eq!((done[0].prompt_eval_count, done[0].eval_count), (10.0, 4.0));
    assert_eq!(done[0].total_duration_ns, 25.0e6);
}

#[test]
fn gateway_events_carry_retries_state_and_failures() {
    let words = [
        ("providerRateLimited", "{provider} is limiting requests."),
        ("providerFallbackName", "The provider"),
        ("engineUnknownProblem", "The engine reported: {text}"),
        ("engineErrorLink", "More"),
    ];
    let mut decoder = SseDecoder {
        errors: ErrorText {
            text: AppText(Arc::new(
                words
                    .iter()
                    .map(|(key, said)| ((*key).to_owned(), (*said).to_owned()))
                    .collect(),
            )),
            page: "https://docs.draggy.org/fr/error".to_owned(),
        },
        ..SseDecoder::default()
    };
    let chunks = decoder.push(
        &[
            frame(&json!({"draggy_retry": {"attempt": 1, "of": 3, "retryAfterMs": 2000}})),
            frame(&json!({"provider_state": {"instanceId": "openai", "state": {"id": "r1"}}})),
            frame(&json!({"error": {"kind": "provider-rate-limited", "message": "Slow down"}})),
            frame(&json!({"error": "plain words"})),
        ]
        .concat(),
    );
    assert_eq!(
        chunks[0].retry,
        Some(Retry {
            attempt: 1,
            of: 3,
            retry_after_ms: 2000.0
        })
    );
    assert_eq!(
        chunks[1].provider_state,
        Some(ProviderState {
            instance_id: "openai".to_owned(),
            state: json!({"id": "r1"})
        })
    );
    // As the window's loop tells them: the user's words and the docs' entry, in the user's language.
    assert_eq!(
        chunks[2].error.as_deref(),
        Some(
            "The provider is limiting requests. [More](https://docs.draggy.org/fr/error#provider-rate-limited)"
        )
    );
    assert_eq!(
        chunks[3].error.as_deref(),
        Some(
            "The engine reported: plain words [More](https://docs.draggy.org/fr/error#unknown-engine-error)"
        )
    );
}

#[test]
fn a_stream_that_closes_without_finishing_lost_its_engine() {
    let gateway = Gateway::new(vec![Answer::Stream(vec![text_delta("Half")])]);
    let chunks: Vec<_> = client(&gateway)
        .stream(request("gguf:m.gguf", Vec::new()))
        .expect("stream")
        .collect();
    assert_eq!(
        chunks[0].as_ref().map(|chunk| chunk.content.as_str()),
        Ok("Half")
    );
    assert_eq!(chunks[1], Err(TurnError::Model(UNREACHABLE.to_owned())));
}

#[test]
fn a_refusal_reads_as_an_overflow_a_refused_grammar_or_a_failure() {
    let overflow = json!({"error": {"code": 400, "message": "the request exceeds the available context size, try increasing it",
            "type": "exceed_context_size_error", "n_prompt_tokens": 9000, "n_ctx": 8192}})
        .to_string();
    let gateway = Gateway::new(vec![
        Answer::Refuse(400, overflow),
        Answer::Refuse(
            400,
            json!({"error": {"message": "failed to parse grammar"}}).to_string(),
        ),
        Answer::Refuse(
            400,
            json!({"error": {"message": "bad request"}}).to_string(),
        ),
    ]);
    let mut model = client(&gateway);
    let mut with_grammar = request("gguf:m.gguf", Vec::new());
    with_grammar.grammar = Some("root ::= x".to_owned());
    let Err(TurnError::ContextOverflow {
        prompt_tokens,
        memory,
        message,
    }) = model.stream(with_grammar.clone())
    else {
        panic!("an overflow");
    };
    assert_eq!((prompt_tokens, memory), (Some(9000), false));
    assert!(message.contains("context size"), "{message}");
    assert!(matches!(
        model.stream(with_grammar),
        Err(TurnError::GrammarRefused(message)) if message == "failed to parse grammar (HTTP 400)"
    ));
    assert!(matches!(
        model.stream(request("gguf:m.gguf", Vec::new())),
        Err(TurnError::Model(message)) if message == "bad request (HTTP 400)"
    ));
}

#[test]
fn a_repair_asks_for_the_schema_without_streaming() {
    let answer =
        json!({"choices": [{"message": {"content": "{\"name\": \"read_file\"}"}}]}).to_string();
    let gateway = Gateway::new(vec![Answer::Stream(vec![answer])]);
    let repaired = client(&gateway).repair(RepairRequest {
        model: "gguf:m.gguf".to_owned(),
        schema: json!({"type": "object"}),
        messages: vec![WireMessage::text("user", "fix it")],
    });
    assert_eq!(repaired.as_deref(), Some("{\"name\": \"read_file\"}"));
    let sent = &gateway.bodies()[0];
    assert_eq!(sent["stream"], false);
    assert_eq!(sent["response_format"]["json_schema"]["name"], "tool_call");
    assert_eq!(
        sent["chat_template_kwargs"],
        json!({"enable_thinking": false})
    );
    assert_eq!(sent["thinking_budget_tokens"], 0);
    assert_eq!(
        sent["messages"],
        json!([{"role": "user", "content": "fix it"}])
    );
    let broken = Gateway::new(vec![Answer::Refuse(500, String::new())]);
    assert_eq!(
        client(&broken).repair(RepairRequest {
            model: "gguf:m.gguf".to_owned(),
            schema: json!({}),
            messages: Vec::new(),
        }),
        None
    );
}

#[test]
fn stopping_mid_stream_ends_the_read_and_the_request() {
    let gateway = Gateway::new(vec![Answer::Hang(vec![text_delta("Hel")])]);
    let mut model = client(&gateway);
    let cancel = model.cancel.clone();
    let mut chunks = model.stream(request("@p/m", Vec::new())).expect("stream");
    assert_eq!(
        chunks.next().map(|chunk| chunk.map(|chunk| chunk.content)),
        Some(Ok("Hel".to_owned()))
    );
    let stopped = Instant::now();
    let stopper = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(20));
        cancel.abort();
    });
    assert!(chunks.next().is_none());
    assert!(
        stopped.elapsed() < Duration::from_secs(2),
        "{:?}",
        stopped.elapsed()
    );
    drop(chunks);
    stopper.join().expect("stopper");
    let waited = Instant::now();
    while gateway
        .left
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .is_none()
    {
        assert!(
            waited.elapsed() < Duration::from_secs(2),
            "the gateway never saw the reader go"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn utf8_character_split_across_chunks_decodes_cleanly() {
    let sse = format!("{}{}", text_delta("café 🚀"), "data: [DONE]\n\n");
    let raw = sse.as_bytes();
    let accent = raw
        .windows(2)
        .position(|pair| pair == "é".as_bytes())
        .expect("accent byte");
    let rocket = raw
        .windows(4)
        .position(|quad| quad == "🚀".as_bytes())
        .expect("rocket byte");
    let (sender, receiver) = std::sync::mpsc::sync_channel(8);
    sender
        .send(Frame::Bytes(raw[..accent + 1].to_vec()))
        .expect("part 1");
    sender
        .send(Frame::Bytes(raw[accent + 1..rocket + 2].to_vec()))
        .expect("part 2");
    sender
        .send(Frame::Bytes(raw[rocket + 2..].to_vec()))
        .expect("part 3");
    sender.send(Frame::End(Ok(()))).expect("end");
    let chunks = Chunks {
        reply: Reply::new(receiver, Arc::new(AtomicBool::new(false))),
        utf8: Utf8Stream::default(),
        decoder: SseDecoder::default(),
        ready: VecDeque::new(),
        finished: false,
        cancel: CancelSignal::new(),
    };
    let text: String = chunks
        .map(|chunk| chunk.expect("ok chunk").content)
        .collect();
    assert_eq!(text, "café 🚀");
}
