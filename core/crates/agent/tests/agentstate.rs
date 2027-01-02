//! Runs the golden fixtures in `shared/fixtures/agentstate` through the Rust port. The vitest runner in
//! `src/__tests__/fixtures/agentstate.test.ts` drives the TypeScript reference on the same files, so both must agree.
//! Each fixture file names its area; a `taskManager` or `turnQueue` case is an op list over one manager, then its
//! final state.

use draggy_agent::budget::BudgetStop;
use std::collections::BTreeMap;

use draggy_agent::agent_loop::{ContextBase, chars_per_token};
use draggy_agent::compaction::{
    COMPACT_RESERVE_MAX, COMPACT_RESERVE_SHARE, CompactionPlan, CompactionState,
    FALLBACK_CHARS_PER_TOKEN, KEEP_RECENT_MESSAGES, MIN_FOLD_MESSAGES, PlanOptions,
    SUMMARY_CHAR_BUDGET, SUMMARY_NUM_PREDICT, SummaryReply, append_summary,
    build_condense_messages, build_summary_messages, compaction_survives, conversation_chars,
    folded_tokens, message_chars, plan_compaction, plan_manual_compaction, read_summary_reply,
    render_compaction_block, render_transcript, split_notes, summary_request_body, trim_summary,
};
use draggy_agent::context_breakdown::{
    ContextBreakdown, ContextDetails, ContextWindowInput, LoadedSkillName, MIN_COMPACT_LIMIT,
    PAID_COMPACT_CAP, PromptParts, TokenCount, compact_budget_chars, compact_threshold,
    context_details, describe_context_window, format_token_count, max_limit_for, measure_breakdown,
    parse_token_count, tokens_of,
};
use draggy_agent::fold::{Fold, NoReply, run_compaction};
use draggy_agent::hook_runner::{HookNotice, hook_notice_text};
use draggy_agent::hooks::HookEvent;
use draggy_agent::json::canonical;
use draggy_agent::live_turn::{LiveTurn, LiveTurns};
use draggy_agent::permissions::Grant;
use draggy_agent::prompts::{PromptSkill, describe_skills};
use draggy_agent::resume::{
    RESUME_BUDGET, SearchStep, build_resume_message, describe_completed_work, join_continuation,
    strip_work_recap,
};
use draggy_agent::settle::settle_session;
use draggy_agent::skills::{
    LoadedSkill, loaded_skill_ids, render_invoked_skill, render_loaded_skills, render_skill,
    skill_invocation,
};
use draggy_agent::task_manager::{
    ChatSession, ChildRunId, HostView, Message, Outgoing, TaskManager, Turn, TurnOutcome,
    TurnPatch, TurnResult,
};
use draggy_agent::tool_channel::{
    ToolDefinition, choose_channel, looks_like_call, read_arguments, read_repair, repair_prompt,
    repair_schema,
};
use draggy_testkit::{cases, files, load};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

mod machines;

#[test]
fn fixtures_match_the_typescript_reference() {
    for file in files("agentstate") {
        let area = load("agentstate", &file)["area"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        for case in cases("agentstate", &file) {
            let name = case["name"].as_str().unwrap_or_default();
            let actual = drive(&area, &case["input"]);
            // Numbers compare as JavaScript doubles, so `1.0` and `1` are the same value on both sides.
            assert_eq!(
                canonical(&actual),
                canonical(&case["expected"]),
                "{file}: {name}"
            );
        }
    }
}

fn drive(area: &str, input: &Value) -> Value {
    match area {
        "compaction" => compaction(input),
        "contextBreakdown" => context_breakdown(input),
        "resume" => resume(input),
        "toolChannel" => tool_channel(input),
        "liveTurn" => live_turn(input),
        "taskManager" => task_manager(input, false),
        "turnQueue" => task_manager(input, true),
        "settle" => to_value(&settle_session(typed(&input["session"], "session"))),
        "agentLoop" => agent_loop(input),
        "projectMode" => project_mode_case(input),
        other => machines::drive(other, input),
    }
}

/// A typed value from a fixture field. A missing or `null` field is a test bug, so it panics with the field name.
fn typed<T: DeserializeOwned>(value: &Value, field: &str) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("bad {field}: {error}"))
}

/// An optional typed value: absent and `null` are both None.
fn optional<T: DeserializeOwned>(value: &Value) -> Option<T> {
    if value.is_null() {
        None
    } else {
        Some(typed(value, "optional field"))
    }
}

fn messages_of(value: &Value) -> Vec<Message> {
    value
        .as_array()
        .map(|items| items.iter().map(|item| typed(item, "message")).collect())
        .unwrap_or_default()
}

fn optional_state(value: &Value) -> Option<CompactionState> {
    optional(value)
}

fn plan_of(value: &Value) -> CompactionPlan {
    typed(value, "plan")
}

fn usize_field(value: &Value, field: &str) -> Option<usize> {
    value[field].as_u64().map(|number| number as usize)
}

fn to_value<T: serde::Serialize>(value: &T) -> Value {
    serde_json::to_value(value).unwrap_or_else(|error| panic!("cannot serialise: {error}"))
}

fn project_mode_case(input: &Value) -> Value {
    let mut view = HostView {
        model: Some("qwen3:8b".to_string()),
        ..HostView::default()
    };
    let mut manager = TaskManager::new(&view.workspace_id);
    let mut next_id = 0;
    let mut ids = move || {
        next_id += 1;
        format!("id-{next_id}")
    };
    let mut queried = Vec::new();
    for op in input["ops"].as_array().into_iter().flatten() {
        let chat = op["chatId"].as_str().unwrap_or_default();
        match op["op"].as_str().unwrap_or_default() {
            "configure" => {
                if let Some(workspace) = op["workspaceId"].as_str() {
                    view.workspace_id = workspace.to_string();
                }
                if op.get("permissionMode").is_some() {
                    view.permission_mode = typed(&op["permissionMode"], "permissionMode");
                }
                manager.configure(view.clone(), 1000.0, &mut ids);
            }
            "context" => manager.set_chat_context(chat, optional(&op["context"])),
            "send" => manager.send(chat, outgoing(op), 1000.0, &mut ids),
            "query" => queried.push(manager.project_mode(chat).map_or(Value::Null, |mode| {
                use draggy_agent::permissions::PermissionMode;
                json!(match mode {
                    PermissionMode::Plan => "plan",
                    PermissionMode::Ask => "ask",
                    PermissionMode::AcceptEdits => "acceptEdits",
                    PermissionMode::Smart => "smart",
                    PermissionMode::Turbo => "turbo",
                    PermissionMode::Auto => "auto",
                })
            })),
            other => panic!("no projectMode op {other}"),
        }
    }
    Value::Array(queried)
}

// ---------------------------------------------------------------------------------------------------------------
// compaction
// ---------------------------------------------------------------------------------------------------------------

fn compaction(input: &Value) -> Value {
    match input["op"].as_str().unwrap_or_default() {
        "constants" => json!({
            "FALLBACK_CHARS_PER_TOKEN": FALLBACK_CHARS_PER_TOKEN,
            "COMPACT_RESERVE_SHARE": COMPACT_RESERVE_SHARE,
            "COMPACT_RESERVE_MAX": COMPACT_RESERVE_MAX,
            "KEEP_RECENT_MESSAGES": KEEP_RECENT_MESSAGES,
            "MIN_FOLD_MESSAGES": MIN_FOLD_MESSAGES,
            "SUMMARY_CHAR_BUDGET": SUMMARY_CHAR_BUDGET,
        }),
        "messageChars" => json!(message_chars(&typed(&input["message"], "message"))),
        "conversationChars" => json!(conversation_chars(
            &messages_of(&input["messages"]),
            optional_state(&input["existing"]).as_ref()
        )),
        "planCompaction" => {
            let options = PlanOptions {
                budget_chars: input["budgetChars"].as_i64().unwrap_or(0),
                keep_recent: usize_field(input, "keepRecent").unwrap_or(KEEP_RECENT_MESSAGES),
                min_fold: usize_field(input, "minFold").unwrap_or(MIN_FOLD_MESSAGES),
            };
            to_value(&plan_compaction(
                &messages_of(&input["messages"]),
                optional_state(&input["existing"]).as_ref(),
                options,
            ))
        }
        "planManual" => to_value(&plan_manual_compaction(
            &messages_of(&input["messages"]),
            optional_state(&input["existing"]).as_ref(),
        )),
        "foldedTokens" => json!(folded_tokens(
            &messages_of(&input["messages"]),
            plan_of(&input["plan"]),
            ratio_of(input)
        )),
        "renderTranscript" => json!(render_transcript(
            &messages_of(&input["messages"]),
            usize_field(input, "roomChars")
        )),
        "buildSummaryMessages" => to_value(&build_summary_messages(
            input["previous"].as_str(),
            &messages_of(&input["slice"]),
            usize_field(input, "roomChars"),
        )),
        "buildCondenseMessages" => to_value(&build_condense_messages(
            input["older"].as_str().unwrap_or(""),
            usize_field(input, "roomChars"),
        )),
        "splitNotes" => {
            let (older, recent) = split_notes(input["summary"].as_str().unwrap_or(""));
            json!({"older": older, "recent": recent})
        }
        "appendSummary" => json!(append_summary(
            input["previous"].as_str(),
            input["addition"].as_str().unwrap_or("")
        )),
        "trimSummary" => json!(trim_summary(
            input["summary"].as_str().unwrap_or(""),
            usize_field(input, "budget").unwrap_or(SUMMARY_CHAR_BUDGET)
        )),
        "renderCompactionBlock" => json!(render_compaction_block(&typed(&input["state"], "state"))),
        "compactionSurvives" => to_value(&compaction_survives(
            optional_state(&input["state"]).as_ref(),
            &messages_of(&input["messages"]),
            usize_field(input, "editedIndex"),
        )),
        "requestBody" => {
            let messages = messages_of(&input["messages"]);
            let plan = plan_of(&input["plan"]);
            let slice = &messages[plan.fold_from..plan.fold_through];
            summary_request_body(
                input["model"].as_str().unwrap_or(""),
                &build_summary_messages(None, slice, None),
                SUMMARY_NUM_PREDICT,
            )
        }
        "readSummaryReply" => match read_summary_reply(
            input["ok"] != false,
            input["response"].as_str().unwrap_or(""),
        ) {
            SummaryReply::Notes(notes) => json!({"notes": notes}),
            SummaryReply::OnlyThoughts => json!({"refused": "onlyThoughts"}),
            SummaryReply::Failed => json!({"refused": "failed"}),
        },
        "runCompaction" => fold_case(input),
        other => panic!("no compaction op {other}"),
    }
}

/// Runs a fold against scripted replies, as `foldCase` in the TypeScript runner does.
fn fold_case(input: &Value) -> Value {
    let mut replies: std::collections::VecDeque<Value> =
        input["replies"].as_array().expect("replies").clone().into();
    let mut requests = Vec::new();
    let messages = messages_of(&input["messages"]);
    let existing = optional_state(&input["existing"]);
    let fold = Fold {
        window_tokens: input["windowTokens"].as_i64(),
        messages: &messages,
        plan: plan_of(&input["plan"]),
        existing: existing.as_ref(),
        now: 0.0,
    };
    let state = run_compaction(&fold, &mut |asked, max_tokens| {
        let asked: Vec<char> = asked[1].content.chars().collect();
        let starts: String = asked.iter().take(40).collect();
        let ends: String = asked[asked.len().saturating_sub(40)..].iter().collect();
        requests.push(json!({
            "maxTokens": max_tokens, "chars": asked.len(), "starts": starts, "ends": ends,
        }));
        let reply = replies.pop_front().expect("a scripted reply");
        if reply["stops"] == true {
            return Err(NoReply::Stopped);
        }
        if reply["breaks"] == true {
            return Err(NoReply::Failed("fetch failed".to_string()));
        }
        let message = json!({"content": reply["content"], "reasoning_content": reply["reasoning"]});
        let body = json!({"choices": [{"message": message}]}).to_string();
        Ok(read_summary_reply(reply["status"].is_null(), &body))
    });
    json!({
        "notes": state.map(|state| json!({
            "throughIndex": state.through_index, "summary": state.summary,
        })),
        "requests": requests,
        "unused": replies.len(),
    })
}

// ---------------------------------------------------------------------------------------------------------------
// contextBreakdown
// ---------------------------------------------------------------------------------------------------------------

fn source_name(source: impl serde::Serialize) -> Value {
    to_value(&source)
}

/// The case's characters per token; absent means the fallback, as before any real count.
fn ratio_of(input: &Value) -> f64 {
    input["charsPerToken"]
        .as_f64()
        .unwrap_or(FALLBACK_CHARS_PER_TOKEN)
}

fn context_breakdown(input: &Value) -> Value {
    match input["op"].as_str().unwrap_or_default() {
        "tokensOf" => json!(tokens_of(
            input["chars"].as_i64().unwrap_or(0),
            ratio_of(input)
        )),
        "charsPerToken" => {
            let checkpoint = &input["checkpoint"];
            json!(chars_per_token(checkpoint.is_object().then(|| {
                ContextBase {
                    tokens: checkpoint["tokens"].as_f64().unwrap_or(0.0),
                    chars: checkpoint["chars"].as_i64().unwrap_or(0),
                }
            })))
        }
        "measureBreakdown" => {
            let parts: PromptParts = typed(&input["parts"], "parts");
            let breakdown = measure_breakdown(
                &parts,
                input["measured"].as_i64().unwrap_or(0),
                input["conversationChars"].as_i64().unwrap_or(0),
                ratio_of(input),
            );
            to_value(&breakdown)
        }
        "describeContextWindow" => {
            let raw = &input["input"];
            let window = ContextWindowInput {
                details: optional::<ContextDetails>(&raw["details"]),
                breakdown: optional::<ContextBreakdown>(&raw["breakdown"]),
                draft_tokens: raw["draftTokens"].as_f64().unwrap_or(0.0),
                exact: raw["exact"].as_bool().unwrap_or(true),
                window_tokens: raw["windowTokens"].as_i64().unwrap_or(0),
                window_unknown: raw["windowUnknown"].as_bool().unwrap_or(false),
                limit_tokens: raw["limitTokens"].as_i64(),
                paid: raw["paid"].as_bool().unwrap_or(false),
            };
            to_value(&describe_context_window(&window))
        }
        "compactThreshold" => match compact_threshold(
            input["window"].as_i64(),
            input["limit"].as_i64(),
            input["paid"].as_bool().unwrap_or(false),
        ) {
            Some(threshold) => {
                json!({"tokens": threshold.tokens, "source": source_name(threshold.source)})
            }
            None => Value::Null,
        },
        "compactBudgetChars" => json!(compact_budget_chars(
            input["window"].as_i64(),
            input["limit"].as_i64(),
            input["paid"].as_bool().unwrap_or(false),
            input["fixed"].as_i64().unwrap_or(0),
            ratio_of(input),
        )),
        "compactionTrigger" => {
            let budget_chars = compact_budget_chars(
                input["window"].as_i64(),
                input["limit"].as_i64(),
                false,
                input["fixed"].as_i64().unwrap_or(0),
                ratio_of(input),
            );
            let plan = plan_compaction(
                &messages_of(&input["messages"]),
                None,
                PlanOptions::automatic(budget_chars),
            );
            json!({"budgetChars": budget_chars, "plan": to_value(&plan)})
        }
        "maxLimitFor" => json!(max_limit_for(input["window"].as_i64().unwrap_or(0))),
        "parseTokenCount" => match parse_token_count(input["raw"].as_str().unwrap_or("")) {
            TokenCount::Limit(value) => json!(value),
            TokenCount::NoLimit => Value::Null,
            TokenCount::Invalid => json!("undefined"),
        },
        "formatTokenCount" => json!(format_token_count(input["tokens"].as_f64().unwrap_or(0.0))),
        "contextDetails" => {
            let parts: Option<PromptParts> = optional(&input["parts"]);
            let loaded: Vec<LoadedSkillName> = typed(&input["loaded"], "loaded");
            to_value(&context_details(parts.as_ref(), &loaded))
        }
        "constants" => {
            json!({"PAID_COMPACT_CAP": PAID_COMPACT_CAP, "MIN_COMPACT_LIMIT": MIN_COMPACT_LIMIT})
        }
        other => panic!("no contextBreakdown op {other}"),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// resume
// ---------------------------------------------------------------------------------------------------------------

fn steps_of(value: &Value) -> Vec<SearchStep> {
    value
        .as_array()
        .map(|items| items.iter().map(|item| typed(item, "step")).collect())
        .unwrap_or_default()
}

fn resume(input: &Value) -> Value {
    match input["op"].as_str().unwrap_or_default() {
        "describeCompletedWork" => json!(describe_completed_work(
            &steps_of(&input["steps"]),
            usize_field(input, "budget").unwrap_or(RESUME_BUDGET)
        )),
        "buildResumeMessage" => json!(build_resume_message(&steps_of(&input["steps"]))),
        "joinContinuation" => json!(join_continuation(
            input["before"].as_str().unwrap_or(""),
            input["after"].as_str().unwrap_or("")
        )),
        "stripWorkRecap" => json!(strip_work_recap(input["text"].as_str().unwrap_or(""))),
        "constants" => json!({"RESUME_BUDGET": RESUME_BUDGET}),
        other => panic!("no resume op {other}"),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// toolChannel
// ---------------------------------------------------------------------------------------------------------------

fn tool_channel(input: &Value) -> Value {
    match input["op"].as_str().unwrap_or_default() {
        "chooseChannel" => {
            let capabilities: Option<Vec<String>> = optional(&input["capabilities"]);
            to_value(&choose_channel(capabilities.as_deref()))
        }
        "repairSchema" => {
            let definitions: Vec<ToolDefinition> = typed(&input["definitions"], "definitions");
            repair_schema(&definitions)
        }
        "readArguments" => read_arguments(input["text"].as_str().unwrap_or("")),
        "repairPrompt" => json!(repair_prompt(input["broken"].as_str().unwrap_or(""))),
        "readRepair" => to_value(&read_repair(input["raw"].as_str().unwrap_or(""))),
        "looksLikeCall" => {
            let names: Vec<String> = typed(&input["names"], "names");
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            json!(looks_like_call(
                input["text"].as_str().unwrap_or(""),
                &names
            ))
        }
        other => panic!("no toolChannel op {other}"),
    }
}

// ---------------------------------------------------------------------------------------------------------------
// liveTurn
// ---------------------------------------------------------------------------------------------------------------

fn live_turn(input: &Value) -> Value {
    let mut turns = LiveTurns::default();
    for step in input["ops"].as_array().into_iter().flatten() {
        let chat_id = step["chatId"].as_str().unwrap_or_default();
        turns.set(chat_id, optional::<LiveTurn>(&step["live"]));
    }
    let mut read = serde_json::Map::new();
    for chat_id in input["query"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
    {
        read.insert(chat_id.to_string(), to_value(&turns.get(chat_id)));
    }
    Value::Object(read)
}

// ---------------------------------------------------------------------------------------------------------------
// taskManager
// ---------------------------------------------------------------------------------------------------------------

/// A turn the harness started, with whether its op list has finished it.
struct Started {
    turn: Turn,
    finished: bool,
}

fn grant_of(value: &Value) -> Grant {
    Grant {
        tool: value["tool"].as_str().unwrap_or_default().to_string(),
        target: value["target"].as_str().map(str::to_string),
    }
}

fn outcome_of(op: &Value) -> TurnOutcome {
    if op["abort"].as_bool().unwrap_or(false) {
        TurnOutcome::Aborted
    } else {
        TurnOutcome::Failed(op["message"].as_str().unwrap_or("").to_string())
    }
}

/// The part of a session the fixture pins: what a person would see, without ids or clock readings. A `detail` case
/// also pins how a reply ended, the tool output it kept, the line a waiting reply shows and the steps still open.
fn project_session(session: &ChatSession, detail: bool) -> Value {
    let messages: Vec<Value> = session
        .messages
        .iter()
        .map(|message| {
            let mut projected = json!({
                "role": message.role,
                "content": message.content,
                "failed": message.failed.unwrap_or(false),
                "textContent": message.text_content,
                "steps": kinds(message.steps.as_deref()),
                "providerState": message.provider_state.clone().unwrap_or(Value::Null),
                "fold": message.fold.map_or(Value::Null, |fold| to_value(&fold.status)),
                "currentVersionIndex": message.current_version_index,
                "versions": message.versions.iter().flatten().map(|version| json!({
                    "content": version.content,
                    "steps": kinds(version.steps.as_deref()),
                    "providerState": version.provider_state.clone().unwrap_or(Value::Null),
                })).collect::<Vec<_>>(),
            });
            if detail {
                let steps = message.steps.as_deref().unwrap_or_default();
                let fields = json!({
                    "error": message.error,
                    "errorKind": message.error_kind,
                    "stopped": message.stopped.unwrap_or(false),
                    "cut": message.cut.unwrap_or(false),
                    "interrupted": message.interrupted.unwrap_or(false),
                    "toolResults": message.tool_results,
                    "typedText": message.typed_text,
                    "notice": message.extra.get("notice").cloned().unwrap_or(Value::Null),
                    "open": steps.iter().filter(|step| step.is_complete != Some(true)).count(),
                    "label": steps.iter().find(|step| step.kind == "loading").and_then(|step| step.content.clone()),
                });
                extend(&mut projected, fields);
                if let Some(ending) = &message.ending {
                    projected["ending"] = json!(ending);
                }
                let unfinished: Vec<_> = steps
                    .iter()
                    .filter(|step| step.unfinished == Some(true))
                    .map(|step| json!(step.id))
                    .collect();
                if !unfinished.is_empty() {
                    projected["unfinished"] = json!(unfinished);
                }
                if let Some(context) = &message.start_context {
                    projected["startContext"] = json!(context);
                }
            }
            projected
        })
        .collect();

    let mut projected = json!({
        "id": session.id,
        "workspaceId": session.workspace_id,
        "isGenerating": session.is_generating,
        "isOutOfContext": session.is_out_of_context,
        "compaction": session.compaction.as_ref().map_or(Value::Null, |state| json!({
            "throughIndex": state.through_index,
            "summary": state.summary,
        })),
        "messages": messages,
    });
    if detail {
        extend(&mut projected, json!({"plan": session.plan}));
    }
    projected
}

fn extend(target: &mut Value, fields: Value) {
    if let (Some(target), Value::Object(fields)) = (target.as_object_mut(), fields) {
        target.extend(fields);
    }
}

fn kinds(steps: Option<&[SearchStep]>) -> Value {
    match steps {
        None => Value::Null,
        Some(steps) => Value::Array(steps.iter().map(|step| json!(step.kind)).collect()),
    }
}

/// The turn the op names: the chat's latest, or with `oldest` its first, which a later send may have replaced.
fn turn_of<'a>(started: &'a [Started], op: &Value) -> &'a Turn {
    let chat = op["chatId"].as_str().unwrap_or_default();
    let mut turns = started.iter().filter(|item| item.turn.chat_id == chat);
    let found = if op["oldest"].as_bool().unwrap_or(false) {
        turns.next()
    } else {
        turns.next_back()
    };
    &found.unwrap_or_else(|| panic!("no turn for {chat}")).turn
}

/// Queued ids are made up by the run, so an op names a queued message by its place in the chat's queue.
fn queued_id(manager: &TaskManager, chat: &str, op: &Value) -> String {
    usize_field(op, "at")
        .and_then(|at| manager.queue(chat).get(at))
        .map_or_else(|| "missing".to_string(), |item| item.id.clone())
}

fn outgoing(op: &Value) -> Outgoing {
    Outgoing {
        content: op["content"].as_str().unwrap_or("").to_string(),
        attachments: optional(&op["attachments"]),
        typed_text: op["typedText"].as_str().map(str::to_string),
        agent: Some(op["agent"].clone()).filter(|agent| !agent.is_null()),
        title: "title".to_string(),
    }
}

/// The window the fixture stands in for, as the TypeScript driver's host reads it.
struct Window {
    view: HostView,
    /// Why a send stops for the budget. The window checks it before a turn reaches the model.
    budget: Option<BudgetStop>,
}

impl Window {
    /// Applies a `configure` op's fields to the view.
    fn configure(&mut self, op: &Value) {
        let view = &mut self.view;
        if let Some(model) = op.get("model") {
            view.model = model.as_str().map(str::to_string);
        }
        if let Some(model) = op.get("planModel") {
            view.plan_model = model.as_str().map(str::to_string);
        }
        if let Some(workspace) = op["workspaceId"].as_str() {
            view.workspace_id = workspace.to_string();
        }
        if op.get("permissionMode").is_some() {
            view.permission_mode = typed(&op["permissionMode"], "permissionMode");
        }
        if let Some(cloud) = op["cloud"].as_array() {
            view.cloud_models = cloud
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect();
        }
        if let Some(flag) = op["oneTurnAtATime"].as_bool() {
            view.one_turn_at_a_time = flag;
        }
        if let Some(flag) = op["fixedContext"].as_bool() {
            view.fixed_context = flag;
        }
        if let Some(budget) = op.get("budget") {
            self.budget = (!budget.is_null()).then(|| BudgetStop {
                status: serde_json::from_value(budget["status"].clone()).expect("a budget status"),
                label: budget["providerLabel"].as_str().map(str::to_string),
            });
        }
    }
}

/// What one manager's ops left behind: the turns started and what the window heard.
#[derive(Default)]
struct Outbox {
    started: Vec<Started>,
    answers: BTreeMap<String, String>,
    recorded: Vec<Value>,
    finished: Vec<String>,
    endings: Vec<Value>,
    folds: Vec<Value>,
}

impl Outbox {
    /// Carries out what the last op left, as the window would. A send the budget stops fails before it reaches the
    /// model, so it is never started.
    fn drain(
        &mut self,
        manager: &mut TaskManager,
        window: &Window,
        now: f64,
        ids: &mut dyn FnMut() -> String,
    ) {
        loop {
            let effects = manager.take_effects();
            for delivery in effects.refused {
                self.answers.insert(delivery.approval_id, delivery.answer);
            }
            for row in effects.metrics {
                self.recorded.push(json!({
                    "chatId": row.chat_id,
                    "model": row.model,
                    "promptTokens": row.prompt_tokens,
                    "responseTokens": row.response_tokens,
                    "responseMs": row.response_ms,
                    "firstTokenMs": row.first_token_ms,
                    "loadMs": row.load_ms,
                    "loops": row.loops,
                    "tools": row.tools,
                    "aborted": row.aborted,
                }));
            }
            self.endings.extend(effects.ended.iter().map(|ended| {
                json!({
                    "chatId": ended.chat_id,
                    "aborted": ended.aborted,
                    "failed": ended.failed,
                    "continuing": ended.continuing,
                })
            }));
            self.finished.extend(
                effects
                    .ended
                    .into_iter()
                    .filter(|ended| !ended.aborted && !ended.continuing)
                    .map(|ended| ended.chat_id),
            );
            self.folds.extend(
                effects
                    .folds
                    .into_iter()
                    .map(|fold| json!({"chatId": fold.chat_id, "manual": fold.manual})),
            );
            if effects.turns.is_empty() {
                return;
            }
            for turn in effects.turns {
                match &window.budget {
                    Some(stop) if !turn.options.over_budget => {
                        let shown = stop.shown(&|key| manager.view().text(key));
                        manager.finish_turn(
                            &turn,
                            TurnOutcome::OverBudget(shown),
                            &|_, _| None,
                            now,
                            ids,
                        );
                    }
                    _ => self.started.push(Started {
                        turn,
                        finished: false,
                    }),
                }
            }
        }
    }

    /// Takes the chat's oldest turn the ops have not finished yet.
    fn take_unfinished(&mut self, chat: &str) -> Turn {
        let item = self
            .started
            .iter_mut()
            .find(|item| !item.finished && item.turn.chat_id == chat)
            .unwrap_or_else(|| panic!("nothing to finish for {chat}"));
        item.finished = true;
        item.turn.clone()
    }
}

fn patch_of(op: &Value) -> TurnPatch {
    match op["kind"].as_str().unwrap_or_default() {
        "reply" => TurnPatch::Reply {
            content: op["content"].as_str().unwrap_or("").to_string(),
            text_content: op["textContent"].as_str().unwrap_or("").to_string(),
            steps: typed(&op["steps"], "steps"),
        },
        "steps" => TurnPatch::Steps(typed(&op["steps"], "steps")),
        "toolResult" => {
            TurnPatch::ToolResult(op["result"].as_str().unwrap_or_default().to_string())
        }
        "outOfContext" => TurnPatch::OutOfContext {
            value: op["value"].as_bool().unwrap_or(false),
            info: optional(&op["info"]),
        },
        "startContext" => {
            TurnPatch::StartContext(op["context"].as_str().unwrap_or_default().to_string())
        }
        "plan" => TurnPatch::Plan(op["items"].clone()),
        // The line the app writes when the fixture's one Stop hook exits with 1.
        "hookNotice" => {
            let notice = HookNotice::Error {
                event: HookEvent::Stop,
                message: "./stop.sh: hook exited with 1".to_owned(),
            };
            TurnPatch::Notice {
                id: "notice".to_owned(),
                notice: "hook_note".to_owned(),
                content: hook_notice_text(&notice, &|key| key.to_owned()),
            }
        }
        other => panic!("no patch kind {other}"),
    }
}

/// A `turnQueue` case is a task manager case that also pins the queues, the steering notes and what ops returned.
fn task_manager(input: &Value, with_queue: bool) -> Value {
    let detail = input["detail"].as_bool().unwrap_or(false);
    let mut window = Window {
        view: HostView {
            model: input["model"].as_str().map(str::to_string),
            workspace_id: input["workspaceId"]
                .as_str()
                .unwrap_or("default")
                .to_string(),
            strings: BTreeMap::from([
                (
                    "messageQueued".to_string(),
                    "queued {position} of {total}".to_string(),
                ),
                (
                    "errorFallback".to_string(),
                    "An unexpected error occurred.".to_string(),
                ),
                (
                    "budgetReachedDaily".to_string(),
                    "Budget reached: {spent} of {limit} daily limit spent.".to_string(),
                ),
            ]),
            ..HostView::default()
        },
        budget: None,
    };
    let mut manager = TaskManager::new(&window.view.workspace_id);
    for session in input["sessions"].as_array().into_iter().flatten() {
        manager.add_session(typed(session, "session"));
    }

    let mut next_id = 0;
    let mut ids = move || {
        next_id += 1;
        format!("id-{next_id}")
    };
    let now = 1000.0;
    manager.configure(window.view.clone(), now, &mut ids);

    let mut out = Outbox::default();
    let mut seen: Vec<Value> = Vec::new();
    let mut returned: Vec<Value> = Vec::new();
    let mut steered: Vec<Value> = Vec::new();
    let mut children: Vec<(String, String, ChildRunId)> = Vec::new();
    for op in input["ops"].as_array().into_iter().flatten() {
        let chat = op["chatId"].as_str().unwrap_or_default();
        match op["op"].as_str().unwrap_or_default() {
            "configure" => {
                window.configure(op);
                manager.configure(window.view.clone(), now, &mut ids);
            }
            "context" => manager.set_chat_context(chat, optional(&op["context"])),
            "send" => manager.send(chat, outgoing(op), now, &mut ids),
            "regenerate" => manager.regenerate(chat, usize_field(op, "index"), now, &mut ids),
            "editMessage" => {
                let index = usize_field(op, "index").unwrap_or(usize::MAX);
                manager.edit_message(
                    chat,
                    index,
                    op["content"].as_str().unwrap_or(""),
                    now,
                    &mut ids,
                );
            }
            "switchVersion" => {
                let index = usize_field(op, "index").unwrap_or(usize::MAX);
                manager.switch_version(chat, index, usize_field(op, "version").unwrap_or(0));
            }
            "continue" => manager.continue_generation(chat, now, &mut ids),
            "finish" => {
                let turn = out.take_unfinished(chat);
                let result: TurnResult = typed(&op["result"], "result");
                // The window a cut reply grows to, as the window's context ladder says.
                let next = op["nextWindow"].as_i64();
                manager.finish_turn(
                    &turn,
                    TurnOutcome::Finished(Box::new(result)),
                    &|_, _| next,
                    now,
                    &mut ids,
                );
            }
            "fail" => {
                let turn = out.take_unfinished(chat);
                let next = op["nextWindow"].as_i64();
                manager.finish_turn(&turn, outcome_of(op), &|_, _| next, now, &mut ids);
            }
            "patch" => {
                let turn = turn_of(&out.started, op).clone();
                manager.patch_turn(&turn, patch_of(op), now);
            }
            "childRun" => {
                let turn = turn_of(&out.started, op).clone();
                let model = op["model"].as_str().unwrap_or_default();
                children.push((
                    chat.to_string(),
                    model.to_string(),
                    manager.child_run(&turn, model),
                ));
            }
            "childEnded" => {
                let model = op["model"].as_str().unwrap_or_default();
                let at = children
                    .iter()
                    .position(|(owner, run, _)| owner == chat && run == model)
                    .unwrap_or_else(|| panic!("no child run of {model} in {chat}"));
                let (_, _, id) = children.remove(at);
                manager.child_ended(id, now, &mut ids);
            }
            "append" => {
                manager.append_message(chat, typed(&op["message"], "message"), "title", now)
            }
            "ask" => {
                let approval = op["approvalId"].as_str().unwrap_or_default();
                manager.request_approval(chat, approval);
                out.answers
                    .insert(approval.to_string(), "pending".to_string());
            }
            "answer" => {
                let approval = op["approvalId"].as_str().unwrap_or_default();
                if let Some(delivery) =
                    manager.answer_approval(approval, op["answer"].as_str().unwrap_or(""))
                {
                    out.answers.insert(delivery.approval_id, delivery.answer);
                }
            }
            "grant" => manager.grant(grant_of(&op["grant"])),
            "seen" => {
                let contents: Vec<String> = turn_of(&out.started, op)
                    .context
                    .iter()
                    .map(|message| message.content.clone())
                    .collect();
                seen.push(json!({"chatId": chat, "contents": contents}));
            }
            "stop" => manager.stop(chat, now, &mut ids),
            "stopAll" => manager.stop_all(&mut ids),
            "forget" => manager.forget(chat, now, &mut ids),
            "enqueue" => manager.enqueue(chat, outgoing(op), now, &mut ids),
            "editQueued" => {
                let id = queued_id(&manager, chat, op);
                let send = outgoing(op);
                manager.edit_queued(chat, &id, &send.content, send.typed_text, send.agent);
            }
            "removeQueued" => {
                let id = queued_id(&manager, chat, op);
                manager.remove_queued(chat, &id);
            }
            "restoreQueued" => {
                manager.restore_queued(chat, optional(&op["items"]).unwrap_or_default())
            }
            "moveQueued" => {
                let id = queued_id(&manager, chat, op);
                manager.move_queued(chat, &id, op["offset"].as_i64().unwrap_or(0));
            }
            "sendQueuedNow" => {
                let id = queued_id(&manager, chat, op);
                manager.send_queued_now(chat, &id, now, &mut ids);
            }
            "sendNow" => manager.send_now(chat, outgoing(op), now, &mut ids),
            "steer" => manager.steer(
                chat,
                op["content"].as_str().unwrap_or(""),
                "title",
                now,
                &mut ids,
            ),
            "unsteer" => {
                let index = usize_field(op, "index").unwrap_or(usize::MAX);
                returned.push(json!(manager.unsteer(chat, index)));
            }
            "takeSteering" => {
                let turn = turn_of(&out.started, op).clone();
                steered.push(json!({"chatId": chat, "notes": manager.take_steering(&turn)}));
            }
            "rewindTo" => {
                let index = usize_field(op, "index").unwrap_or(usize::MAX);
                returned.push(json!(manager.rewind_to(chat, index)));
            }
            other => panic!("no task op {other}"),
        }
        out.drain(&mut manager, &window, now, &mut ids);
    }

    let sessions: Vec<Value> = manager
        .sessions()
        .values()
        .map(|session| project_session(session, detail))
        .collect();
    let granted: Vec<Value> = manager
        .granted()
        .iter()
        .map(|grant| json!({"tool": grant.tool, "target": grant.target}))
        .collect();

    let mut state = json!({
        "sessions": sessions,
        "running": manager.running(),
        "granted": granted,
        "answers": out.answers,
        "recorded": out.recorded,
        "seen": seen,
    });
    if with_queue {
        let queues: BTreeMap<&String, Value> = manager
            .queues()
            .iter()
            .map(|(chat, queue)| {
                let items: Vec<Value> = queue
                    .iter()
                    .map(|item| {
                        let mut written = to_value(item);
                        written.as_object_mut().map(|fields| fields.remove("id"));
                        written
                    })
                    .collect();
                (chat, json!(items))
            })
            .collect();
        state["queues"] = json!(queues);
        state["steers"] = to_value(manager.pending_steers());
        state["steered"] = json!(steered);
        state["returned"] = json!(returned);
    }
    if detail {
        let started: Vec<Value> = out
            .started
            .iter()
            .map(|item| {
                let grow = item
                    .turn
                    .options
                    .grow_from
                    .map(|cut| json!({"modelMax": cut.model_max, "loaded": cut.loaded}));
                json!({
                    "chatId": item.turn.chat_id,
                    "model": item.turn.model,
                    "agent": item.turn.options.agent,
                    "growFrom": grow,
                })
            })
            .collect();
        state["started"] = json!(started);
        state["finished"] = json!(out.finished);
        // Every turn here ends a routine's or compare column's context, which is who the window tells.
        if input["endings"] == true {
            state["endings"] = json!(out.endings);
        }
        state["folds"] = json!(out.folds);
    }
    state
}

// -- agentLoop: the pure helpers of the turn loop. A case is told apart by its input's shape. --------------------

fn agent_loop(input: &Value) -> Value {
    use draggy_agent::agent_loop::{
        SettledPlan, WireMessage, describe_edit, describe_plan, estimate_chars, is_remote,
        parse_plan, provider_of, same_plan, scope_to_target, settle_plan, to_wire_message,
    };

    if let Some(message) = input.get("message") {
        let message: draggy_agent::task_manager::Message =
            serde_json::from_value(message.clone()).expect("a stored message");
        let wire = to_wire_message(
            &message,
            input["allowImages"].as_bool().unwrap_or_default(),
            input["keepThinking"].as_bool().unwrap_or_default(),
        );
        return wire_json(&wire);
    }
    if let (Some(messages), None) = (
        input.get("messages").and_then(Value::as_array),
        input.get("op"),
    ) {
        let wires: Vec<WireMessage> = messages.iter().map(wire_from).collect();
        let tool_chars = input["toolChars"].as_i64().unwrap_or_default();
        return json!(estimate_chars(&wires, tool_chars));
    }
    let text = |field: &str| input[field].as_str().unwrap_or_default();
    match input["op"].as_str().unwrap_or_default() {
        "parsePlan" => json!(parse_plan(text("text"))),
        "samePlan" => json!(same_plan(
            &parse_plan(text("left")),
            &parse_plan(text("right"))
        )),
        "describePlan" => json!(describe_plan(&parse_plan(text("text")))),
        "describeEdit" => json!(describe_edit(&parse_plan(text("text")))),
        "settlePlan" => {
            let plan = |field: &str| input[field].as_str().map(parse_plan);
            match settle_plan(
                text("steps"),
                plan("seen").as_deref(),
                plan("live").as_deref(),
            ) {
                SettledPlan::Refused(refusal) => json!({ "refusal": refusal }),
                SettledPlan::Taken { steps, note } => json!({ "steps": steps, "note": note }),
            }
        }
        "isRemote" => json!(is_remote(text("model"))),
        "providerOf" => json!(provider_of(text("model"))),
        "scopeToTarget" => {
            let wires: Vec<WireMessage> = input["messages"]
                .as_array()
                .map(|entries| entries.iter().map(wire_from).collect())
                .unwrap_or_default();
            let kept = scope_to_target(&wires, text("model"));
            Value::Array(kept.iter().map(wire_json).collect())
        }
        "skillInvocation" => {
            let skills = prompt_skills(&input["skills"]);
            match skill_invocation(text("text"), &skills) {
                Some(found) => json!({ "id": found.skill.id, "request": found.request }),
                None => Value::Null,
            }
        }
        "loadedSkillIds" => {
            let messages: Vec<Message> = input["messages"]
                .as_array()
                .map(|entries| {
                    entries
                        .iter()
                        .map(|entry| serde_json::from_value(entry.clone()).expect("a message"))
                        .collect()
                })
                .unwrap_or_default();
            json!(loaded_skill_ids(
                &messages,
                &prompt_skills(&input["skills"])
            ))
        }
        "renderLoadedSkills" => json!(render_loaded_skills(&loaded_skills(&input["loaded"]))),
        "renderInvokedSkill" => json!(render_invoked_skill(
            &prompt_skill(&input["skill"]),
            text("request")
        )),
        "renderSkill" => json!(render_skill(&loaded_skill(&input["skill"]))),
        "describeSkills" => json!(describe_skills(&prompt_skills(&input["skills"]))),
        other => panic!("no agentLoop op {other}"),
    }
}

/// An installed skill as the prompt reads it: id, name, description, and whether the model may start it.
fn prompt_skill(value: &Value) -> PromptSkill {
    PromptSkill {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        name: value["name"].as_str().unwrap_or_default().to_string(),
        description: value["description"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        model_invocable: value["modelInvocable"].as_bool(),
    }
}

fn prompt_skills(value: &Value) -> Vec<PromptSkill> {
    value
        .as_array()
        .map(|items| items.iter().map(prompt_skill).collect())
        .unwrap_or_default()
}

/// A loaded skill, read back from a fixture entry that carries its body and files.
fn loaded_skill(value: &Value) -> LoadedSkill {
    LoadedSkill {
        id: value["id"].as_str().unwrap_or_default().to_string(),
        name: value["name"].as_str().unwrap_or_default().to_string(),
        body: value["body"].as_str().unwrap_or_default().to_string(),
        files: value["files"]
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn loaded_skills(value: &Value) -> Vec<LoadedSkill> {
    value
        .as_array()
        .map(|items| items.iter().map(loaded_skill).collect())
        .unwrap_or_default()
}

/// A wire message as a fixture writes it: the fields the loop sends, and no others.
fn wire_json(wire: &draggy_agent::agent_loop::WireMessage) -> Value {
    let mut out = serde_json::Map::new();
    out.insert("role".to_string(), json!(wire.role));
    out.insert("content".to_string(), json!(wire.content));
    if let Some(thinking) = &wire.thinking {
        out.insert("thinking".to_string(), json!(thinking));
    }
    if !wire.images.is_empty() {
        out.insert("images".to_string(), json!(wire.images));
    }
    if let Some(state) = &wire.provider_state {
        out.insert("provider_state".to_string(), state.clone());
    }
    if let Some(reference) = &wire.draggy_ref {
        out.insert("draggy_ref".to_string(), to_value(reference));
    }
    Value::Object(out)
}

/// A fixture message read back into a wire message, keeping the fields the helpers look at.
fn wire_from(entry: &Value) -> draggy_agent::agent_loop::WireMessage {
    use draggy_agent::agent_loop::{DraggyRef, ToolCall, WireMessage};

    let mut wire = WireMessage::text(
        entry["role"].as_str().unwrap_or("user"),
        entry["content"].as_str().unwrap_or_default(),
    );
    wire.thinking = entry["thinking"].as_str().map(str::to_string);
    wire.images = entry["images"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    wire.tool_calls = entry["tool_calls"]
        .as_array()
        .map(|calls| {
            calls
                .iter()
                .map(|call| ToolCall {
                    id: call["id"].as_str().map(str::to_string),
                    name: call["function"]["name"]
                        .as_str()
                        .unwrap_or_default()
                        .to_string(),
                    arguments: call["function"]["arguments"].clone(),
                })
                .collect()
        })
        .unwrap_or_default();
    wire.provider_state = entry.get("provider_state").cloned();
    wire.draggy_ref = entry
        .get("draggy_ref")
        .and_then(|reference| serde_json::from_value::<DraggyRef>(reference.clone()).ok());
    wire
}
