use std::collections::VecDeque;

use serde_json::json;

use super::*;
use crate::permissions::PermissionMode;
use crate::tool_channel::FunctionDefinition;

fn tiers(weak: &str, medium: &str, strong: &str) -> TierModels {
    let named = |model: &str| (!model.is_empty()).then(|| model.to_string());
    TierModels {
        weak: named(weak),
        medium: named(medium),
        strong: named(strong),
    }
}

#[test]
fn groups_default_to_files_dedupe_and_refuse_unknown_names() {
    let read = |raw: Value| parse_subagent_groups(Some(&raw));
    assert_eq!(read(json!(null)), Some(vec!["files".to_string()]));
    assert_eq!(read(json!("  ")), Some(vec!["files".to_string()]));
    assert_eq!(
        read(json!(" Files, code,git,files ,")),
        Some(vec!["files".to_string(), "git".to_string()])
    );
    assert_eq!(read(json!("code")), Some(vec!["files".to_string()]));
    assert_eq!(read(json!(" , ")), Some(Vec::new()));
    assert_eq!(read(json!("files,agent")), None);
    assert_eq!(read(json!("browser")), None);
}

#[test]
fn a_tier_is_optional_but_must_name_a_tier() {
    assert_eq!(parse_subagent_tier(None), Ok(None));
    assert_eq!(parse_subagent_tier(Some(&json!(""))), Ok(None));
    assert_eq!(
        parse_subagent_tier(Some(&json!(" Strong "))),
        Ok(Some(SubagentTier::Strong))
    );
    assert_eq!(
        parse_subagent_tier(Some(&json!("huge"))),
        Err("TOOL ERROR (run_subagent): tier must be one of weak, medium, strong.".to_string())
    );
}

#[test]
fn a_local_tier_model_other_than_the_parent_falls_back_to_the_parent() {
    let models = tiers("other-local.gguf", "@cloud/fast", " ");
    let pick = |tier| subagent_model(&models, Some(tier), "parent.gguf");
    assert_eq!(pick(SubagentTier::Weak), "parent.gguf");
    assert_eq!(pick(SubagentTier::Medium), "@cloud/fast");
    assert_eq!(pick(SubagentTier::Strong), "parent.gguf");
    assert_eq!(subagent_model(&models, None, "parent.gguf"), "parent.gguf");
    let same = tiers("parent.gguf", "", "");
    assert_eq!(
        subagent_model(&same, Some(SubagentTier::Weak), "parent.gguf"),
        "parent.gguf"
    );
}

#[test]
fn limits_clamp_and_a_local_model_runs_one_child_at_a_time() {
    assert_eq!(subagent_limit(0), 1);
    assert_eq!(subagent_limit(9), 4);
    assert_eq!(subagent_slots(true, 3), 3);
    assert_eq!(subagent_slots(false, 3), 1);
    assert_eq!(subagent_turn_cap(None), None);
    assert_eq!(subagent_turn_cap(Some(1)), Some(4));
    assert_eq!(subagent_turn_cap(Some(40)), Some(32));
    assert_eq!(SubagentSettings::default().concurrency, 2);
    assert!(SubagentSettings::default().enabled);
}

#[test]
fn a_label_collapses_space_and_falls_back_to_the_task_start() {
    assert_eq!(
        run_label(Some(&json!(" Find \n readers ")), "x"),
        "Find readers"
    );
    let task = format!("Look  at\tthis {}", "y".repeat(80));
    let label = run_label(None, &task);
    assert_eq!(utf16_len(&label), 60);
    assert!(label.starts_with("Look at this yyy"));
}

#[test]
fn a_long_summary_keeps_its_start_and_says_it_was_cut() {
    assert_eq!(cap_summary("  short  "), "short");
    let long = "é".repeat(MAX_SUMMARY_UNITS + 10);
    let capped = cap_summary(&long);
    assert!(capped.ends_with("\n[summary cut]"));
    assert_eq!(
        utf16_len(&capped),
        MAX_SUMMARY_UNITS + utf16_len(SUMMARY_CUT)
    );
}

#[test]
fn nested_outputs_keep_their_tail() {
    let long = format!("head{}", "z".repeat(NESTED_OUTPUT_UNITS));
    let steps = cap_nested_steps(vec![SearchStep {
        kind: "command".to_string(),
        stdout: Some(long.clone()),
        stderr: Some("short".to_string()),
        file_content: Some(long.clone()),
        content: Some(long),
        ..SearchStep::default()
    }]);
    let step = &steps[0];
    for value in [&step.stdout, &step.file_content, &step.content] {
        let text = value.as_deref().unwrap_or_default();
        assert_eq!(utf16_len(text), NESTED_OUTPUT_UNITS);
        assert!(!text.starts_with("head"));
    }
    assert_eq!(step.stderr.as_deref(), Some("short"));
}

fn spawn_definition() -> ToolDefinition {
    ToolDefinition {
        kind: "function".to_string(),
        function: FunctionDefinition {
            name: RUN_SUBAGENT.to_string(),
            description: String::new(),
            parameters: json!({"type": "object", "properties": {"task": {"type": "string"}}, "required": ["task"]}),
        },
    }
}

#[test]
fn tier_is_offered_only_when_some_tier_runs_another_model() {
    let plain = offer_tier(spawn_definition(), &tiers("parent", "", ""), "parent");
    assert!(
        plain.function.parameters["properties"]
            .get("tier")
            .is_none()
    );
    let offered = offer_tier(spawn_definition(), &tiers("", "@cloud/big", ""), "parent");
    let tier = &offered.function.parameters["properties"]["tier"];
    assert_eq!(tier["enum"], json!(["weak", "medium", "strong"]));
    let mut other = spawn_definition();
    other.function.name = "read_file".to_string();
    let untouched = offer_tier(other.clone(), &tiers("", "@cloud/big", ""), "parent");
    assert_eq!(untouched, other);
}

#[test]
fn spawn_arguments_are_read_in_the_reference_order() {
    let config = SubagentConfig::default();
    let read = |args: Value, config: &SubagentConfig, hosted: bool| {
        read_spawn(&args, config, hosted.then_some(())).map(|(request, _)| request)
    };
    let request = read(
        json!({"task": " Find it ", "allow_edits": "true", "tier": "weak"}),
        &config,
        true,
    )
    .expect("a clean call reads");
    assert_eq!(request.task, "Find it");
    assert_eq!(request.label, "Find it");
    assert_eq!(request.groups, ["files"]);
    assert!(request.allow_edits);
    assert_eq!(request.tier, Some(SubagentTier::Weak));
    let refusal = |args: Value, config: &SubagentConfig, hosted: bool| {
        read(args, config, hosted).unwrap_err()
    };
    assert!(refusal(json!({}), &config, true).contains("missing required argument(s): task"));
    assert!(
        refusal(json!({"task": "x", "tools": "nope"}), &config, true)
            .contains("tools must be a comma list")
    );
    assert!(refusal(json!({"task": "x"}), &config, false).contains("not available in this turn"));
    let child = SubagentConfig {
        depth: 1,
        ..SubagentConfig::default()
    };
    assert!(refusal(json!({"task": "x"}), &child, true).contains("not enabled right now"));
    let off = SubagentConfig {
        settings: SubagentSettings {
            enabled: false,
            ..SubagentSettings::default()
        },
        ..SubagentConfig::default()
    };
    assert!(refusal(json!({"task": "x"}), &off, true).contains("turned off in settings"));
    let narrowed = SubagentConfig {
        allowed_groups: Some(vec!["files".to_string()]),
        ..SubagentConfig::default()
    };
    assert!(refusal(json!({"task": "x"}), &narrowed, true).contains("not available here"));
}

fn request(groups: &[&str]) -> SpawnRequest {
    SpawnRequest {
        task: "t".to_string(),
        label: "t".to_string(),
        groups: groups.iter().map(|group| group.to_string()).collect(),
        allow_edits: false,
        tier: None,
        worktree: false,
    }
}

#[test]
fn admission_checks_the_cap_open_groups_and_budget_before_counting() {
    let capped = SubagentConfig {
        settings: SubagentSettings {
            turn_limit: Some(4),
            ..SubagentSettings::default()
        },
        open_groups: ["files", "git", "shell"].map(String::from).to_vec(),
        ..SubagentConfig::default()
    };
    let mut no_budget = |_: &str| None;
    let mut started = 4;
    let refused = admit_child(
        &request(&["files"]),
        &capped,
        false,
        "m",
        &mut started,
        &mut no_budget,
    );
    assert!(refused.unwrap_err().contains("already started 4 subagents"));
    let mut started = 0;
    let closed = admit_child(
        &request(&["files", "web", "external"]),
        &capped,
        false,
        "m",
        &mut started,
        &mut no_budget,
    );
    assert!(
        closed
            .unwrap_err()
            .contains("no web or external tools enabled right now")
    );
    let mut over = |_: &str| Some("Over.".to_string());
    let budget = admit_child(
        &request(&["files"]),
        &capped,
        false,
        "m",
        &mut started,
        &mut over,
    );
    assert_eq!(
        budget.unwrap_err(),
        "TOOL ERROR (run_subagent): Over. The subagent was not started."
    );
    assert_eq!(started, 0);
    let narrowed = SubagentConfig {
        allowed_groups: Some(vec!["agent".to_string(), "git".to_string()]),
        ..capped.clone()
    };
    let empty = admit_child(
        &request(&["files"]),
        &narrowed,
        false,
        "m",
        &mut started,
        &mut no_budget,
    );
    assert!(empty.unwrap_err().contains("None of the tool groups"));
    assert_eq!(started, 0);
    let mut unlimited = 1000;
    let uncapped = SubagentConfig {
        settings: SubagentSettings::default(),
        ..capped
    };
    let open = admit_child(
        &request(&["files"]),
        &uncapped,
        false,
        "m",
        &mut unlimited,
        &mut no_budget,
    );
    assert!(open.is_ok());
    let admitted = admit_child(
        &request(&["files", "git"]),
        &narrowed,
        false,
        "m",
        &mut started,
        &mut no_budget,
    );
    assert_eq!(admitted, Ok((vec!["git".to_string()], "m".to_string())));
    assert_eq!(started, 1);
}

#[test]
fn a_child_that_may_not_edit_is_refused_the_shell() {
    let config = SubagentConfig {
        open_groups: vec!["files".to_string(), "shell".to_string()],
        ..SubagentConfig::default()
    };
    let mut started = 0;
    let mut admit = |request: &SpawnRequest, plan_mode: bool| {
        admit_child(request, &config, plan_mode, "m", &mut started, &mut |_| {
            None
        })
    };
    let mut asked = request(&["files", "shell"]);
    let refused = admit(&asked, false).unwrap_err();
    assert!(refused.contains("shell needs allow_edits: true"));
    let planning = admit(&asked, true).unwrap_err();
    assert!(planning.contains("plan mode runs no commands"));
    asked.allow_edits = true;
    assert!(admit(&asked, false).is_ok());
}

#[test]
fn the_slot_queue_overlaps_readers_and_runs_an_editor_alone() {
    let mut slots = SlotScheduler::new();
    let (first, started) = slots.enqueue(true, 2);
    assert_eq!(started, [first]);
    let (second, started) = slots.enqueue(true, 2);
    assert_eq!(started, [second]);
    let (third, started) = slots.enqueue(true, 2);
    assert!(started.is_empty());
    // An editor waits for the readers ahead of it, and the head of the line blocks the reader behind it.
    let (editor, started) = slots.enqueue(false, 2);
    assert!(started.is_empty());
    let (reader, _) = slots.enqueue(true, 2);
    assert_eq!(slots.release(first), [third]);
    // Releasing the same id twice does nothing and does not start an extra child.
    assert!(slots.release(first).is_empty());
    assert!(slots.release(second).is_empty());
    assert_eq!(slots.release(third), [editor]);
    assert_eq!(slots.running(), 1);
    assert_eq!(slots.waiting(), 1);
    assert_eq!(slots.release(editor), [reader]);
}

#[test]
fn a_waiter_keeps_the_limit_it_queued_under() {
    let mut slots = SlotScheduler::new();
    let (first, _) = slots.enqueue(true, 1);
    let (later, started) = slots.enqueue(true, 1);
    assert!(started.is_empty());
    // A later child with a higher limit still waits behind the head of the line.
    let (wider, started) = slots.enqueue(true, 3);
    assert!(started.is_empty());
    assert_eq!(slots.release(first), [later, wider]);
}

#[test]
fn stopping_a_queued_child_unblocks_the_ones_behind_it() {
    let mut slots = SlotScheduler::new();
    let (reader, _) = slots.enqueue(true, 2);
    let (editor, started) = slots.enqueue(false, 2);
    assert!(started.is_empty());
    let (behind, started) = slots.enqueue(true, 2);
    assert!(started.is_empty());
    assert_eq!(slots.cancel(editor), (CancelOutcome::Removed, vec![behind]));
    assert_eq!(slots.cancel(editor), (CancelOutcome::Unknown, Vec::new()));
    assert_eq!(slots.cancel(reader), (CancelOutcome::Running, Vec::new()));
    assert_eq!(slots.running(), 2);
}

#[test]
fn the_inbox_takes_messages_once_for_a_running_child_only() {
    let mut inbox = SubagentInbox::new();
    assert_eq!(inbox.push("s1", "early"), None);
    inbox.open("s1");
    assert_eq!(inbox.push("s1", "   "), None);
    assert_eq!(inbox.push("s1", " one "), Some(vec!["one".to_string()]));
    assert_eq!(
        inbox.push("s1", "two"),
        Some(vec!["one".to_string(), "two".to_string()])
    );
    assert_eq!(inbox.pending("s1"), ["one", "two"]);
    assert_eq!(
        inbox.take("s1"),
        (vec!["one".to_string(), "two".to_string()], true)
    );
    assert_eq!(inbox.take("s1"), (Vec::new(), false));
    inbox.push("s1", "unread");
    assert!(inbox.close("s1"));
    assert!(!inbox.close("s1"));
    assert_eq!(inbox.push("s1", "late"), None);
}

/// One scripted child turn: what it answers and which messages arrive after it.
struct Scripted {
    result: Result<AgentResult, TurnError>,
    late: Vec<String>,
}

#[derive(Default)]
struct ScriptedTurns {
    turns: VecDeque<Scripted>,
    late: Vec<String>,
    conversations: Vec<Vec<(String, String)>>,
    check_budget: VecDeque<Option<String>>,
    pass_budget: Vec<(String, Vec<GenerationMetrics>)>,
    ids: u32,
}

impl ChildTurns for ScriptedTurns {
    fn run_turn(
        &mut self,
        turn: ChildTurn<'_>,
        on_steps: &mut dyn FnMut(&[SearchStep]),
    ) -> Result<AgentResult, TurnError> {
        self.conversations.push(
            turn.conversation
                .iter()
                .map(|message| (message.role.clone(), message.content.clone()))
                .collect(),
        );
        let scripted = self.turns.pop_front().expect("a scripted child turn");
        if let Ok(result) = &scripted.result {
            on_steps(&result.steps);
        }
        self.late = scripted.late;
        scripted.result
    }

    fn take_messages(&mut self) -> Vec<String> {
        std::mem::take(&mut self.late)
    }

    fn check_budget(&mut self, _model: &str) -> Option<String> {
        self.check_budget.pop_front().flatten()
    }

    fn pass_budget(&mut self, model: &str, spent: &[GenerationMetrics]) -> Option<String> {
        self.pass_budget.push((model.to_string(), spent.to_vec()));
        None
    }

    fn next_id(&mut self) -> String {
        self.ids += 1;
        format!("c{}", self.ids)
    }
}

fn answer(text: &str, tools: &[(&str, u32)]) -> AgentResult {
    AgentResult {
        content: text.to_string(),
        text_content: text.to_string(),
        steps: vec![settled_step("x".to_string(), "text", text)],
        tool_calls: tools
            .iter()
            .map(|(name, count)| (name.to_string(), *count))
            .collect(),
        metrics: Some(GenerationMetrics {
            prompt_tokens: 100.0,
            response_tokens: 10.0,
            model: "parent".to_string(),
            ..GenerationMetrics::default()
        }),
        ..AgentResult::default()
    }
}

fn spec() -> ChildRunSpec {
    ChildRunSpec {
        step_id: "s1".to_string(),
        task: "Find it".to_string(),
        label: "Find it".to_string(),
        groups: vec!["files".to_string()],
        read_only: true,
        read_only_tools: true,
        model: "parent".to_string(),
        parent_model: "parent".to_string(),
        slots: 1,
        loop_limit: MAX_SUBAGENT_LOOPS,
        permission: Permission {
            mode: PermissionMode::Ask,
            grants: Vec::new(),
            rules: Vec::new(),
            host_commands: false,
            rater: None,
        },
        cancel: CancelSignal::new(),
        worktree: false,
        parent_spent: ParentSpend::new(Some(GenerationMetrics {
            prompt_tokens: 50.0,
            model: "parent".to_string(),
            ..GenerationMetrics::default()
        })),
    }
}

fn drive(turns: &mut ScriptedTurns, spec: &ChildRunSpec) -> (ChildRunResult, Vec<SubagentUpdate>) {
    let mut updates = Vec::new();
    let result = run_child_loop(spec, turns, &mut |update| updates.push(update));
    (result, updates)
}

#[test]
fn a_child_answers_from_a_fresh_context_and_counts_its_calls() {
    let mut turns = ScriptedTurns::default();
    turns.turns.push_back(Scripted {
        result: Ok(answer("Found it.", &[("read_file", 2)])),
        late: Vec::new(),
    });
    let (result, updates) = drive(&mut turns, &spec());
    let [first] = turns.conversations.as_slice() else {
        panic!("one turn: {:?}", turns.conversations);
    };
    let [(role, task)] = first.as_slice() else {
        panic!("one message: {first:?}");
    };
    assert_eq!(role, "user");
    assert!(task.starts_with("Find it\n\n"));
    assert!(task.contains("up to 4000 characters"));
    assert!(task.contains("You cannot change files or run commands."));
    let editing = ChildRunSpec {
        read_only_tools: false,
        ..spec()
    };
    assert!(!child_task(&editing).contains("cannot change files"));
    assert_eq!(updates[0], SubagentUpdate::Started);
    assert_eq!(result.status, SubagentStatus::Done);
    assert_eq!(result.summary, "Found it.");
    assert_eq!(result.reply, None);
    assert_eq!(result.tool_count, 2);
    assert_eq!(result.metrics.len(), 1);
    assert_eq!(spec().child_config().depth, 1);
}

#[test]
fn a_late_message_gets_one_more_turn_with_the_whole_exchange() {
    let mut turns = ScriptedTurns::default();
    turns.turns.push_back(Scripted {
        result: Ok(answer("First.", &[("read_file", 1)])),
        late: vec!["Also check B".to_string()],
    });
    turns.turns.push_back(Scripted {
        result: Ok(answer("B is fine.", &[("read_file", 1)])),
        late: Vec::new(),
    });
    let (result, _) = drive(&mut turns, &spec());
    let roles: Vec<&str> = turns.conversations[1]
        .iter()
        .map(|(role, _)| role.as_str())
        .collect();
    assert_eq!(roles, ["user", "assistant", "user"]);
    assert_eq!(turns.conversations[1][2].1, "Also check B");
    assert_eq!(result.summary, "B is fine.");
    assert_eq!(result.tool_count, 2);
    let kinds: Vec<&str> = result.steps.iter().map(|step| step.kind.as_str()).collect();
    assert_eq!(kinds, ["text", "text", "steer", "text"]);
    // The follow-up was priced with the parent's spend plus the child's first turn on the same model.
    assert_eq!(turns.pass_budget[0].1[0].prompt_tokens, 150.0);
}

#[test]
fn a_child_is_priced_with_what_its_sibling_spent() {
    let first = spec();
    let sibling = ChildRunSpec {
        parent_spent: first.parent_spent.clone(),
        ..spec()
    };
    let mut turns = ScriptedTurns::default();
    for late in [vec![], vec!["More".to_string()], vec![]] {
        turns.turns.push_back(Scripted {
            result: Ok(answer("Done.", &[])),
            late,
        });
    }
    drive(&mut turns, &sibling);
    drive(&mut turns, &first);
    assert_eq!(turns.pass_budget[0].1[0].prompt_tokens, 250.0);
}

#[test]
fn a_late_message_past_the_budget_is_left_unanswered() {
    let mut turns = ScriptedTurns::default();
    turns.turns.push_back(Scripted {
        result: Ok(answer("First.", &[])),
        late: vec!["More".to_string()],
    });
    turns
        .check_budget
        .push_back(Some("Budget reached.".to_string()));
    let (result, _) = drive(&mut turns, &spec());
    assert_eq!(turns.conversations.len(), 1);
    assert_eq!(result.status, SubagentStatus::Done);
    assert_eq!(
        result.summary,
        "First.\n\nBudget reached. The subagent did not answer the message sent to it."
    );
    assert_eq!(result.reply.as_deref(), Some("First."));
}

#[test]
fn a_budget_stop_inside_the_child_fails_it_and_takes_no_message() {
    let mut turns = ScriptedTurns::default();
    let mut stopped = answer("Partial.", &[]);
    stopped.budget_stop = Some("Limit hit.".to_string());
    turns.turns.push_back(Scripted {
        result: Ok(stopped),
        late: vec!["unread".to_string()],
    });
    let (result, _) = drive(&mut turns, &spec());
    assert_eq!(result.status, SubagentStatus::Failed);
    assert_eq!(
        result.summary,
        "The subagent stopped before it finished. Limit hit.\n\nPartial."
    );
    assert_eq!(turns.late, ["unread"]);
}

#[test]
fn a_long_answer_is_cut_for_the_parent_and_kept_whole_on_the_card() {
    let mut turns = ScriptedTurns::default();
    let long = "w".repeat(MAX_SUMMARY_UNITS + 1);
    turns.turns.push_back(Scripted {
        result: Ok(answer(&long, &[])),
        late: Vec::new(),
    });
    let (result, _) = drive(&mut turns, &spec());
    assert!(result.summary.ends_with("[summary cut]"));
    assert_eq!(result.reply.as_deref(), Some(long.as_str()));
}

#[test]
fn a_failed_or_stopped_turn_reads_as_such() {
    let mut turns = ScriptedTurns::default();
    turns.turns.push_back(Scripted {
        result: Err(TurnError::Model("engine gone".to_string())),
        late: Vec::new(),
    });
    let (result, _) = drive(&mut turns, &spec());
    assert_eq!(result.status, SubagentStatus::Failed);
    assert!(result.summary.starts_with("The subagent failed: "));
    let stopped = spec();
    stopped.cancel.abort();
    turns.turns.push_back(Scripted {
        result: Err(TurnError::Model("aborted".to_string())),
        late: Vec::new(),
    });
    let (result, _) = drive(&mut turns, &stopped);
    assert_eq!(result.status, SubagentStatus::Stopped);
    assert_eq!(result.summary, "The subagent was stopped.");
    let mut empty = answer("", &[]);
    empty.aborted = true;
    turns.turns.push_back(Scripted {
        result: Ok(empty),
        late: Vec::new(),
    });
    let (result, _) = drive(&mut turns, &spec());
    assert_eq!(result.status, SubagentStatus::Stopped);
    assert_eq!(result.summary, "The subagent was stopped.");
}

#[test]
fn a_child_that_fails_later_keeps_the_calls_it_made() {
    let mut turns = ScriptedTurns::default();
    turns.turns.push_back(Scripted {
        result: Ok(answer("First.", &[("read_file", 3)])),
        late: vec!["More".to_string()],
    });
    turns.turns.push_back(Scripted {
        result: Err(TurnError::Model("engine gone".to_string())),
        late: Vec::new(),
    });
    let (result, _) = drive(&mut turns, &spec());
    assert_eq!(result.status, SubagentStatus::Failed);
    assert_eq!(result.tool_count, 3);
}

#[test]
fn the_parent_reads_the_status_and_call_count() {
    assert_eq!(
        tool_result(SubagentStatus::Done, 1, "ok"),
        "TOOL RESULT (run_subagent): Subagent done after 1 tool call.\nok"
    );
    assert_eq!(
        tool_result(SubagentStatus::Failed, 0, "no"),
        "TOOL RESULT (run_subagent): Subagent failed after 0 tool calls.\nno"
    );
}
