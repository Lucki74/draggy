//! The budget under the "core" runtime, end to end: Rust checks before a send and before each later pass, prices
//! each turn and its children, saves their rows and puts the cost on the reply, as `taskManager.ts` does on "web".

use draggy_agent::budget::{BudgetLimits, BudgetSettings, ProviderInstance};
use draggy_providers::cost::PriceTable;
use draggy_storage::{Metric, MetricInput};

use super::super::super::spend::Prices;
use super::super::super::tests::frame;
use super::*;

/// One request of the scripted model costs 15000 micro-dollars: 12 prompt and 3 output tokens at $1000 per million.
const PASS: i64 = 15_000;
/// The turns' clock: 2026-07-15 12:00 UTC, far from midnight in the zone below, so no run crosses a day.
pub(super) const NOON: f64 = 1_784_116_800_000.0;

/// A price table as the app's refresher writes it, tier sizes as floats.
const REFRESHED: &str = r#"{"version":1,"generatedAt":"2026-12-01","providers":{"openai":{
    "model":{"inputPerM":1000.0,"outputPerM":1000.0,"tiers":[{"aboveInputTokens":1000000.0,"inputPerM":2000.0}]},
    "cheap":{"inputPerM":100.0,"outputPerM":100.0}}}}"#;

/// Prices and providers for the scripted model, the model a "weak" child runs, and a fixed clock in UTC.
pub(super) struct TestMoney {
    pub table: Option<Arc<PriceTable>>,
    pub weak: Option<String>,
}

impl Default for TestMoney {
    fn default() -> Self {
        Self {
            table: serde_json::from_str(REFRESHED).ok().map(Arc::new),
            weak: None,
        }
    }
}

impl Prices for TestMoney {
    fn table(&self) -> Option<Arc<PriceTable>> {
        self.table.clone()
    }

    fn instances(&self) -> Vec<ProviderInstance> {
        vec![ProviderInstance {
            id: "scripted".to_owned(),
            r#type: Some("openai".to_owned()),
            kind: Some("cloud".to_owned()),
            label: Some("Scripted".to_owned()),
        }]
    }

    fn now(&self) -> f64 {
        NOON
    }

    fn local_offset(&self, _at: f64) -> Option<f64> {
        Some(0.0)
    }
}

/// A harness whose project holds `notes.txt`, which a tool pass reads.
fn harness_with(answers: Vec<Answer>, money: TestMoney) -> Harness {
    let harness = Harness::assemble_with(
        answers,
        Waits::default(),
        None,
        false,
        Arc::new(money),
        |_| None,
        None,
    );
    std::fs::write(harness.folder.path().join("notes.txt"), "notes").expect("notes");
    harness
}

impl Harness {
    /// The window's view with a daily cap over every provider.
    fn cap(&self, daily_micros: f64) {
        self.cap_in(daily_micros, strings());
    }

    /// The window's view with a daily cap, in the words of the window's language.
    fn cap_in(&self, daily_micros: f64, strings: BTreeMap<String, String>) {
        let view = HostView {
            model: Some(MODEL.to_owned()),
            workspace_id: "ws".to_owned(),
            cloud_models: [MODEL.to_owned()].into(),
            strings,
            budgets: Some(BudgetSettings {
                enabled: true,
                global: Some(BudgetLimits {
                    daily_micros: Some(daily_micros),
                    monthly_micros: None,
                }),
                providers: None,
            }),
            ..HostView::default()
        };
        self.run(TaskCommand::Configure { view });
    }

    /// A billed turn saved earlier today.
    fn spent_before(&self, micros: i64) {
        let row = MetricInput {
            recorded_at: NOON,
            model: MODEL.to_owned(),
            provider_id: Some("scripted".to_owned()),
            kind: Some("billed".to_owned()),
            cost_micros: Some(micros),
            ..MetricInput::default()
        };
        self.storage.record_metric(&row).expect("saved");
    }

    fn rows(&self) -> Vec<Metric> {
        let mut rows = self.storage.list_metrics(0.0).expect("rows");
        rows.reverse();
        rows
    }

    fn reply_cost(&self) -> Option<Value> {
        self.reply()
            .metrics
            .and_then(|metrics| metrics.get("cost").cloned())
    }
}

/// A call to one tool that reports what the request used, as a cloud model does.
fn paid_call(id: &str, name: &str, args: &Value) -> Answer {
    Answer::Stream(vec![
        frame(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [
            {"index": 0, "id": id, "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}}]})),
        frame(
            &json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}],
            "usage": {"prompt_tokens": 12, "completion_tokens": 3}}),
        ),
        "data: [DONE]\n\n".to_owned(),
    ])
}

fn read_call() -> Answer {
    paid_call("c1", "read_file", &json!({"path": "notes.txt"}))
}

fn child_call(task: &str) -> Answer {
    paid_call(
        "c1",
        "run_subagent",
        &json!({"task": task, "label": task, "allow_edits": false, "tier": "weak"}),
    )
}

fn failed_with(harness: &Harness, text: &str) {
    let reply = harness.reply();
    assert_eq!(reply.failed, Some(true));
    assert_eq!(reply.error.as_deref(), Some(text));
    assert_eq!(reply.error_kind.as_deref(), Some("budget"));
}

#[test]
fn a_send_over_the_limit_fails_before_the_window_or_the_model_is_asked() {
    let harness = harness_with(Vec::new(), TestMoney::default());
    harness.cap(20_000.0);
    harness.spent_before(20_000);
    harness.send("Hello");
    harness.ended(1);
    failed_with(
        &harness,
        "Budget reached: $0.02 of $0.02 daily limit spent.",
    );
    assert!(harness.window.asked.lock().unwrap().is_empty());
    assert!(harness.gateway.bodies().is_empty());
    assert_eq!(harness.rows().len(), 1);
}

#[test]
fn a_limit_of_zero_stops_the_first_paid_send() {
    let harness = harness_with(Vec::new(), TestMoney::default());
    harness.cap(0.0);
    harness.send("Hello");
    harness.ended(1);
    failed_with(
        &harness,
        "Budget reached: $0.00 of $0.00 daily limit spent.",
    );
    assert!(harness.gateway.bodies().is_empty());
}

#[test]
fn a_pass_that_spends_the_rest_stops_the_turn_before_the_next_and_saves_its_row() {
    let answers = vec![read_call()];
    let harness = harness_with(answers, TestMoney::default());
    harness.cap(20_000.0);
    harness.spent_before(10_000);
    harness.send("Build it");
    harness.ended(1);
    harness.settled();
    // 10000 saved and 15000 this turn: the second request is never sent.
    failed_with(
        &harness,
        "Budget reached: $0.03 of $0.02 daily limit spent.",
    );
    assert_eq!(harness.gateway.bodies().len(), 1);
    let reply = harness.reply();
    assert!(
        reply.tool_results.is_some(),
        "the reply keeps its tool output"
    );
    let rows = harness.rows();
    let row = rows.last().expect("the turn's row");
    assert_eq!(
        (
            row.model.as_str(),
            row.kind.as_deref(),
            row.cost_micros,
            row.aborted
        ),
        (MODEL, Some("billed"), Some(PASS), false)
    );
    assert_eq!(harness.reply_cost().expect("cost")["costMicros"], PASS);
}

#[test]
fn continue_anyway_runs_every_pass_and_still_refuses_a_child() {
    let answers = vec![read_call()];
    let harness = harness_with(answers, TestMoney::default());
    harness.cap(20_000.0);
    harness.spent_before(10_000);
    harness.send("Build it");
    harness.ended(1);
    harness.settled();
    harness.gateway.extend(vec![
        read_call(),
        child_call("Look around"),
        text_reply("Done anyway."),
    ]);
    harness.run(TaskCommand::Regenerate {
        chat_id: CHAT.to_owned(),
        index: None,
    });
    harness.ended(2);
    harness.settled();
    let reply = harness.reply();
    assert_eq!(reply.failed, None, "{:?}", reply.error);
    assert_eq!(reply.text_content.as_deref(), Some("Done anyway."));
    assert_eq!(harness.gateway.bodies().len(), 4);
    let last = harness.gateway.bodies().last().cloned().expect("a body");
    assert!(
        last.to_string().contains(
            "Budget reached: $0.03 of $0.02 daily limit spent. The subagent was not started."
        ),
        "{last}"
    );
}

#[test]
fn a_finished_turn_saves_its_priced_row_and_shows_its_cost() {
    let harness = harness_with(vec![text_reply("Hi.")], TestMoney::default());
    harness.send("Hello");
    harness.ended(1);
    let rows = harness.rows();
    assert_eq!(rows.len(), 1);
    let row = &rows[0];
    assert_eq!(
        (
            row.provider_id.as_deref(),
            row.cost_micros,
            row.cost_source.as_deref(),
            row.price_updated_at.as_deref(),
            row.loops,
        ),
        (
            Some("scripted"),
            Some(PASS),
            // The scripted stream sends totals with no split, which the gateway reads as an estimate.
            Some("estimated"),
            Some("2026-12-01"),
            1.0
        )
    );
    let cost = harness.reply_cost().expect("cost");
    assert_eq!(
        (cost["kind"].clone(), cost["costMicros"].clone()),
        (json!("billed"), json!(PASS))
    );
}

#[test]
fn a_child_on_another_model_gets_its_own_row_and_joins_the_reply_s_cost() {
    let money = TestMoney {
        weak: Some("@scripted/cheap".to_owned()),
        ..TestMoney::default()
    };
    let answers = vec![child_call("Child task"), text_reply("All done.")];
    let harness = harness_with(answers, money);
    let _ = harness
        .gateway
        .clone()
        .with_route("Child task", vec![text_reply("Child answer.")]);
    harness.send("Hello");
    harness.ended(1);
    let rows = harness.rows();
    let child = rows
        .iter()
        .find(|row| row.model == "@scripted/cheap")
        .expect("child row");
    // 12 and 3 tokens at $100 per million.
    assert_eq!(
        (child.cost_micros, child.task_ms, child.loops),
        // The store keeps at least one loop, for the window's rows too.
        (Some(1_500), 0.0, 1.0)
    );
    let parent = rows
        .iter()
        .find(|row| row.model == MODEL)
        .expect("parent row");
    let own = parent.cost_micros.expect("priced");
    assert_eq!(
        harness.reply_cost().expect("cost")["costMicros"],
        own + 1_500
    );
}

#[test]
fn a_child_s_saved_row_counts_at_the_parent_s_next_pass() {
    let money = TestMoney {
        weak: Some("@scripted/cheap".to_owned()),
        ..TestMoney::default()
    };
    let answers = vec![child_call("Child task")];
    let harness = harness_with(answers, money);
    let _ = harness
        .gateway
        .clone()
        .with_route("Child task", vec![text_reply("Child answer.")]);
    // The parent's 15000 alone stays under the cap; with the child's 1500 it does not.
    harness.cap(16_000.0);
    harness.send("Hello");
    harness.ended(1);
    failed_with(
        &harness,
        "Budget reached: $0.02 of $0.02 daily limit spent.",
    );
    assert_eq!(
        harness.gateway.bodies().len(),
        2,
        "the parent's second request is never sent"
    );
}

#[test]
fn a_turn_with_no_known_price_is_saved_unpriced_and_never_stopped() {
    let money = TestMoney {
        table: None,
        ..TestMoney::default()
    };
    let harness = harness_with(vec![read_call(), text_reply("Done.")], money);
    harness.cap(1.0);
    harness.send("Build it");
    harness.ended(1);
    assert_eq!(harness.reply().text_content.as_deref(), Some("Done."));
    assert_eq!(harness.gateway.bodies().len(), 2);
    let rows = harness.rows();
    assert_eq!(
        (
            rows[0].kind.as_deref(),
            rows[0].cost_micros,
            rows[0].cost_source.as_deref()
        ),
        (Some("billed"), None, Some("unknown"))
    );
}

#[test]
fn a_turn_stopped_mid_pass_saves_its_row_and_shows_no_cost() {
    let harness = harness_with(
        vec![Answer::Writing(vec![text_delta("Half")])],
        TestMoney::default(),
    );
    harness.send("Hello");
    // A pass stopped before its first word was read has nothing to count and saves no row, so the stop waits for it.
    let shows_half = |steps: &[SearchStep]| {
        steps.iter().any(|step| {
            step.kind == "text"
                && step
                    .content
                    .as_deref()
                    .is_some_and(|text| text.contains("Half"))
        })
    };
    harness.until("the reply shows its first word", |harness| {
        harness
            .kept
            .agent
            .lock()
            .unwrap()
            .iter()
            .any(|event| match &event.body {
                EventBody::Steps { steps } | EventBody::Patch { steps, .. } => shows_half(steps),
                _ => false,
            })
    });
    harness.run(TaskCommand::Stop {
        chat_id: CHAT.to_owned(),
    });
    harness.ended(1);
    // The stop ends the turn at once; its run saves the row when it returns.
    harness.until("the stopped turn's row was saved", |harness| {
        !harness.rows().is_empty()
    });
    let rows = harness.rows();
    assert_eq!(rows.len(), 1);
    assert!(rows[0].aborted);
    assert_eq!(harness.reply_cost(), None);
}

#[test]
fn a_failed_turn_saves_no_row() {
    let refused = Answer::Refuse(
        400,
        json!({"error": {"message": "Bad request"}}).to_string(),
    );
    let harness = harness_with(vec![read_call(), refused], TestMoney::default());
    harness.send("Build it");
    harness.ended(1);
    harness.settled();
    assert_eq!(harness.reply().failed, Some(true));
    assert!(harness.rows().is_empty());
}

#[test]
fn a_child_s_own_passes_are_priced_on_its_model() {
    let money = TestMoney {
        weak: Some("@scripted/cheap".to_owned()),
        ..TestMoney::default()
    };
    let harness = harness_with(
        vec![child_call("Child task"), text_reply("All done.")],
        money,
    );
    let _ = harness
        .gateway
        .clone()
        .with_route("Child task", vec![read_call(), text_reply("Child answer.")]);
    // Before the child's second pass: 15000 of the parent's and 1500 of its own, under the cap. Priced on the
    // parent's model its own pass would read 15000 and stop it.
    harness.cap(20_000.0);
    harness.send("Hello");
    harness.ended(1);
    assert_eq!(harness.reply().text_content.as_deref(), Some("All done."));
    let child = harness
        .rows()
        .into_iter()
        .find(|row| row.model == "@scripted/cheap")
        .expect("child row");
    // The scripted stream sends totals with no split, so the turn is one estimate: its last prompt and both outputs.
    assert_eq!(
        child.cost_micros,
        Some(1_800),
        "both of the child's passes ran"
    );
}

#[test]
fn a_child_s_own_pass_stops_at_the_cap() {
    let money = TestMoney {
        weak: Some("@scripted/cheap".to_owned()),
        ..TestMoney::default()
    };
    let harness = harness_with(vec![child_call("Child task")], money);
    let _ = harness
        .gateway
        .clone()
        .with_route("Child task", vec![read_call()]);
    // 15000 of the parent's and 1500 of the child's first pass reach the cap before its second.
    harness.cap(16_000.0);
    harness.send("Hello");
    harness.ended(1);
    let child = harness
        .rows()
        .into_iter()
        .find(|row| row.model == "@scripted/cheap")
        .expect("child row");
    assert_eq!(
        child.cost_micros,
        Some(1_500),
        "the child stopped after one pass"
    );
    failed_with(
        &harness,
        "Budget reached: $0.02 of $0.02 daily limit spent.",
    );
}

/// The view as the window sends it, which `coreTaskManager.test.tsx` checks against the window's own output.
const SENT_VIEW: &str =
    include_str!("../../../../../../shared/fixtures/agentevents/configure-view.json");

#[test]
fn the_budgets_are_read_from_the_view_as_the_window_sends_it() {
    let sent: Value = serde_json::from_str(SENT_VIEW).expect("fixture");
    let command: TaskCommand =
        serde_json::from_value(json!({ "type": "configure", "view": sent["view"] }))
            .expect("configure");
    let TaskCommand::Configure { view } = command else {
        panic!("not a configure");
    };
    let budgets = view.budgets.expect("the window's budgets reach Rust");
    assert!(budgets.enabled);
    assert_eq!(
        budgets.global.and_then(|limits| limits.daily_micros),
        Some(1_000_000.0)
    );
}

/// The window's words in French, as it sends them with its view before any turn starts.
fn french() -> BTreeMap<String, String> {
    let mut words = strings();
    words.insert(
        "budgetReachedDaily".to_owned(),
        "Limite quotidienne atteinte : {spent} dépensés sur {limit}.".to_owned(),
    );
    words
}

#[test]
fn a_send_refused_before_the_window_is_asked_reads_in_the_window_s_language() {
    let harness = harness_with(Vec::new(), TestMoney::default());
    harness.cap_in(20_000.0, french());
    harness.spent_before(20_000);
    harness.send("Hello");
    harness.ended(1);
    failed_with(
        &harness,
        "Limite quotidienne atteinte : $0.02 dépensés sur $0.02.",
    );
    assert!(harness.window.asked.lock().unwrap().is_empty());
}

#[test]
fn a_pass_stop_reads_in_the_window_s_language_and_a_tiny_amount_reads_under_a_cent() {
    let harness = harness_with(vec![read_call()], TestMoney::default());
    // A cap of $0.009 and 15000 spent: the limit itself is under a cent.
    harness.cap_in(9_000.0, french());
    harness.send("Build it");
    harness.ended(1);
    failed_with(
        &harness,
        "Limite quotidienne atteinte : $0.02 dépensés sur <$0.01.",
    );
}

// Where the budget meets the turn host's hooks, research and quit.

/// `harness_with`, with the user's hooks run in the project folder and the research run `research` makes.
fn hooked_with(
    answers: Vec<Answer>,
    hooks: Vec<HookEntry>,
    research: impl FnOnce(&Arc<Storage>) -> Option<TurnResearch>,
) -> Harness {
    let money = Arc::new(TestMoney::default());
    let harness = Harness::assemble_with(
        answers,
        Waits::default(),
        None,
        false,
        money,
        research,
        Some(hooks),
    );
    std::fs::write(harness.folder.path().join("notes.txt"), "notes").expect("notes");
    harness
}

fn every(event: HookEvent, command: &str) -> HookEntry {
    HookEntry {
        event,
        matcher: String::new(),
        command: command.to_owned(),
        timeout: 60,
        enabled: true,
    }
}

#[test]
fn a_send_the_budget_refuses_runs_no_hook_and_takes_no_research_run() {
    let launched = Arc::new(AtomicBool::new(false));
    let held = Mutex::new(None);
    let harness = hooked_with(
        Vec::new(),
        vec![
            every(HookEvent::SessionStart, "echo start > started.txt"),
            every(HookEvent::Stop, "echo stop > stopped.txt"),
        ],
        |storage| {
            let slot = gathering_run(storage, "run-b");
            *held.lock().unwrap() = Some(slot.clone());
            Some(TurnResearch {
                storage: Arc::clone(storage),
                slot,
                resumed: true,
                hold: Some((Arc::clone(&launched), Arc::new(AtomicBool::new(true)))),
            })
        },
    );
    harness.cap(20_000.0);
    harness.spent_before(20_000);
    harness.run(TaskCommand::ResumeResearch {
        chat_id: CHAT.to_owned(),
        run_id: "run-b".to_owned(),
        content: "Resume the research on: Q?".to_owned(),
        title: String::new(),
    });
    harness.ended(1);
    // A resumed research turn is checked as any send is, before the window, the model or the launch.
    failed_with(
        &harness,
        "Budget reached: $0.02 of $0.02 daily limit spent.",
    );
    assert!(harness.window.asked.lock().unwrap().is_empty());
    assert!(
        !launched.load(Ordering::SeqCst),
        "the turn was never launched"
    );
    for marker in ["started.txt", "stopped.txt"] {
        assert!(!harness.folder.path().join(marker).exists(), "{marker}");
    }
    let stored = harness.stored().expect("stored");
    assert!(
        !stored
            .messages
            .iter()
            .any(|message| message.extra.contains_key("notice"))
    );
    // The run was never taken, so it stays as the next launch would offer it.
    assert!(!slot_is_empty(held.lock().unwrap().as_ref().expect("slot")));
    assert_eq!(
        ledger_status(&harness.storage, "run-b"),
        RunStatus::Gathering
    );
}

#[test]
fn a_turn_the_pass_cap_stops_runs_no_stop_hook() {
    let harness = hooked_with(
        vec![read_call()],
        vec![every(HookEvent::Stop, "echo stop > stopped.txt")],
        |_| None,
    );
    harness.cap(20_000.0);
    harness.spent_before(10_000);
    harness.send("Build it");
    harness.ended(1);
    harness.settled();
    failed_with(
        &harness,
        "Budget reached: $0.03 of $0.02 daily limit spent.",
    );
    assert!(
        !harness.folder.path().join("stopped.txt").exists(),
        "a cap stop is not a finish"
    );
    assert_eq!(harness.rows().len(), 2);
}

#[test]
fn a_turn_a_stop_hook_sends_back_is_priced_and_saved_once() {
    let answers = (1..=4)
        .map(|number| text_reply(&format!("Answer {number}.")))
        .collect();
    let harness = hooked_with(answers, vec![every(HookEvent::Stop, "exit 2")], |_| None);
    harness.cap(1_000_000.0);
    harness.send("Hello");
    harness.ended(1);
    harness.settled();
    assert_eq!(harness.gateway.bodies().len(), 4);
    let rows = harness.rows();
    assert_eq!(rows.len(), 1, "one row for the whole turn");
    // Every pass the hook sent back is in it: 3 output tokens a pass.
    assert_eq!(rows[0].response_tokens, 12.0);
    let cost = rows[0].cost_micros.expect("priced");
    assert_eq!(harness.reply_cost().expect("cost")["costMicros"], cost);
}

#[test]
fn a_slow_post_hook_is_counted_once_and_the_cap_is_checked_after_it() {
    let harness = hooked_with(
        vec![read_call()],
        vec![every(
            HookEvent::PostToolUse,
            "sleep 1; echo post > post.txt",
        )],
        |_| None,
    );
    harness.cap(20_000.0);
    harness.spent_before(10_000);
    harness.send("Build it");
    harness.ended(1);
    harness.settled();
    assert!(
        harness.folder.path().join("post.txt").exists(),
        "the hook ran before the turn ended"
    );
    failed_with(
        &harness,
        "Budget reached: $0.03 of $0.02 daily limit spent.",
    );
    assert_eq!(harness.gateway.bodies().len(), 1);
    let rows = harness.rows();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[1].cost_micros, Some(PASS));
}

#[test]
fn a_quit_saves_no_row_for_the_turn_it_stops_as_before() {
    let harness = harness_with(
        vec![Answer::Hang(vec![text_delta("Working")])],
        TestMoney::default(),
    );
    harness.cap(1_000_000.0);
    harness.send("Hello");
    harness.streaming();
    let sessions = Sessions::default();
    // `begin_quit`'s step, then the database closes, then `shutdown`'s.
    super::super::super::stop_for_quit(Some(&harness.turns), &harness.runs, &sessions);
    harness.settled();
    harness.storage.close();
    super::super::super::stop_for_quit(Some(&harness.turns), &harness.runs, &sessions);
    let reopened = Storage::open(&harness.folder.path().join("data")).expect("storage");
    assert!(reopened.list_metrics(0.0).expect("rows").is_empty());
}
