//! Runs the golden fixtures in `shared/fixtures/agent` through the Rust port. The vitest runner in
//! `src/__tests__/fixtures/agent.test.ts` calls the TypeScript reference on the same files, so both must agree.

use draggy_agent::agent_loop::{
    ContextBase, ToolCall, WireMessage, chars_per_token, to_wire_message_with_videos,
};
use draggy_agent::announcement::announces_action;
use draggy_agent::auto_continue::{OutOfContextInfo, auto_continue_window};
use draggy_agent::budget::ProviderInstance;
use draggy_agent::command_rules::{
    command_covered, command_grant_targets, command_prefix, command_segments, dialect_for,
};
use draggy_agent::commands::runs_on_host;
use draggy_agent::context_fit::{
    LearnedRatios, fit_wire, keep_tool_results, read_overflow, shrink_text, window_filled,
};
use draggy_agent::effort::{
    EFFORT_DEFAULT, Effort, EffortInput, Surface, allowed_efforts, clamp_effort, effective_effort,
    effort_from_legacy, effort_on_wire, local_budget, next_effort, supported_efforts,
};
use draggy_agent::engine_errors::gateway_failure;
use draggy_agent::image_reference::{ImageOrigin, TrackedImage, image_index, reference_strength};
use draggy_agent::json::canonical;
use draggy_agent::parallel_calls::{
    CallGroup, MAX_PARALLEL_TOOLS, call_lane, partition_calls, runs_in_parallel,
};
use draggy_agent::parsing::{
    ParsedToolCall, TOOL_MARKER_OVERLAP, ToolParser, extract_file_streaming_args, extract_thought,
    has_tool_marker, has_tool_marker_across, has_tool_marker_in_overlap, parse_tool_call,
};
use draggy_agent::partial_args::{PartialArgs, PartialArgsScanner, parse_partial_args};
use draggy_agent::permissions::{
    Decision, Grant, PermissionMode, PermissionQuery, ToolAnnotations, Verdict, add_grant,
    command_read_only, decide, denied_by_user, given_beside, grant_covers, grants_for,
    missing_target, mode_change_note, path_covers, paths_from_args, paths_sent, refusal_for,
    target_from_args,
};
use draggy_agent::pricing::{TurnCost, cost_fields, price_provider_of, with_child_costs};
use draggy_agent::project_files::render_project_files;
use draggy_agent::prompts::{
    BrowserAbsence, CommandSandbox, InstanceKind, InstanceProfile, ListedModel, ProfileChoice,
    ProjectMemory, PromptEnvironment, PromptMode, PromptProfile, PromptSettings, PromptSkill,
    PromptTool, SystemPromptInput, WebMode, build_project_prompt, build_system_prompt,
    build_voice_prompt, current_time_note, prompt_profile_for, voice_search_query,
};
use draggy_agent::repetition::detect_repetition;
use draggy_agent::retry::{TurnErrorKind, classify_turn_error, is_transient};
use draggy_agent::task_manager::Message;
use draggy_agent::tool_args::sent_args;
use draggy_agent::tool_channel::ToolDefinition;
use draggy_agent::tool_grammar::tool_grammar;
use draggy_agent::video_handle::{
    Segments, TrackedVideo, VideoMeta, track_videos, video_handle_line,
};
use draggy_providers::cost::PriceTable;
use draggy_providers::types::TokenUsage;
use draggy_testkit::{cases, files, load};
use serde_json::{Map, Value, json};

#[test]
fn fixtures_match_the_typescript_reference() {
    for file in files("agent") {
        for case in cases("agent", &file) {
            let name = case["name"].as_str().unwrap_or_default();
            let actual = run(&file, &case["input"]);
            // Numbers compare as JavaScript doubles, so `1.0` and `1` are the same value on both sides.
            assert_eq!(
                canonical(&actual),
                canonical(&case["expected"]),
                "{file}: {name}"
            );
        }
    }
}

/// `shared/fixtures/cost/turnCost.json`, which `src/__tests__/fixtures/cost.test.ts` runs against `pricing.ts`.
#[test]
fn turn_cost_fixtures_match_the_typescript_reference() {
    let table: PriceTable = serde_json::from_value(load("cost", "turnCost.json")["table"].clone())
        .expect("the file's price table");
    for case in cases("cost", "turnCost.json") {
        let name = case["name"].as_str().unwrap_or_default();
        assert_eq!(
            canonical(&turn_cost(&case["input"], &table)),
            canonical(&case["expected"]),
            "turnCost.json: {name}"
        );
    }
}

/// A case without a table of its own is priced on the file's table; a `null` one has none.
fn turn_cost(input: &Value, file_table: &PriceTable) -> Value {
    let instance: Option<ProviderInstance> =
        serde_json::from_value(input["instance"].clone()).expect("an instance or null");
    match op(input) {
        "costFields" => {
            let table: Option<PriceTable> = match input.get("table") {
                None => Some(file_table.clone()),
                Some(table) => serde_json::from_value(table.clone()).expect("a table or null"),
            };
            let passes: Vec<TokenUsage> = match input.get("passUsage") {
                None => Vec::new(),
                Some(passes) => serde_json::from_value(passes.clone()).expect("pass usage"),
            };
            json!(cost_fields(
                field(input, "model"),
                input["promptTokens"].as_f64().expect("prompt tokens"),
                input["responseTokens"].as_f64().expect("response tokens"),
                &passes,
                instance.as_ref(),
                table.as_ref(),
            ))
        }
        "priceProviderOf" => json!(price_provider_of(instance.as_ref())),
        "withChildCosts" => {
            let own: Option<TurnCost> =
                serde_json::from_value(input["own"].clone()).expect("a turn cost or null");
            let children: Vec<TurnCost> =
                serde_json::from_value(input["children"].clone()).expect("child costs");
            json!(with_child_costs(own.as_ref(), &children))
        }
        other => panic!("unknown turnCost op {other}"),
    }
}

fn run(file: &str, input: &Value) -> Value {
    match file {
        "toolParsing.json" => tool_parsing(input),
        "partialArgs.json" => partial_args(input),
        "repetition.json" => repetition(input),
        "announcement.json" => json!(announces_action(text(input))),
        "commandRules.json" => command_rules(input),
        "permissions.json" => permissions(input),
        "parallelCalls.json" => parallel_calls(input),
        "contextFit.json" => context_fit(input),
        "toolGrammar.json" => {
            let definitions: Vec<ToolDefinition> =
                serde_json::from_value(input["definitions"].clone()).expect("tool definitions");
            json!(tool_grammar(&definitions))
        }
        "autoContinue.json" => {
            let cut: Option<OutOfContextInfo> =
                serde_json::from_value(input["cut"].clone()).expect("a cut reply");
            json!(auto_continue_window(cut.as_ref(), input["next"].as_i64()))
        }
        "retry.json" => retry(input),
        "engineFailure.json" => engine_failure(input),
        "prompts.json" => prompts(input),
        "promptProfile.json" => profile(input),
        "effort.json" => effort_rules(input),
        "imageReference.json" => image_reference(input),
        "soundText.json" => sound_wire(input),
        "videoHandle.json" => video_handle(input),
        "projectFiles.json" => json!(render_project_files(
            &serde_json::from_value(input["files"].clone()).expect("project files"),
            input["canSearch"].as_bool().expect("canSearch"),
        )),
        "subagentWorktree.json" => subagent_worktree(input),
        "subagentTier.json" => subagent_tier(input),
        "auxJob.json" => json!(draggy_agent::subagent::aux_job_model(
            input["auxModel"].as_str().unwrap_or_default(),
            input["placement"].as_str(),
            input["weakTier"].as_str().unwrap_or_default(),
            input["active"].as_str().unwrap_or_default(),
        )),
        other => panic!("no runner for {other}"),
    }
}

fn subagent_tier(input: &Value) -> Value {
    let tier = |name: &str| input["tiers"][name].as_str().map(str::to_owned);
    let tiers = draggy_agent::subagent::TierModels {
        weak: tier("weak"),
        medium: tier("medium"),
        strong: tier("strong"),
    };
    let asked = match &input["tier"] {
        Value::Null => None,
        value => draggy_agent::subagent::parse_subagent_tier(Some(value)).expect("a tier"),
    };
    json!(draggy_agent::subagent::subagent_model(
        &tiers,
        asked,
        input["parent"].as_str().expect("a parent model")
    ))
}

fn op(input: &Value) -> &str {
    input["op"].as_str().unwrap_or_default()
}

/// A string field, or the empty string when absent.
fn text(input: &Value) -> &str {
    input["text"].as_str().unwrap_or_default()
}

/// A string field that may be `null`.
fn optional(value: &Value) -> Option<&str> {
    value.as_str()
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn flag(value: &Value) -> bool {
    value.as_bool().unwrap_or(false)
}

/// The JSON a parsed call reads as in the fixtures: `name` and `args`, each `null` when absent.
fn call_json(call: ParsedToolCall) -> Value {
    json!({ "name": call.name, "args": call.args })
}

fn tool_parsing(input: &Value) -> Value {
    let raw = input["raw"].as_str().unwrap_or_default();
    match op(input) {
        "detect" | "detectParse" | "strip" => {
            let names = string_list(&input["names"]);
            let names: Vec<&str> = names.iter().map(String::as_str).collect();
            let parser = ToolParser::new(&names).expect("built-in tool patterns compile");
            match op(input) {
                "detect" => json!(parser.detect(raw)),
                "strip" => json!(parser.strip(raw, input["thoughtApart"] == true)),
                _ => match parser.detect(raw) {
                    Some(detected) => call_json(parse_tool_call(&detected)),
                    None => Value::Null,
                },
            }
        }
        "parse" => call_json(parse_tool_call(raw)),
        "thought" => json!(extract_thought(raw)),
        "markerIn" => json!(has_tool_marker(text(input))),
        "markerOverlap" => json!(has_tool_marker_in_overlap(
            input["chunk"].as_str().unwrap_or_default()
        )),
        "markerAcross" => json!(has_tool_marker_across(
            input["first"].as_str().unwrap_or_default(),
            input["second"].as_str().unwrap_or_default()
        )),
        "markerOverlapWidth" => json!(TOOL_MARKER_OVERLAP),
        "fileArgs" => {
            let args = extract_file_streaming_args(raw);
            json!({ "filename": args.filename, "content": args.content })
        }
        other => panic!("unknown toolParsing op {other}"),
    }
}

fn repetition(input: &Value) -> Value {
    // A case that repeats something many times names it once: "text", then "unit" as often as "copies" says, then "after".
    let part = |key: &str| input[key].as_str().unwrap_or_default();
    let copies = input["copies"].as_u64().unwrap_or_default() as usize;
    let source = &format!(
        "{}{}{}",
        text(input),
        part("unit").repeat(copies),
        part("after")
    );
    if op(input) == "stopsAt" {
        // How much of a reply arrives before it is stopped, in UTF-16 units, or null for one that is left alone.
        let mut units = 0;
        for (index, c) in source.char_indices() {
            units += c.len_utf16();
            if detect_repetition(&source[..index + c.len_utf8()]).has_loop {
                return json!(units);
            }
        }
        return Value::Null;
    }
    if op(input) == "prefixLoops" {
        // Every code-point prefix of a streamed reply goes through the check. The TypeScript runner walks the same points.
        let flags = source
            .char_indices()
            .map(|(index, c)| json!(detect_repetition(&source[..index + c.len_utf8()]).has_loop));
        return Value::Array(flags.collect());
    }
    let result = detect_repetition(source);
    json!({
        "hasLoop": result.has_loop,
        "pattern": result.pattern,
        "repeatCount": result.repeat_count,
        "trimmedText": result.trimmed_text,
    })
}

/// The grammar a fixture names; one that names none reads as bash, and a null shell as any, as in TypeScript.
fn dialect(input: &Value) -> draggy_agent::command_rules::Dialect {
    dialect_for(input.get("shell").map_or(Some("bash"), Value::as_str))
}

fn command_rules(input: &Value) -> Value {
    match op(input) {
        "segments" => json!(command_segments(
            optional(&input["command"]),
            dialect(input)
        )),
        "prefix" => json!(command_prefix(
            input["segment"].as_str().unwrap_or_default()
        )),
        "targets" => json!(command_grant_targets(
            optional(&input["command"]),
            dialect(input)
        )),
        "covered" => json!(command_covered(
            &string_list(&input["allowed"]),
            optional(&input["command"]),
            dialect(input)
        )),
        other => panic!("unknown commandRules op {other}"),
    }
}

fn annotations(value: &Value) -> ToolAnnotations {
    ToolAnnotations {
        read_only: flag(&value["readOnly"]),
        destructive: flag(&value["destructive"]),
        idempotent: flag(&value["idempotent"]),
        open_world: flag(&value["openWorld"]),
        sandboxed: flag(&value["sandboxed"]),
        executes: flag(&value["executes"]),
        outside_sandbox: flag(&value["outsideSandbox"]),
        server_hints: flag(&value["serverHints"]),
    }
}

fn mode(value: &Value) -> PermissionMode {
    match value.as_str() {
        Some("plan") => PermissionMode::Plan,
        Some("acceptEdits") => PermissionMode::AcceptEdits,
        Some("smart") => PermissionMode::Smart,
        Some("turbo") => PermissionMode::Turbo,
        Some("auto") => PermissionMode::Auto,
        _ => PermissionMode::Ask,
    }
}

fn grant(value: &Value) -> Grant {
    Grant {
        tool: value["tool"].as_str().unwrap_or_default().to_string(),
        target: optional(&value["target"]).map(str::to_string),
    }
}

fn grants(value: &Value) -> Vec<Grant> {
    value
        .as_array()
        .map(|items| items.iter().map(grant).collect())
        .unwrap_or_default()
}

/// Grants as the fixtures write them: `target` is present only when the grant has one.
fn grants_json(grants: &[Grant]) -> Value {
    Value::Array(
        grants
            .iter()
            .map(|grant| {
                let mut object = Map::new();
                object.insert("tool".to_string(), json!(grant.tool));
                if let Some(target) = &grant.target {
                    object.insert("target".to_string(), json!(target));
                }
                Value::Object(object)
            })
            .collect(),
    )
}

fn decision_name(decision: Decision) -> &'static str {
    match decision {
        Decision::Allow => "allow",
        Decision::Ask => "ask",
        Decision::Deny => "deny",
    }
}

fn parallel_calls(input: &Value) -> Value {
    let parallel = |call: &Value| {
        runs_in_parallel(
            call["name"].as_str().unwrap_or_default(),
            annotations(&call["annotations"]),
            call["group"].as_str(),
        )
    };
    match op(input) {
        "limit" => json!(MAX_PARALLEL_TOOLS),
        "runsInParallel" => json!(parallel(input)),
        "groups" => {
            let calls = input["calls"].as_array().cloned().unwrap_or_default();
            let groups = partition_calls(&calls, |call| {
                call_lane(
                    call["name"].as_str().unwrap_or_default(),
                    annotations(&call["annotations"]),
                    call["group"].as_str(),
                    &call["arguments"],
                )
            });
            Value::Array(
                groups
                    .into_iter()
                    .map(|group| match group {
                        CallGroup::Parallel(indexes) => json!({"parallel": true, "calls": indexes}),
                        CallGroup::Serial(index) => json!({"parallel": false, "calls": [index]}),
                    })
                    .collect(),
            )
        }
        other => panic!("unknown parallelCalls op {other}"),
    }
}

/// A stand-in for the risk model: `{"bands": [["curl", "review"]], "error": "timeout"}` rates a part by the highest
/// band among the listed texts it holds, or fails every rating.
fn fixed_rater(value: &Value) -> Option<draggy_risk::FixedRater> {
    use draggy_risk::{Band, FixedRater, RaterError};
    if value.is_null() {
        return None;
    }
    let bands = value["bands"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|pair| {
            let band = match pair[1].as_str() {
                Some("risky") => Band::Risky,
                Some("review") => Band::Review,
                _ => Band::NotFlagged,
            };
            (pair[0].as_str().unwrap_or_default().to_string(), band)
        })
        .collect();
    let error = value["error"].as_str().map(|error| match error {
        "timeout" => RaterError::Timeout,
        "missing" => RaterError::Missing,
        other => RaterError::Engine(other.to_string()),
    });
    Some(FixedRater { bands, error })
}

fn permissions(input: &Value) -> Value {
    let tool = input["tool"].as_str().unwrap_or_default();
    match op(input) {
        "decide" => {
            let grants = grants(&input["grants"]);
            let rules: Vec<draggy_agent::permissions::PermissionRule> =
                serde_json::from_value(input["rules"].clone()).unwrap_or_default();
            let paths: Vec<String> =
                serde_json::from_value(input["paths"].clone()).unwrap_or_default();
            let rater = fixed_rater(&input["rater"]);
            let verdict = decide(&PermissionQuery {
                mode: mode(&input["mode"]),
                tool,
                annotations: annotations(&input["annotations"]),
                target: optional(&input["target"]),
                grants: &grants,
                shell: Some(input["shell"].as_str().unwrap_or("bash")),
                rules: &rules,
                paths: &paths,
                named: &draggy_agent::command_paths::CommandPaths {
                    unanswered: input["unanswered"] == true,
                    ..Default::default()
                },
                host_fallback: input["hostFallback"] == true,
                rater: rater.as_ref().map(|rater| rater as &dyn draggy_risk::Rater),
            });
            let mut out =
                json!({ "decision": decision_name(verdict.decision), "reason": verdict.reason });
            if let Some(concern) = verdict.concern {
                out["concern"] = json!(concern.name());
            }
            out
        }
        "modes" => ["plan", "ask", "acceptEdits", "smart", "turbo", "auto"]
            .into_iter()
            .map(|mode| {
                let mut one = input.clone();
                one["op"] = json!("decide");
                one["mode"] = json!(mode);
                (mode.to_string(), permissions(&one)["decision"].clone())
            })
            .collect::<serde_json::Map<String, Value>>()
            .into(),
        "grantCovers" => json!(grant_covers(
            &grant(&input["grant"]),
            tool,
            optional(&input["target"])
        )),
        "addGrant" => grants_json(&add_grant(
            &grants(&input["grants"]),
            grant(&input["grant"]),
        )),
        "grantsFor" => grants_json(&grants_for(
            tool,
            optional(&input["target"]),
            annotations(&input["annotations"]),
            Some(input["shell"].as_str().unwrap_or("bash")),
        )),
        "givenBeside" => json!(given_beside(&input["args"], input["target"].as_str())),
        "targetFromArgs" => json!(target_from_args(&input["args"])),
        "pathsFromArgs" => json!(paths_from_args(&input["args"])),
        "pathRule" => {
            let args = &input["args"];
            let parameters = json!({ "properties": input["parameters"] });
            let paths = if input["connected"] == true {
                paths_sent(&sent_args(args, &parameters))
            } else {
                paths_from_args(args)
            };
            let rule = input["rule"].as_str().unwrap_or_default();
            json!(if paths.iter().any(|path| path_covers(rule, path)) {
                "deny"
            } else {
                "allow"
            })
        }
        "missingTarget" => {
            let required: Vec<&str> = input["required"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            json!(missing_target(&input["args"], &required, false))
        }
        "refusal" => {
            let verdict = Verdict {
                decision: Decision::Deny,
                reason: input["verdict"]["reason"]
                    .as_str()
                    .unwrap_or_default()
                    .to_string(),
                concern: None,
            };
            json!(refusal_for(tool, &verdict))
        }
        "denied" => json!(denied_by_user(tool)),
        "commandReadOnly" => json!(command_read_only(
            optional(&input["command"]),
            Some(input["shell"].as_str().unwrap_or("bash"))
        )),
        "ruleCovers" => {
            let rule = input["rule"].as_str().unwrap_or_default();
            let rule = draggy_agent::command_paths::rule_in(input["root"].as_str(), rule);
            let path = input["path"].as_str().unwrap_or_default();
            json!(if input["exact"] == true {
                draggy_agent::permissions::path_allowed(&rule, path)
            } else {
                draggy_agent::permissions::path_covers(&rule, path)
            })
        }
        "typedRules" => {
            let text = |key: &str| input[key].as_str().unwrap_or_default();
            json!(draggy_agent::permissions::typed_rules(
                text("kind"),
                text("text")
            ))
        }
        "rulesInWorktree" => {
            let effect = input["effect"].as_str().unwrap_or_default();
            let root = input["root"].as_str();
            let value = input["rule"].as_str().unwrap_or_default();
            let rules: Vec<_> = draggy_agent::permissions::rule_paths(root, effect, value)
                .into_iter()
                .map(|value| draggy_agent::permissions::PermissionRule {
                    effect: effect.to_owned(),
                    kind: "path".to_owned(),
                    value,
                    ..Default::default()
                })
                .collect();
            let worktree = input["worktree"].as_str().unwrap_or_default();
            draggy_agent::permissions::rules_in_worktree(&rules, worktree, root)
                .into_iter()
                .map(|rule| json!(rule.value))
                .collect()
        }
        "commandNamesBlocked" => {
            let named = draggy_agent::command_paths::paths_in_command(
                input["command"].as_str().unwrap_or_default(),
                input["folder"].as_str(),
                input["last"].as_str(),
                input["elsewhere"] == true,
            );
            let rule = input["rule"].as_str().unwrap_or_default();
            json!(
                draggy_agent::permissions::names_blocked(rule, &named)
                    || draggy_agent::permissions::takes_blocked(rule, &named)
            )
        }
        "modeNote" => json!(mode_change_note(
            input["previous"].as_str(),
            input["current"].as_str().unwrap_or_default()
        )),
        "runsOnHost" => json!(runs_on_host(
            mode(&input["mode"]),
            serde_json::from_value::<CommandSandbox>(input["place"].clone()).ok(),
            input["outside"] == true
        )),
        other => panic!("unknown permissions op {other}"),
    }
}

fn effort_setting(value: &Value) -> Effort {
    value
        .as_str()
        .and_then(Effort::from_name)
        .unwrap_or(EFFORT_DEFAULT)
}

fn level_of(value: &Value) -> Effort {
    effort_setting(value)
}

fn surface_of(value: &Value) -> Surface {
    if value.as_str() == Some("chat") {
        Surface::Chat
    } else {
        Surface::Code
    }
}

fn names_of(value: &Value) -> Option<Vec<String>> {
    serde_json::from_value(value.clone()).ok()
}

fn level_list(value: &Value) -> Option<Vec<Effort>> {
    value
        .as_array()
        .map(|items| items.iter().map(level_of).collect())
}

/// `subagentWorktree.json`: whether `run_subagent` offers and takes `worktree`, against `app/src/tools/subagent.ts`.
fn subagent_worktree(input: &Value) -> Value {
    let enabled = input["enabled"].as_bool().unwrap_or_default();
    match op(input) {
        "offered" => {
            let definition: ToolDefinition = serde_json::from_value(json!({
                "type": "function",
                "function": {
                    "name": "run_subagent",
                    "description": "",
                    "parameters": {"type": "object", "properties": {"task": {"type": "string"}}, "required": ["task"]},
                },
            }))
            .expect("a definition");
            let offered = draggy_agent::subagent::offer_worktree(definition, enabled);
            json!(
                offered.function.parameters["properties"]
                    .get("worktree")
                    .is_some()
            )
        }
        "wants" => json!(draggy_agent::subagent::wants_worktree(
            &input["args"],
            enabled
        )),
        "note" => json!(draggy_agent::subagent::worktree_note(field(
            input, "branch"
        ))),
        other => panic!("unknown subagentWorktree op {other}"),
    }
}

/// `soundText.json`: what a turn and a summary say about an attached sound, against `app/src/chat/soundRef.ts`.
fn sound_wire(input: &Value) -> Value {
    let message: Message = serde_json::from_value(input["message"].clone()).expect("message");
    match op(input) {
        "wire" => json!(to_wire_message_with_videos(&message, true, false, &[]).content),
        "summary" => json!(draggy_agent::compaction::render_transcript(
            &[message],
            None
        )),
        other => panic!("unknown soundText op {other}"),
    }
}

/// `videoHandle.json`: the line a turn carries for a video, against `app/src/tools/video.ts`.
fn video_handle(input: &Value) -> Value {
    let vision = input["vision"].as_bool().unwrap_or_default();
    match op(input) {
        "line" => {
            let video = &input["video"];
            let tracked = TrackedVideo {
                id: video["id"].as_str().unwrap_or_default().to_string(),
                hash: String::new(),
                name: video["name"].as_str().unwrap_or_default().to_string(),
                meta: serde_json::from_value::<Option<VideoMeta>>(video["meta"].clone())
                    .unwrap_or(None),
                segments: match &video["segments"] {
                    Value::Number(count) => {
                        Segments::Count(count.as_u64().unwrap_or_default() as usize)
                    }
                    Value::String(_) => Segments::Failed,
                    _ => Segments::Building,
                },
            };
            json!(video_handle_line(&tracked, vision))
        }
        "wire" => {
            let messages: Vec<Message> =
                serde_json::from_value(input["messages"].clone()).expect("messages");
            let videos = track_videos(&messages.iter().collect::<Vec<_>>());
            let index = input["index"].as_u64().unwrap_or_default() as usize;
            json!(to_wire_message_with_videos(&messages[index], vision, false, &videos).content)
        }
        other => panic!("unknown videoHandle op {other}"),
    }
}

/// `imageReference.json`: the picture index and the default strength, against `app/src/images/imageTracker.ts`.
fn image_reference(input: &Value) -> Value {
    match op(input) {
        "index" => {
            let images: Vec<TrackedImage> = input["images"]
                .as_array()
                .map(|items| {
                    items
                        .iter()
                        .map(|item| TrackedImage {
                            id: item["id"].as_str().unwrap_or_default().to_string(),
                            origin: if item["origin"] == "attached" {
                                ImageOrigin::Attached
                            } else {
                                ImageOrigin::Generated
                            },
                            label: item["label"].as_str().unwrap_or_default().to_string(),
                            width: item["width"].as_u64().map(|v| v as u32),
                            height: item["height"].as_u64().map(|v| v as u32),
                        })
                        .collect()
                })
                .unwrap_or_default();
            json!(image_index(&images))
        }
        "strength" => json!(reference_strength(
            flag(&input["hasReference"]),
            input["explicit"].as_f64()
        )),
        other => panic!("unknown imageReference op {other}"),
    }
}

/// `effort.json`: the rules that set the level a turn runs at, against `app/src/ai/effort.ts`.
fn effort_rules(input: &Value) -> Value {
    match op(input) {
        "effective" => {
            let supported = level_list(&input["supported"]);
            let result = effective_effort(EffortInput {
                asked: level_of(&input["asked"]),
                surface: surface_of(&input["mode"]),
                allow_max_in_chat: flag(&input["allowMaxInChat"]),
                can_think: input["canThink"].as_bool(),
                supported: supported.as_deref(),
                slow_blocks_thinking: flag(&input["slowBlocksThinking"]),
            });
            let mut out = json!({ "asked": result.asked.name(), "sent": result.sent.name() });
            if let Some(reason) = result.reason {
                out["reason"] = json!(reason.name());
            }
            out
        }
        "next" => json!(
            next_effort(
                level_of(&input["level"]),
                surface_of(&input["mode"]),
                flag(&input["allowMaxInChat"]),
            )
            .name()
        ),
        "clamp" => json!(
            clamp_effort(
                level_of(&input["level"]),
                &level_list(&input["supported"]).unwrap_or_default(),
            )
            .name()
        ),
        "supported" => json!(
            supported_efforts(names_of(&input["listed"]).as_deref())
                .map(|levels| levels.iter().map(|level| level.name()).collect::<Vec<_>>())
        ),
        "wire" => json!(effort_on_wire(
            level_of(&input["level"]),
            names_of(&input["listed"]).as_deref()
        )),
        "allowed" => json!(
            allowed_efforts(surface_of(&input["mode"]), flag(&input["allowMaxInChat"]))
                .iter()
                .map(|level| level.name())
                .collect::<Vec<_>>()
        ),
        "budget" => match local_budget(
            level_of(&input["level"]),
            input["numCtx"].as_u64().unwrap_or_default(),
        ) {
            Some(budget) => json!(budget),
            None => Value::Null,
        },
        "legacy" => input["value"]
            .as_str()
            .and_then(effort_from_legacy)
            .map_or(Value::Null, |level| json!(level.name())),
        other => panic!("unknown effort op {other}"),
    }
}

fn web(value: &Value) -> WebMode {
    match value.as_str() {
        Some("on") => WebMode::On,
        Some("off") => WebMode::Off,
        _ => WebMode::Auto,
    }
}

fn prompt_tools(value: &Value) -> Vec<PromptTool> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| PromptTool {
                    name: item["name"].as_str().unwrap_or_default().to_string(),
                    group: item["group"].as_str().unwrap_or_default().to_string(),
                    usage: item["usage"].as_str().unwrap_or_default().to_string(),
                    required: string_list(&item["required"]),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn prompt_skills(value: &Value) -> Vec<PromptSkill> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| PromptSkill {
                    id: item["id"].as_str().unwrap_or_default().to_string(),
                    name: item["name"].as_str().unwrap_or_default().to_string(),
                    description: item["description"].as_str().unwrap_or_default().to_string(),
                    model_invocable: item["modelInvocable"].as_bool(),
                })
                .collect()
        })
        .unwrap_or_default()
}

fn prompts(input: &Value) -> Value {
    match op(input) {
        "system" => {
            let settings = PromptSettings {
                effort: effort_setting(&input["settings"]["effort"]),
                allow_max_in_chat: false,
                web_mode: web(&input["settings"]["webMode"]),
                custom_instructions: string_list(&input["settings"]["customInstructions"]),
                project_instructions: optional(&input["settings"]["projectInstructions"])
                    .map(str::to_string),
            };
            let mode = PromptMode {
                native_tools: flag(&input["mode"]["nativeTools"]),
                native_thinking: flag(&input["mode"]["nativeThinking"]),
                scene_example: flag(&input["mode"]["sceneExample"]),
                no_limits: flag(&input["mode"]["noLimits"]),
                profile: match input["mode"]["profile"].as_str() {
                    Some("full") => Some(PromptProfile::Full),
                    Some("compact") => Some(PromptProfile::Compact),
                    _ => None,
                },
            };
            let environment = PromptEnvironment {
                has_folder: flag(&input["environment"]["hasFolder"]),
                project_root: optional(&input["environment"]["projectRoot"]).map(str::to_string),
                code_execution: flag(&input["environment"]["codeExecution"]),
                library_ready: flag(&input["environment"]["libraryReady"]),
                has_skills: flag(&input["environment"]["hasSkills"]),
                command_sandbox: match optional(&input["environment"]["commandSandbox"]) {
                    Some("vm") => Some(CommandSandbox::Vm),
                    Some("settingUp") => Some(CommandSandbox::SettingUp),
                    Some("notSetUp") => Some(CommandSandbox::NotSetUp),
                    Some("failed") => Some(CommandSandbox::Failed),
                    Some("unavailable") => Some(CommandSandbox::Unavailable),
                    Some("host") => Some(CommandSandbox::Host),
                    Some("mac") => Some(CommandSandbox::Mac),
                    _ => None,
                },
                no_sandbox: false,
                sandbox_network: flag(&input["environment"]["sandboxNetwork"]),
                sandbox_tools: string_list(&input["environment"]["sandboxTools"]),
                browser_absence: match &input["environment"]["browserAbsence"] {
                    Value::Null => None,
                    value => match value.as_str() {
                        Some("notSetUp") => Some(BrowserAbsence::NotSetUp),
                        Some("unavailable") => Some(BrowserAbsence::Unavailable),
                        _ => panic!("unknown browserAbsence {value}"),
                    },
                },
                drawing_scripts: flag(&input["environment"]["drawingScripts"]),
            };
            let tools = prompt_tools(&input["tools"]);
            let memory = match &input["memory"] {
                Value::Null => None,
                memory => Some(ProjectMemory {
                    path: memory["path"].as_str().unwrap_or_default().to_string(),
                    text: memory["text"].as_str().unwrap_or_default().to_string(),
                }),
            };
            let skills = prompt_skills(&input["skills"]);
            json!(build_system_prompt(&SystemPromptInput {
                settings: &settings,
                mode,
                environment: &environment,
                tools: &tools,
                date: input["date"].as_str().unwrap_or_default(),
                memory: memory.as_ref(),
                auto_memory: None,
                skills: &skills,
                model: input["model"].as_str(),
                cloud: None,
            }))
        }
        "time" => json!(current_time_note(
            input["time"].as_str().unwrap_or_default()
        )),
        "project" => json!(build_project_prompt(
            input["root"].as_str().unwrap_or_default()
        )),
        "voice" => {
            let cues = string_list(&input["cues"]);
            let cues: Vec<&str> = cues.iter().map(String::as_str).collect();
            let instructions = input["instructions"].as_str().unwrap_or_default();
            json!(build_voice_prompt(
                flag(&input["searchEnabled"]),
                &cues,
                instructions
            ))
        }
        "voiceSearch" => {
            let first_line = text(input).split('\n').next().unwrap_or_default();
            json!(voice_search_query(first_line))
        }
        other => panic!("unknown prompts op {other}"),
    }
}

fn profile(input: &Value) -> Value {
    let instance = match &input["instance"] {
        Value::Null => None,
        value => Some(InstanceProfile {
            kind: match value["kind"].as_str() {
                Some("local") => InstanceKind::Local,
                Some("account") => InstanceKind::Account,
                _ => InstanceKind::Cloud,
            },
            prompt_profile: match value["promptProfile"].as_str() {
                Some("auto") => Some(ProfileChoice::Auto),
                Some("compact") => Some(ProfileChoice::Compact),
                Some("full") => Some(ProfileChoice::Full),
                _ => None,
            },
        }),
    };
    let listed = match &input["listed"] {
        Value::Null => None,
        value => Some(ListedModel {
            id: value["id"].as_str().unwrap_or_default().to_string(),
            context_length: value["contextLength"].as_u64(),
        }),
    };
    let model = input["model"].as_str().unwrap_or_default();
    match prompt_profile_for(model, instance.as_ref(), listed.as_ref()) {
        PromptProfile::Compact => json!("compact"),
        PromptProfile::Full => json!("full"),
    }
}

fn partial_json(result: &PartialArgs) -> Value {
    let entries: Vec<Value> = result
        .entries
        .iter()
        .map(|e| {
            json!({
                "key": e.key,
                "value": e.value,
                "kind": if e.is_string { "string" } else { "json" },
                "open": e.open,
            })
        })
        .collect();
    json!({ "entries": entries, "invalid": result.invalid, "complete": result.complete })
}

/// Parses the text whole, then in two parts at every code-point split, and requires the same answer.
fn partial_args(input: &Value) -> Value {
    let raw = input["raw"].as_str().unwrap_or_default();
    let whole = parse_partial_args(raw);
    for (index, _) in raw.char_indices().skip(1) {
        let mut scanner = PartialArgsScanner::new();
        scanner.update(&raw[..index]);
        assert_eq!(
            scanner.update(raw),
            whole,
            "split at byte {index} of {raw:?}"
        );
    }
    partial_json(&whole)
}

fn field<'a>(input: &'a Value, key: &str) -> &'a str {
    input[key].as_str().unwrap_or_default()
}

fn checkpoint(value: &Value) -> ContextBase {
    ContextBase {
        tokens: value["tokens"].as_f64().unwrap_or_default(),
        chars: value["chars"].as_i64().unwrap_or_default(),
    }
}

fn fit_message(value: &Value) -> WireMessage {
    WireMessage {
        role: value["role"].as_str().unwrap_or_default().to_string(),
        content: value["content"].as_str().unwrap_or_default().to_string(),
        thinking: optional(&value["thinking"]).map(str::to_string),
        images: string_list(&value["images"]),
        pinned: value["pinned"].as_bool().unwrap_or_default(),
        tool_calls: value["tool_calls"]
            .as_array()
            .map(|calls| {
                calls
                    .iter()
                    .map(|call| ToolCall {
                        id: None,
                        name: call["function"]["name"]
                            .as_str()
                            .unwrap_or_default()
                            .to_string(),
                        arguments: call["function"]["arguments"].clone(),
                    })
                    .collect()
            })
            .unwrap_or_default(),
        ..WireMessage::default()
    }
}

fn context_fit(input: &Value) -> Value {
    let number = |key: &str| input[key].as_i64().unwrap_or_default();
    match op(input) {
        "charsPerToken" => json!(chars_per_token(
            input["checkpoint"]
                .is_object()
                .then(|| checkpoint(&input["checkpoint"]))
        )),
        "ratioFor" => {
            let mut ratios = LearnedRatios::default();
            for learned in input["learn"].as_array().into_iter().flatten() {
                ratios.learn(field(input, "model"), checkpoint(learned));
            }
            json!(ratios.ratio_for(field(input, "model")))
        }
        "windowFilled" => json!(window_filled(
            input["used"].as_f64().unwrap_or(0.0),
            input["window"].as_i64(),
        )),
        "readOverflow" => json!(read_overflow(field(input, "text"))),
        "shrinkText" => json!(shrink_text(field(input, "text"), number("keep") as usize)),
        "keepToolResults" => json!(keep_tool_results(&string_list(&input["results"]))),
        "fitWire" => {
            let mut wire: Vec<WireMessage> = input["wire"]
                .as_array()
                .into_iter()
                .flatten()
                .map(fit_message)
                .collect();
            let fitted = fit_wire(
                &mut wire,
                number("budget"),
                number("toolChars"),
                number("turnStart") as usize,
            );
            let kept: Vec<Value> = wire
                .iter()
                .map(|message| match &message.thinking {
                    Some(thinking) => {
                        json!({"role": message.role, "content": message.content, "thinking": thinking})
                    }
                    None => json!({"role": message.role, "content": message.content}),
                })
                .collect();
            json!({"fits": fitted.fits, "dropped": fitted.dropped, "changed": fitted.changed, "wire": kept})
        }
        other => panic!("unknown contextFit op {other}"),
    }
}

fn retry(input: &Value) -> Value {
    match op(input) {
        "classify" => json!(classify_turn_error(field(input, "text")).name()),
        "isTransient" => {
            let kind: TurnErrorKind =
                serde_json::from_value(input["kind"].clone()).expect("a known kind");
            json!(is_transient(kind))
        }
        other => panic!("unknown retry op {other}"),
    }
}

/// The case carries the strings the message needs, which the TypeScript runner checks against its translations.
fn engine_failure(input: &Value) -> Value {
    let strings = &input["strings"];
    let lookup = |key: &str| {
        strings[key]
            .as_str()
            .unwrap_or_else(|| panic!("the case has no string for {key}"))
            .to_owned()
    };
    json!(gateway_failure(
        &input["error"],
        &lookup,
        field(input, "page")
    ))
}
