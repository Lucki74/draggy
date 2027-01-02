//! Golden fixtures in `shared/fixtures/research`. The expected values were produced by the TypeScript functions
//! in `app/src/research`, except `isDuplicateNote`, which only Rust has.

use draggy_research::citations::DEFAULT_NEAR_THRESHOLD;
use draggy_research::citations::{
    best_match_ratio, is_duplicate_note, judge_citation, quote_appears,
};
use draggy_research::machine::create_run;
use draggy_research::machine::{
    NoteInput, SourceInput, add_source, budget_of, coverage, empty_questions, find_repeat,
    log_search, loop_limit_for, record_host, render_run_state, resolve_citation, stop_reason,
    to_run_view, unnoted_reads, validate_and_build_note,
};
use draggy_research::normalize::{
    canonical_url, day_of, normalise_for_match, normalise_query, read_plan, topic_of,
};
use draggy_research::passages::{ReadPage, find_passage, prepare_page};
use draggy_research::receipts::{WireMessageRef, apply_receipts, drop_stale_footers};
use draggy_research::types::{ResearchNote, ResearchRun, RunStatus, SourceKind, SourceStatus};
use draggy_research::web_marks::WebMarks;
use serde_json::{Value, json};

fn text(value: &Value) -> &str {
    value
        .as_str()
        .unwrap_or_else(|| panic!("not a string: {value}"))
}

fn optional(value: &Value, name: &str) -> Option<String> {
    value.get(name).and_then(Value::as_str).map(str::to_owned)
}

#[test]
fn citation_and_normalisation_cases_match_typescript() {
    for case in draggy_testkit::cases("research", "citations.json") {
        let name = text(&case["name"]);
        let input = &case["input"];
        let expected = &case["expected"];
        let actual = match text(&case["fn"]) {
            "normaliseForMatch" => json!(normalise_for_match(text(input))),
            "quoteAppears" => json!(quote_appears(text(&input["quote"]), text(&input["page"]))),
            "bestMatchRatio" => {
                let ratio = best_match_ratio(text(&input["quote"]), text(&input["page"]));
                let want = expected.as_f64().expect("ratio");
                assert!((ratio - want).abs() < 1e-12, "{name}: {ratio} != {want}");
                continue;
            }
            "judgeCitation" => json!(judge_citation(
                text(&input["quote"]),
                text(&input["page"]),
                DEFAULT_NEAR_THRESHOLD
            )),
            "normaliseQuery" => json!(normalise_query(text(input))),
            "canonicalUrl" => json!(canonical_url(text(input))),
            "topicOf" => json!(topic_of(text(input))),
            "dayOf" => json!(day_of(text(input))),
            "readPlan" => serde_json::to_value(read_plan(input)).expect("plan"),
            "isDuplicateNote" => {
                let notes: Vec<ResearchNote> =
                    serde_json::from_value(input["notes"].clone()).expect("notes");
                let candidate: ResearchNote =
                    serde_json::from_value(input["candidate"].clone()).expect("candidate");
                json!(is_duplicate_note(&notes, &candidate).map(|note| note.id.clone()))
            }
            other => panic!("{name}: unknown fn {other}"),
        };
        assert_eq!(&actual, expected, "{name}");
    }
}

/// `tick` from `run.ts`, which the session splits into a ledger event and a stage change.
fn tick(run: &mut ResearchRun, now: i64) -> Value {
    run.tool_calls += 1;
    let reason = stop_reason(run, now - run.started_at);
    if let Some(reason) = reason
        && run.status == RunStatus::Gathering
    {
        run.status = RunStatus::Writing;
        run.stop_reason = Some(reason);
    }
    json!(reason)
}

fn source_status(op: &Value) -> Option<SourceStatus> {
    op.get("status")
        .map(|status| serde_json::from_value(status.clone()).expect("status"))
}

fn apply_op(run: &mut ResearchRun, op: &Value, pages: &Value) -> Value {
    match text(&op["op"]) {
        "search" => {
            let kind: SourceKind = serde_json::from_value(op["kind"].clone()).expect("kind");
            let urls = serde_json::from_value(op["urls"].clone()).expect("urls");
            json!(log_search(run, text(&op["query"]), kind, urls).key)
        }
        "host" => {
            record_host(run, text(&op["url"]));
            Value::Null
        }
        "source" => {
            let input = SourceInput {
                url: text(&op["url"]).to_owned(),
                title: optional(op, "title"),
                site: optional(op, "site"),
                published: optional(op, "published"),
                status: source_status(op),
                ..SourceInput::default()
            };
            json!(add_source(run, input).id)
        }
        "note" => {
            let input = NoteInput {
                sub_question: match &op["subQuestion"] {
                    Value::String(value) => Some(value.clone()),
                    Value::Null => None,
                    other => Some(other.to_string()),
                },
                claim: text(&op["claim"]).to_owned(),
                quote: text(&op["quote"]).to_owned(),
                source: text(&op["source"]).to_owned(),
                confidence: optional(op, "confidence"),
                supersedes: None,
            };
            let page = pages.get(text(&op["page"])).and_then(Value::as_str);
            match validate_and_build_note(run, &input, page) {
                Ok(note) => {
                    run.notes.push(note.clone());
                    serde_json::to_value(note).expect("note")
                }
                Err(rejection) => json!({ "rejected": rejection.message() }),
            }
        }
        "tick" => tick(run, op["now"].as_i64().expect("now")),
        other => panic!("unknown op {other}"),
    }
}

#[derive(Clone, Debug, serde::Deserialize, serde::Serialize)]
struct Message {
    role: String,
    content: String,
}

#[test]
fn run_state_cases_match_typescript() {
    for case in draggy_testkit::cases("research", "run_state.json") {
        let name = text(&case["name"]);
        let expected = &case["expected"];
        let now = case["now"].as_i64().expect("now");
        let plan = read_plan(&case["plan"]).expect("plan");
        let started = case["startedAt"].as_i64().expect("startedAt");
        let mut run = create_run("run-1", plan, started, None, None);
        run.status = RunStatus::Gathering;
        let results: Vec<Value> = case["ops"]
            .as_array()
            .expect("ops")
            .iter()
            .map(|op| apply_op(&mut run, op, &case["pages"]))
            .collect();
        assert_eq!(json!(results), expected["results"], "{name}: results");
        assert_eq!(
            render_run_state(&run, now - run.started_at),
            text(&expected["state"]),
            "{name}: state"
        );
        assert_eq!(
            json!(stop_reason(&run, now - run.started_at)),
            expected["stopReason"],
            "{name}"
        );
        assert_eq!(json!(run.status), expected["status"], "{name}: status");
        let budget = serde_json::to_value(budget_of(&run, now - run.started_at)).expect("budget");
        for field in [
            "elapsedMs",
            "wallMs",
            "callsUsed",
            "callLimit",
            "wrap",
            "over",
        ] {
            assert_eq!(budget[field], expected["budget"][field], "{name}: {field}");
        }
        let used = budget["used"].as_f64().expect("used");
        assert!((used - expected["budget"]["used"].as_f64().expect("used")).abs() < 1e-12);
        assert_eq!(
            json!(coverage(&run)),
            expected["coverage"],
            "{name}: coverage"
        );
        let empty: Vec<usize> = empty_questions(&run)
            .iter()
            .map(|entry| entry.sub_question)
            .collect();
        assert_eq!(json!(empty), expected["empty"], "{name}: empty");
        let unnoted: Vec<&str> = unnoted_reads(&run)
            .iter()
            .map(|source| source.id.as_str())
            .collect();
        assert_eq!(json!(unnoted), expected["unnoted"], "{name}: unnoted");
        assert_eq!(
            json!(run.contacted_hosts),
            expected["hosts"],
            "{name}: hosts"
        );
        assert_eq!(
            json!(run.dry_streak),
            expected["dryStreak"],
            "{name}: dry streak"
        );
        let view = to_run_view(&run);
        assert_eq!(json!(view), expected["view"], "{name}: view");
        for (reference, want) in expected["citations"].as_object().expect("citations") {
            assert_eq!(
                &json!(resolve_citation(&view, reference)),
                want,
                "{name}: citation {reference}"
            );
        }
        let base = case["loopBase"].as_u64().expect("loopBase") as usize;
        assert_eq!(
            json!(loop_limit_for(Some(&run), base)),
            expected["loopLimit"],
            "{name}"
        );
        if let Some(repeats) = case.get("repeat").and_then(Value::as_array) {
            let found: Vec<Value> = repeats
                .iter()
                .map(|entry| {
                    let kind: SourceKind =
                        serde_json::from_value(entry["kind"].clone()).expect("kind");
                    json!(find_repeat(&run, text(&entry["query"]), kind).map(|hit| &hit.urls))
                })
                .collect();
            assert_eq!(json!(found), expected["repeat"], "{name}: repeat");
        }
        if let Some(wire) = case.get("wire") {
            let mut messages: Vec<Message> = serde_json::from_value(wire.clone()).expect("wire");
            let mut refs: Vec<WireMessageRef<'_>> = messages
                .iter_mut()
                .map(|message| WireMessageRef {
                    role: &message.role,
                    content: &mut message.content,
                })
                .collect();
            let swapped = apply_receipts(&mut refs, &run);
            let cut = drop_stale_footers(&mut refs);
            drop(refs);
            assert_eq!(
                json!({ "swapped": swapped, "cut": cut, "messages": messages }),
                expected["wire"],
                "{name}: wire"
            );
        }
    }
}

fn read_page(value: &Value) -> ReadPage {
    ReadPage {
        url: text(&value["url"]).to_owned(),
        title: text(&value["title"]).to_owned(),
        site: optional(value, "site"),
        published: optional(value, "published"),
        text: text(&value["text"]).to_owned(),
    }
}

#[test]
fn marks_in_a_web_answer_match_typescript() {
    let file = draggy_testkit::load("research", "webMarks.json");
    let pages = &file["pages"];
    for case in draggy_testkit::cases("research", "webMarks.json") {
        let name = text(&case["name"]);
        let input = &case["input"];
        if text(&case["fn"]) == "findPassage" {
            let page = prepare_page(&read_page(&pages[text(&input["page"])]));
            let actual = json!(find_passage(text(&input["statement"]), &page));
            assert_eq!(actual, case["expected"], "{name}");
            continue;
        }
        let earlier = input["earlier"].as_u64().expect("earlier") as usize;
        let mut marks = WebMarks::new(earlier);
        for page in input["pages"].as_array().expect("pages") {
            marks.add(&read_page(&pages[text(page)]));
        }
        let mut settled = Vec::new();
        for pass in input["passes"].as_array().expect("passes") {
            let pass = text(pass);
            let mut shown = String::new();
            // What is on screen only ever grows, so a mark can't come and go.
            for (end, _) in pass.char_indices().skip(1) {
                let next = marks.settle(&pass[..end], true).text;
                assert!(
                    next.starts_with(&shown),
                    "{name}: {shown:?} became {next:?}"
                );
                shown = next;
            }
            let finished = marks.settle(pass, false);
            assert!(
                finished.text.starts_with(&shown),
                "{name}: {shown:?} at the end"
            );
            settled.push(finished);
        }
        assert_eq!(json!(settled), case["expected"], "{name}");
    }
}
