//! OpenAI-compatible chat completions, for cloud providers and local servers alike. The body is built from a
//! whitelist: Draggy's own fields never leave, and only its function tools are sent.

use std::borrow::Cow;
use std::collections::{BTreeMap, VecDeque};

use serde_json::{Map, Value, json};

use super::common::{
    Connection, Decoder, Flow, ListedModel, Stream, arguments_text, content_value, count, cut_off,
    effort_named, either, function_tools, hosted, level_of, non_empty, output_limit, quirk,
    refusal, response_arguments_text, stream_piece, text_of, text_or_empty, think_of,
};
use super::thinking_back::{self, Arrival};
use crate::catalog::tools_stop_thinking;
use crate::errors::from_response_value;
use crate::http::{HttpRequest, Method};
use crate::js::{json_text, to_string, truthy};
use crate::routing;
use crate::types::{
    ChatMessage, ChatRequest, CompletedToolCall, Completion, FinishReason, ProviderError,
    StreamEvent, Usage,
};
use crate::usage::from_openai;

/// In bytes. No Claude model caches a prompt under 512 tokens, and a token is seldom under two bytes.
const SHORTEST_CACHED: usize = 1024;

/// The request for one chat turn of the given model.
pub fn build_request(req: &ChatRequest, conn: &Connection, model_id: &str) -> HttpRequest {
    let model = model_id.strip_suffix(":online").unwrap_or(model_id);
    let routed = conn.routing.as_ref().map(|rules| rules.apply(model));
    let mut payload = Map::new();
    payload.insert(
        "model".to_owned(),
        json!(routed.as_ref().map_or(model, |routed| &routed.model)),
    );
    payload.insert(
        "messages".to_owned(),
        Value::Array(to_messages(
            &messages_for(req, conn, model_id),
            conn,
            model_id,
        )),
    );
    payload.insert("stream".to_owned(), json!(req.stream));
    if req.stream {
        payload.insert(
            "stream_options".to_owned(),
            json!({ "include_usage": true }),
        );
    }

    let tools: Vec<Value> = function_tools(&req.tools)
        .into_iter()
        .map(|function| {
            json!({
                "type": "function",
                "function": {
                    "name": function.name.clone().unwrap_or_default(),
                    "description": function.description.clone().unwrap_or_default(),
                    "parameters": function.parameters.clone().unwrap_or_else(|| json!({ "type": "object", "properties": {} })),
                },
            })
        })
        .collect();
    let no_thinking = !tools.is_empty() && tools_stop_thinking(conn.entry.as_ref(), model);
    if !tools.is_empty() {
        payload.insert("tools".to_owned(), Value::Array(tools));
    }

    let limit = output_limit(req);
    if limit > 0 {
        let field = quirk(conn, "maxTokensField")
            .and_then(Value::as_str)
            .filter(|name| !name.is_empty())
            .unwrap_or("max_tokens");
        payload.insert(field.to_owned(), json!(limit));
    }
    if let Some(temperature) = req.temperature {
        payload.insert("temperature".to_owned(), json!(temperature));
    }
    if let Some(top_p) = req.top_p {
        payload.insert("top_p".to_owned(), json!(top_p));
    }

    let think = think_of(req);
    let level = req.thinking_level.as_deref();
    // The engines and servers behind these entries all read this field alone. Some refuse it next to a template switch.
    let takes_level = !["reasoningEffort", "reasoningObject", "enableThinking"]
        .iter()
        .any(|name| truthy(quirk(conn, name)));
    // Kimi and GLM have a field of their own for Off. Their models that always think refuse it.
    let has_off_field = truthy(quirk(conn, "thinkingType"));
    if level == Some("off") && has_off_field {
        payload.insert("thinking".to_owned(), json!({ "type": "disabled" }));
    } else if let Some(level) = level.filter(|_| takes_level) {
        payload.insert("reasoning_effort".to_owned(), json!(plain_level(level)));
    }
    // Many of these models take "none"; the others refuse it and name the levels they have. A call of Draggy's
    // own asks for "low", which they all take.
    if no_thinking {
        // Chat Completions takes this model's tools with no other level, and most default to medium.
        payload.insert("reasoning_effort".to_owned(), json!("none"));
    } else if truthy(quirk(conn, "reasoningEffort"))
        && let Some(on) = think
    {
        payload.insert(
            "reasoning_effort".to_owned(),
            json!(match level {
                Some("off") => "none",
                // Few of these models have Max, so it is sent only to one that has named it.
                Some("max") if req.levels_named.iter().any(|level| level == "max") => "max",
                _ if on => level_of(req),
                _ => "low",
            }),
        );
    }
    // OpenRouter takes one reasoning object for every vendor; a call of Draggy's own asks for the least and hides it.
    if truthy(quirk(conn, "reasoningObject"))
        && let Some(on) = think
    {
        payload.insert(
            "reasoning".to_owned(),
            match level {
                Some(level) => json!({ "effort": plain_level(level) }),
                None if on => json!({ "effort": level_of(req) }),
                None => json!({ "effort": "low", "exclude": true }),
            },
        );
    }
    if truthy(quirk(conn, "enableThinking"))
        && let Some(on) = think
    {
        payload.insert("enable_thinking".to_owned(), json!(on));
        if let Some(level) = level.filter(|_| on) {
            payload.insert("reasoning_effort".to_owned(), json!(level));
        }
    }
    if truthy(quirk(conn, "templateKwargs")) {
        // Off goes both ways, since an older server reads only the switch. vLLM derives the switch from the level.
        let switch_too = level == Some("off") && !truthy(quirk(conn, "levelSetsSwitch"));
        if let Some(kwargs) = &req.chat_template_kwargs
            && (level.is_none() || switch_too)
        {
            payload.insert(
                "chat_template_kwargs".to_owned(),
                Value::Object(kwargs.clone()),
            );
        }
        if let Some(format) = &req.response_format {
            payload.insert("response_format".to_owned(), format.clone());
        }
    }

    if let Some(routed) = routed {
        payload.extend(routed.fields);
    }
    let on_openrouter = conn
        .entry
        .as_ref()
        .is_some_and(|entry| entry.id == routing::PROVIDER);
    if on_openrouter && model.starts_with("anthropic/") {
        mark_for_cache(&mut payload);
    }

    let mut headers = conn.headers.clone();
    headers.insert("Content-Type".to_owned(), "application/json".to_owned());
    if !conn.api_key.is_empty() {
        headers.insert(
            "Authorization".to_owned(),
            format!("Bearer {}", conn.api_key),
        );
    }
    HttpRequest {
        method: Method::Post,
        url: format!("{}/chat/completions", conn.base_url),
        headers,
        body: Some(json_text(&Value::Object(payload))),
        timeout_ms: None,
        silence_ms: None,
    }
}

/// Has a Claude model on OpenRouter cache the tools with the system prompt, then up to each of the user's last two
/// messages. The mark on the request itself follows the last message. Four marks are the most Anthropic takes.
fn mark_for_cache(payload: &mut Map<String, Value>) {
    let mut size = payload
        .get("tools")
        .map_or(0, |tools| json_text(tools).len());
    let Some(Value::Array(messages)) = payload.get_mut("messages") else {
        return;
    };
    let latest = |role: &str, count: usize| -> Vec<usize> {
        let of_role = |index: &usize| messages[*index]["role"] == role;
        (0..messages.len())
            .rev()
            .filter(of_role)
            .take(count)
            .collect()
    };
    let chosen = [latest("system", 1), latest("user", 2)].concat();
    for (index, message) in messages.iter_mut().enumerate() {
        size += json_text(message).len();
        if size >= SHORTEST_CACHED && chosen.contains(&index) {
            mark_text(&mut message["content"]);
        }
    }
    if size >= SHORTEST_CACHED {
        payload.insert("cache_control".to_owned(), json!({ "type": "ephemeral" }));
    }
}

/// Marks a message's last text. Anthropic refuses a mark on an empty one.
fn mark_text(content: &mut Value) {
    let written = |text: &Value| text.as_str().is_some_and(|text| !text.trim().is_empty());
    if written(content) {
        *content = json!([{ "type": "text", "text": content.take() }]);
    }
    let texts = content.as_array_mut().into_iter().flatten();
    if let Some(part) = texts.rev().find(|part| written(&part["text"])) {
        part["cache_control"] = json!({ "type": "ephemeral" });
    }
}

/// The pill's level by the name the field has for it.
fn plain_level(level: &str) -> &str {
    if level == "off" { "none" } else { level }
}

/// The turns to send. A provider that refuses a reply without its thinking when tools are offered gets such a reply
/// retold. With thinking off it does not ask for any.
fn messages_for<'a>(
    req: &'a ChatRequest,
    conn: &Connection,
    model_id: &str,
) -> Cow<'a, [ChatMessage]> {
    if req.tools.is_empty()
        || think_of(req) == Some(false)
        || !truthy(quirk(conn, "needsReasoningBack"))
    {
        return Cow::Borrowed(&req.messages);
    }
    let instance_id = conn.instance_id.as_deref();
    Cow::Owned(thinking_back::retell_turns_without_thinking(
        &req.messages,
        instance_id,
        model_id,
    ))
}

/// The messages in the OpenAI shape. Calls and their results are paired by id, and a missing id is numbered.
fn to_messages(messages: &[ChatMessage], conn: &Connection, model_id: &str) -> Vec<Value> {
    let mut pending: VecDeque<String> = VecDeque::new();
    let mut counter = 0usize;
    let mut out = Vec::with_capacity(messages.len());
    for message in messages {
        if message.role == "tool" {
            let id = match non_empty(message.tool_call_id.as_deref()) {
                Some(id) => id.to_owned(),
                None => pending.pop_front().unwrap_or_else(|| {
                    counter += 1;
                    format!("call_{}", counter - 1)
                }),
            };
            out.push(json!({ "role": "tool", "tool_call_id": id, "content": text_of(message.content.as_ref()) }));
            continue;
        }
        let mut object = Map::new();
        object.insert("role".to_owned(), json!(message.role));
        object.insert(
            "content".to_owned(),
            content_value(message.content.as_ref()),
        );
        if message.role == "assistant" && !message.tool_calls.is_empty() {
            pending.clear();
            let calls: Vec<Value> = message
                .tool_calls
                .iter()
                .map(|call| {
                    let id = match non_empty(call.id.as_deref()) {
                        Some(id) => id.to_owned(),
                        None => {
                            counter += 1;
                            format!("call_{}", counter - 1)
                        }
                    };
                    pending.push_back(id.clone());
                    json!({
                        "id": id,
                        "type": "function",
                        "function": {
                            "name": call.function.name.clone().unwrap_or_default(),
                            "arguments": arguments_text(&call.function.arguments),
                        },
                    })
                })
                .collect();
            object.insert("tool_calls".to_owned(), Value::Array(calls));
            if text_of(message.content.as_ref()).trim().is_empty() {
                object.insert("content".to_owned(), Value::Null);
            }
        }
        let thinking = thinking_back::fields_for(message, conn.instance_id.as_deref(), model_id);
        object.extend(thinking.unwrap_or_default());
        out.push(Value::Object(object));
    }
    out
}

/// The OpenAI stream as neutral events. A hosted tool or a content filter ends the answer with an error.
pub fn stream(instance_id: Option<&str>, model_id: &str) -> Stream<OpenAiDecoder> {
    Stream::new(OpenAiDecoder {
        instance_id: instance_id.map(str::to_owned),
        model_id: model_id.to_owned(),
        ..OpenAiDecoder::default()
    })
}

/// The line decoder for OpenAI's `data:` events.
#[derive(Debug, Default)]
pub struct OpenAiDecoder {
    instance_id: Option<String>,
    model_id: String,
    arrival: Arrival,
    finish: Option<String>,
    done: bool,
    usage: Usage,
}

impl Decoder for OpenAiDecoder {
    fn line(&mut self, raw: &str, out: &mut Vec<StreamEvent>) -> Result<Flow, ProviderError> {
        let Some(data) = raw.trim().strip_prefix("data:") else {
            return Ok(Flow::Continue);
        };
        let data = data.trim();
        // TS quirk: the reference drops only the rest of the current read at [DONE]; later reads are still read.
        if data == "[DONE]" {
            self.done = true;
            return Ok(Flow::DropRest);
        }
        let Some(json) = stream_piece(data) else {
            return Ok(Flow::Continue);
        };
        if truthy(json.get("error")) {
            let status = if json.pointer("/error/code").and_then(Value::as_i64) == Some(429) {
                429
            } else {
                500
            };
            return Err(from_response_value(status, &json, &BTreeMap::new(), 0));
        }
        if let Some(usage) = json.get("usage").filter(|usage| truthy(*usage)) {
            self.usage = from_openai(Some(usage));
        }
        let Some(choice) = json.pointer("/choices/0").filter(|choice| truthy(*choice)) else {
            return Ok(Flow::Continue);
        };
        let empty = Value::Object(Map::new());
        let delta = choice
            .get("delta")
            .filter(|delta| truthy(*delta))
            .unwrap_or(&empty);
        self.arrival.note(delta);

        let mut calls = Vec::new();
        for call in delta
            .get("tool_calls")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            if let Some(kind) = call.get("type").filter(|kind| truthy(*kind))
                && kind.as_str() != Some("function")
            {
                return Err(hosted(&to_string(kind)));
            }
            let function = call.get("function");
            calls.push(StreamEvent::ToolCallDelta {
                index: count(call.get("index")) as u32,
                id: non_empty(call.get("id").and_then(Value::as_str)).map(str::to_owned),
                name: non_empty(function.and_then(|f| f.get("name")).and_then(Value::as_str))
                    .map(str::to_owned),
                arguments: response_arguments_text(function.and_then(|f| f.get("arguments"))),
            });
        }
        let (content, reasoning) = said_and_thought(delta);
        // One chunk can hold the end of the reasoning and the start of the answer.
        if !reasoning.is_empty() {
            out.push(StreamEvent::ReasoningDelta { text: reasoning });
        }
        if !content.is_empty() {
            out.push(StreamEvent::TextDelta { text: content });
        }
        out.extend(calls);
        if let Some(reason) = choice.get("finish_reason").filter(|reason| truthy(*reason)) {
            self.finish = Some(to_string(reason));
        }
        Ok(Flow::Continue)
    }

    fn end(&mut self, _rest: &str, out: &mut Vec<StreamEvent>) -> Result<(), ProviderError> {
        if self.finish.as_deref() == Some("content_filter") {
            return Err(refusal("content_filter"));
        }
        if self.finish.is_none() && !self.done {
            return Err(cut_off());
        }
        let reason = match self.finish.as_deref() {
            Some("length") => FinishReason::Length,
            Some("tool_calls") => FinishReason::ToolCalls,
            _ => FinishReason::Stop,
        };
        let state = self
            .arrival
            .state(self.instance_id.as_deref(), &self.model_id);
        out.extend(state.map(|state| StreamEvent::ProviderState { state }));
        out.push(StreamEvent::Finish {
            reason,
            usage: self.usage,
        });
        Ok(())
    }
}

/// The answer and the reasoning in a message or a delta. Servers put reasoning in one of three fields, or, as
/// Mistral does, among the parts of the content.
fn said_and_thought(message: &Value) -> (String, String) {
    let mut said = String::new();
    let mut thought = String::new();
    match message.get("content") {
        Some(Value::Array(parts)) => {
            for part in parts {
                match part.get("type").and_then(Value::as_str) {
                    Some("thinking" | "reasoning") => thought.push_str(&words_of(part)),
                    _ => said.push_str(&words_of(part)),
                }
            }
        }
        content => said = text_or_empty(content),
    }
    // Servers that fill several of these repeat the same words in each, so only the first counts.
    let named = ["reasoning_content", "reasoning", "reasoning_details"]
        .into_iter()
        .filter_map(|field| message.get(field))
        .map(words_of)
        .find(|words| !words.is_empty());
    (said, named.unwrap_or(thought))
}

/// The words in a text, a part or a list of parts. A part that holds none, such as an encrypted one, is empty.
fn words_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Array(parts) => parts.iter().map(words_of).collect(),
        Value::Object(part) => ["text", "thinking", "reasoning", "summary", "content"]
            .into_iter()
            .filter_map(|field| part.get(field))
            .map(words_of)
            .find(|words| !words.is_empty())
            .unwrap_or_default(),
        _ => String::new(),
    }
}

/// A non-streaming answer as neutral form. A hosted call in it is an error.
pub fn translate_json(
    json: &Value,
    instance_id: Option<&str>,
    model_id: &str,
) -> Result<Completion, ProviderError> {
    let empty = Value::Object(Map::new());
    let choice = json
        .pointer("/choices/0")
        .filter(|choice| truthy(*choice))
        .unwrap_or(&empty);
    let message = choice
        .get("message")
        .filter(|message| truthy(*message))
        .unwrap_or(&empty);
    let mut arrival = Arrival::default();
    arrival.note(message);
    let calls = message
        .get("tool_calls")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if let Some(kind) = calls
        .iter()
        .filter_map(|call| call.get("type").filter(|kind| truthy(*kind)))
        .find(|kind| kind.as_str() != Some("function"))
    {
        return Err(hosted(&to_string(kind)));
    }
    let tool_calls = calls
        .iter()
        .map(|call| {
            let function = call.get("function");
            CompletedToolCall {
                id: call.get("id").and_then(Value::as_str).map(str::to_owned),
                name: function
                    .and_then(|f| f.get("name"))
                    .map(to_string)
                    .filter(|name| !name.is_empty())
                    .unwrap_or_default(),
                arguments: response_arguments_text(function.and_then(|f| f.get("arguments"))),
            }
        })
        .collect();
    let reason = match choice.get("finish_reason").and_then(Value::as_str) {
        Some("length") => FinishReason::Length,
        Some("tool_calls") => FinishReason::ToolCalls,
        _ => FinishReason::Stop,
    };
    let (content, reasoning) = said_and_thought(message);
    Ok(Completion {
        content,
        reasoning,
        tool_calls,
        finish: reason,
        usage: from_openai(json.get("usage")),
        provider_state: arrival.state(instance_id, model_id),
    })
}

/// The request that lists an instance's models.
pub fn models_request(conn: &Connection) -> HttpRequest {
    listing_request(conn, "models")
}

/// OpenRouter's own list of the hosts it can send a request to.
pub fn hosts_request(conn: &Connection) -> HttpRequest {
    listing_request(conn, "providers")
}

fn listing_request(conn: &Connection, path: &str) -> HttpRequest {
    let mut headers = conn.headers.clone();
    if !conn.api_key.is_empty() {
        headers.insert(
            "Authorization".to_owned(),
            format!("Bearer {}", conn.api_key),
        );
    }
    HttpRequest {
        method: Method::Get,
        url: format!("{}/{path}", conn.base_url),
        headers,
        body: None,
        timeout_ms: None,
        silence_ms: None,
    }
}

/// Whether the server behind a listing is llama.cpp's or one that copies its `/props`.
pub fn tells_its_template(listing: &Value) -> bool {
    listing
        .pointer("/data/0/owned_by")
        .and_then(Value::as_str)
        .is_some_and(|owner| ["llamacpp", "strata", "basalt"].contains(&owner))
}

/// `/props` sits beside `/v1`, not under it.
pub fn props_request(conn: &Connection) -> HttpRequest {
    let mut request = listing_request(conn, "props");
    let origin = conn.base_url.strip_suffix("/v1").unwrap_or(&conn.base_url);
    request.url = format!("{origin}/props");
    request
}

/// Fills in what the chat template shows. About thinking it can only say yes: a template may think in a way not known
/// here.
pub fn read_props(props: &Value, model: &mut ListedModel) {
    let template = props
        .get("chat_template")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let has_switch = template.contains("enable_thinking");
    let thinks = ["<think>", "[THINK]", "reasoning_effort"]
        .iter()
        .any(|mark| template.contains(mark));
    if thinks || has_switch {
        model.thinks = model.thinks.or(Some(true));
    }
    let levels = props
        .pointer("/chat_template_caps/reasoning_effort_levels")
        .and_then(Value::as_array)
        .filter(|levels| !levels.is_empty());
    if let Some(levels) = levels
        && model.efforts.is_none()
    {
        let mut efforts: Vec<String> = levels
            .iter()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        if has_switch && !efforts.iter().any(|effort| effort == "none") {
            efforts.push("none".to_owned());
        }
        model.efforts = Some(efforts);
    }
    // Either one is enough: some templates write calls and results but leave the list of tools to the server.
    let takes_tools = ["supports_tools", "supports_tool_calls"]
        .iter()
        .filter_map(|cap| props.get("chat_template_caps")?.get(cap)?.as_bool())
        .reduce(|one, other| one || other);
    if let Some(takes_tools) = takes_tools
        && model.supported.is_none()
    {
        model.supported = Some(
            takes_tools
                .then(|| "tools".to_owned())
                .into_iter()
                .collect(),
        );
    }
}

/// The words of a list, or none where it has none.
fn words_in(list: Option<&Value>) -> Option<Vec<String>> {
    let words: Vec<String> = list?
        .as_array()?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    (!words.is_empty()).then_some(words)
}

/// What a listing says about reasoning: whether there is any, and its levels. OpenRouter, Basalt and Splash have a
/// `reasoning` object, xAI and Mistral put it under `capabilities`, and DeepSeek under `effort`.
fn listed_reasoning(model: &Value) -> (Option<bool>, Option<Vec<String>>) {
    if let Some(efforts) = words_in(model.pointer("/capabilities/reasoning_effort")) {
        return (Some(true), Some(efforts));
    }
    if let Some(mut efforts) = words_in(model.pointer("/effort/supported_levels")) {
        // DeepSeek takes "none" on every model and leaves it out of the list.
        if !efforts.iter().any(|effort| effort == "none") {
            efforts.push("none".to_owned());
        }
        return (Some(true), Some(efforts));
    }
    let Some(reasoning) = model.get("reasoning").filter(|value| value.is_object()) else {
        let said = model
            .pointer("/capabilities/reasoning")
            .or_else(|| model.get("supports_reasoning"))
            .and_then(Value::as_bool);
        return (said, None);
    };
    let mut efforts: Vec<String> = ["supported_efforts", "efforts"]
        .into_iter()
        .find_map(|field| reasoning.get(field).and_then(Value::as_array))
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect();
    let can_stop = reasoning.get("mandatory").and_then(Value::as_bool) == Some(false);
    if can_stop && !efforts.is_empty() && !efforts.iter().any(|effort| effort == "none") {
        efforts.push("none".to_owned());
    }
    // Splash's null means that a request cannot change it, not that the model does not reason.
    let thinks = match reasoning.get("thinks") {
        Some(said) => said.as_bool(),
        None => (!efforts.is_empty()).then_some(true),
    };
    (thinks, (!efforts.is_empty()).then_some(efforts))
}

/// The models in a listing. A model with no id is left out.
pub fn parse_models(json: &Value) -> Vec<ListedModel> {
    let list = json
        .get("data")
        .filter(|data| truthy(*data))
        .or_else(|| json.get("models"))
        .and_then(Value::as_array);
    list.into_iter()
        .flatten()
        .filter_map(|model| {
            let id = either(text_or_empty(model.get("id")), || {
                text_or_empty(model.get("name"))
            });
            if id.is_empty() {
                return None;
            }
            let context_length = [
                model.get("context_length"),
                model.get("context_window"),
                model.get("max_context_length"),
                model.pointer("/top_provider/context_length"),
                // llama.cpp's server and vLLM name the window their own way.
                model.pointer("/meta/n_ctx"),
                model.get("max_model_len"),
            ]
            .into_iter()
            .flatten()
            .find(|value| truthy(*value))
            .and_then(|value| crate::js::count_or_none(Some(value)));
            let (thinks, efforts) = listed_reasoning(model);
            let default_effort = [
                "/capabilities/default_reasoning_effort",
                "/default_reasoning_effort",
                "/effort/default_level",
                "/reasoning/default_effort",
                "/reasoning/default",
            ]
            .iter()
            .find_map(|path| model.pointer(path).and_then(effort_named));
            // Mistral and Moonshot state each capability as yes or no.
            let says = |path: &str, name: &str| {
                let said = model.pointer(path)?.as_bool()?;
                Some(
                    said.then(|| name.to_owned())
                        .into_iter()
                        .collect::<Vec<_>>(),
                )
            };
            Some(ListedModel {
                id,
                thinks,
                efforts,
                default_effort,
                context_length,
                supported: model
                    .get("supported_parameters")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().map(to_string).collect())
                    .or_else(|| says("/capabilities/function_calling", "tools")),
                input_modalities: model
                    .pointer("/architecture/input_modalities")
                    .and_then(Value::as_array)
                    .map(|items| items.iter().map(to_string).collect())
                    .or_else(|| says("/capabilities/vision", "image"))
                    .or_else(|| says("/supports_image_in", "image")),
                ..ListedModel::default()
            })
        })
        .collect()
}
