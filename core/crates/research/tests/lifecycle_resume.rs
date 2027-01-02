//! A run's whole life against SQLite: a crash mid-run, a reopen and a resume that rebuilds the same run and
//! pages, then the transitions the ledger refuses, a cancel, and an offline `drive_run`.

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use draggy_research::ResearchError;
use draggy_research::machine::{AddNoteRejection, NoteInput};
use draggy_research::normalize::read_plan;
use draggy_research::ports::{
    Clock, ManualClock, ModelAction, ResearchModel, ResearchStore, ResearchWeb, WebHit, WebPage,
};
use draggy_research::session::{FinishOutcome, PageRead, ResearchSession, drive_run};
use draggy_research::store::{MemoryResearchStore, OwnedSqliteResearchStore, SqliteResearchStore};
use draggy_research::types::{
    NoteConfidence, ResearchPlan, RunStatus, SourceKind, SourceStatus, StopReason,
};
use draggy_storage::Storage;
use serde_json::json;

const T0: i64 = 1_700_000_000_000;
const HOME: &str = "https://quillmark.example/";
const CHANGELOG: &str = "https://docs.quillmark.example/changelog";
const BLOG: &str = "https://blog.quillmark.example/3-0-release";

fn plan() -> ResearchPlan {
    read_plan(&json!({
        "question": "Under which license is the current stable Quillmark released, and who asked for it?",
        "subQuestions": "Version | What is the current stable release?\nLicense | Which license applies?\nSponsor | Who requested the license?",
        "depth": "quick",
    }))
    .expect("plan")
}

fn page(url: &str) -> PageRead {
    let corpus = common::corpus();
    let found = &corpus[url];
    PageRead {
        url: url.to_owned(),
        title: Some(found.title.clone()),
        text: Some(found.body.clone()),
        kind: SourceKind::Web,
        ok: true,
        ..PageRead::default()
    }
}

fn note(sub_question: &str, quote: &str, source: &str) -> NoteInput {
    NoteInput {
        sub_question: Some(sub_question.into()),
        claim: format!("The page says: {quote}"),
        quote: quote.into(),
        source: source.into(),
        confidence: Some("confirmed".into()),
        supersedes: None,
    }
}

#[test]
fn a_run_resumed_after_a_crash_equals_the_run_before_it() {
    let dir = tempfile::tempdir().expect("temp dir");
    let clock = ManualClock::new(T0);
    let (before, pages_before) = {
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        let store: OwnedSqliteResearchStore = SqliteResearchStore::new(storage);
        let mut session = ResearchSession::start(
            store,
            clock.clone(),
            "run-1",
            plan(),
            Some("w1".into()),
            Some("chat-1".into()),
        )
        .expect("start");
        clock.advance(5_000);
        session.approve_plan(None).expect("approve");
        clock.advance(1_000);
        assert!(!session.spend_call().expect("tick"));
        session
            .record_search(
                "quillmark license",
                SourceKind::Web,
                vec![HOME.into(), CHANGELOG.into()],
            )
            .expect("search");
        session
            .record_contact("https://search.example/?q=x")
            .expect("contact");
        session.record_reading(HOME).expect("reading");
        session.record_read(page(HOME)).expect("read");
        session.record_reading(CHANGELOG).expect("reading");
        session.record_read(page(CHANGELOG)).expect("read");
        session
            .record_read(PageRead {
                url: "https://docs.quillmark.example/v9/missing".into(),
                ..PageRead::default()
            })
            .expect("failed read");
        session.record_reading(BLOG).expect("reading");
        clock.advance(2_000);
        let kept = session
            .add_note(&note("1", "The latest stable release is 3.4", "s1"))
            .expect("note");
        assert_eq!(kept.expect("kept").id, "n1");
        let refused = session
            .add_note(&note("2", "All releases are MIT forever", "s2"))
            .expect("note");
        assert!(matches!(
            refused,
            Err(AddNoteRejection::QuoteNotFound { .. })
        ));
        session
            .add_note(&note(
                "2",
                "All releases from 3.0.0 onward are MPL-2.0",
                "s2",
            ))
            .expect("note")
            .expect("kept");
        session
            .record_contradiction("n1", "n2", "test contradiction")
            .expect("contradiction")
            .expect("recorded");
        assert!(session.gather_nudge().expect("nudge").is_some());
        match session.request_finish().expect("finish") {
            FinishOutcome::Held(text) => assert!(text.contains("3. Who requested the license?")),
            other => panic!("expected a hold, got {other:?}"),
        }
        let before = session.run().clone();
        assert_eq!(before.status, RunStatus::Gathering);
        assert_eq!(before.finish_held, 1);
        assert_eq!(before.gather_nudges, 1);
        (before, session.pages().clone())
    };

    let storage = Arc::new(Storage::open(dir.path()).expect("reopen"));
    let resumable = storage
        .list_resumable_research_runs(Some("w1"), 10)
        .expect("resumable");
    assert_eq!(resumable.len(), 1);
    assert_eq!(resumable[0].status, "gathering");
    let store = SqliteResearchStore::new(Arc::clone(&storage));
    let mut session = ResearchSession::resume(store, clock.clone(), "run-1").expect("resume");
    assert_eq!(session.run(), &before);
    assert_eq!(session.pages(), &pages_before);
    assert_eq!(session.pages().len(), 2);
    assert_eq!(before.sources.len(), 4);
    assert_eq!(before.sources[2].status, SourceStatus::Failed);
    assert_eq!(before.sources[3].status, SourceStatus::Reading);

    session.record_read(page(BLOG)).expect("read");
    session
        .add_note(&note(
            "3",
            "requested by our sponsor, Lumen & Oar Ltd",
            "s3",
        ))
        .expect("note")
        .expect("kept");
    match session.request_finish().expect("finish") {
        FinishOutcome::Ready { brief, dropped } => {
            assert_eq!(dropped, 0);
            assert!(brief.contains("n3 q3 confirmed"), "{brief}");
            assert!(brief.contains("n1 vs n2: test contradiction"), "{brief}");
        }
        other => panic!("expected the brief, got {other:?}"),
    }
    assert_eq!(session.run().status, RunStatus::Writing);
    assert_eq!(session.run().stop_reason, Some(StopReason::Finished));
    let check = session
        .complete_with_report(
            "Quillmark 3.4 is the current stable release [n1]. Every release since 3.0.0 is under MPL-2.0 [n2]. \
             The license change was requested by the sponsor Lumen & Oar Ltd [n3].",
            Some("chat-1/message-9".into()),
        )
        .expect("report");
    assert!(check.passed, "{check:?}");
    assert_eq!(check.disputed, ["n1", "n2"]);

    let saved = storage
        .get_research_run("run-1")
        .expect("get")
        .expect("saved");
    assert_eq!(saved.summary.status, "done");
    assert_eq!(saved.summary.note_count, 3);
    assert_eq!(saved.report_ref.as_deref(), Some("chat-1/message-9"));
    assert!(saved.notes.iter().all(|saved_note| saved_note.verified));
    assert!(
        storage
            .list_resumable_research_runs(None, 10)
            .expect("resumable")
            .is_empty()
    );
    let ledger = storage.load_research_events("run-1", None).expect("ledger");
    assert_eq!(ledger.last().expect("last").kind, "runSettled");
    let replayed = ResearchSession::resume(SqliteResearchStore::new(&*storage), clock, "run-1")
        .expect("replay a settled run");
    assert_eq!(replayed.run(), session.run());
}

#[test]
fn the_ledger_refuses_illegal_transitions_and_writes_nothing() {
    let store = MemoryResearchStore::default();
    let mut session =
        ResearchSession::start(&store, ManualClock::new(T0), "run-2", plan(), None, None)
            .expect("start");
    let count = || store.load_events("run-2").expect("events").len();
    assert!(matches!(
        session.request_finish(),
        Err(ResearchError::InvalidTransition {
            from: RunStatus::Planning,
            ..
        })
    ));
    assert!(matches!(
        session.add_note(&note("1", "a b c", "s1")).expect("note"),
        Err(AddNoteRejection::NotGathering)
    ));
    session.approve_plan(None).expect("approve");
    let written = count();
    assert!(matches!(
        session.approve_plan(None),
        Err(ResearchError::InvalidTransition {
            from: RunStatus::Gathering,
            to: RunStatus::Gathering
        })
    ));
    assert!(matches!(
        session.complete_with_report("x [n1].", None),
        Err(ResearchError::InvalidTransition {
            from: RunStatus::Gathering,
            to: RunStatus::Done
        })
    ));
    assert_eq!(count(), written);
    assert!(session.stop_gathering().expect("stop"));
    assert!(!session.stop_gathering().expect("stop again"));
    assert_eq!(session.run().status, RunStatus::Writing);
    assert!(session.cancel().expect("cancel"));
    assert!(!session.cancel().expect("cancel again"));
    assert!(matches!(
        session.request_finish(),
        Err(ResearchError::InvalidTransition {
            from: RunStatus::Cancelled,
            ..
        })
    ));
}

#[test]
fn a_damaged_ledger_does_not_resume() {
    let store = MemoryResearchStore::default();
    let clock = ManualClock::new(T0);
    ResearchSession::start(&store, clock.clone(), "run-3", plan(), None, None).expect("start");
    store
        .append_event(
            "run-3",
            T0,
            "noteVerified",
            r#"{"kind":"toolCallTicked"}"#,
            None,
            None,
        )
        .expect("append");
    assert!(matches!(
        ResearchSession::resume(&store, clock.clone(), "run-3"),
        Err(ResearchError::CorruptLedger { .. })
    ));
    assert!(matches!(
        ResearchSession::resume(&store, clock, "missing"),
        Err(ResearchError::RunNotFound(_))
    ));
}

#[test]
fn a_ledger_event_out_of_stage_does_not_replay() {
    let store = MemoryResearchStore::default();
    let clock = ManualClock::new(T0);
    ResearchSession::start(&store, clock.clone(), "run-4", plan(), None, None).expect("start");
    store
        .append_event(
            "run-4",
            T0,
            "toolCallTicked",
            r#"{"kind":"toolCallTicked"}"#,
            None,
            None,
        )
        .expect("append");
    assert!(matches!(
        ResearchSession::resume(&store, clock, "run-4"),
        Err(ResearchError::CorruptLedger { .. })
    ));
}

#[test]
fn a_run_stopped_mid_verification_finishes_verifying_on_resume() {
    let store = MemoryResearchStore::default();
    let clock = ManualClock::new(T0);
    let mut session =
        ResearchSession::start(&store, clock.clone(), "run-7", plan(), None, None).expect("start");
    session.approve_plan(None).expect("approve");
    session.record_read(page(HOME)).expect("read");
    session
        .add_note(&note("1", "The latest stable release is 3.4", "s1"))
        .expect("note")
        .expect("kept");
    drop(session);
    store
        .append_event(
            "run-7",
            T0,
            "stageChanged",
            r#"{"kind":"stageChanged","status":"verifying","stopReason":"finished"}"#,
            None,
            Some(("verifying", None)),
        )
        .expect("append");
    let mut session = ResearchSession::resume(&store, clock, "run-7").expect("resume");
    assert_eq!(session.run().status, RunStatus::Verifying);
    assert_eq!(session.run().notes[0].verified, None);
    assert!(matches!(
        session.request_finish().expect("finish"),
        FinishOutcome::Ready { dropped: 0, .. }
    ));
    assert_eq!(session.run().status, RunStatus::Writing);
    assert_eq!(session.run().notes[0].verified, Some(true));
}

#[test]
fn cancelling_mid_run_settles_and_saves_the_record() {
    let store = MemoryResearchStore::default();
    let clock = ManualClock::new(T0);
    let mut session = ResearchSession::start(
        &store,
        clock.clone(),
        "run-5",
        plan(),
        Some("w1".into()),
        None,
    )
    .expect("start");
    session.approve_plan(None).expect("approve");
    session.record_read(page(HOME)).expect("read");
    session
        .add_note(&note("1", "The latest stable release is 3.4", "s1"))
        .expect("note")
        .expect("kept");
    session.record_reading(BLOG).expect("reading");
    clock.advance(30_000);
    assert!(session.cancel().expect("cancel"));
    let run = session.run();
    assert_eq!(run.status, RunStatus::Cancelled);
    assert_eq!(run.stop_reason, Some(StopReason::Cancelled));
    assert_eq!(run.ended_at, Some(T0 + 30_000));
    assert_eq!(run.sources[1].status, SourceStatus::Skipped);
    assert_eq!(run.notes[0].verified, Some(true));
    assert!(!session.spend_call().expect("tick"));
    let saved = store.saved_run("run-5").expect("saved");
    assert_eq!(saved.status, "cancelled");
    assert_eq!(
        saved.sources[0].text.as_deref().map(str::len),
        Some(page(HOME).text.expect("text").len())
    );
    assert_eq!(store.header("run-5").expect("header").status, "cancelled");
}

/// Search returns pages holding every query word, in URL order; reads return the page body.
struct CorpusWeb {
    pages: BTreeMap<String, common::CorpusPage>,
}

impl ResearchWeb for CorpusWeb {
    fn search(&mut self, query: &str, _kind: SourceKind) -> Result<Vec<WebHit>, String> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        Ok(self
            .pages
            .values()
            .filter(|page| {
                let text = format!("{} {}", page.title, page.body).to_lowercase();
                words.iter().all(|word| text.contains(word.as_str()))
            })
            .map(|page| WebHit {
                url: page.url.clone(),
                title: page.title.clone(),
                snippet: page.body.chars().take(80).collect(),
            })
            .collect())
    }

    fn read(&mut self, url: &str) -> Result<WebPage, String> {
        let page = self.pages.get(url).ok_or_else(|| format!("404 {url}"))?;
        Ok(WebPage {
            url: page.url.clone(),
            title: Some(page.title.clone()),
            text: page.body.clone(),
            ..WebPage::default()
        })
    }
}

/// Plays a fixed list of steps and keeps every result it was shown.
struct ScriptedModel {
    steps: Vec<ModelAction>,
    seen: Vec<String>,
}

impl ResearchModel for ScriptedModel {
    fn next_action(&mut self, last_result: &str) -> Result<ModelAction, String> {
        self.seen.push(last_result.to_owned());
        if self.steps.is_empty() {
            return Err("the script ran out".into());
        }
        Ok(self.steps.remove(0))
    }
}

#[test]
fn drive_run_reaches_a_passing_report_offline() {
    let store = MemoryResearchStore::default();
    let clock = ManualClock::new(T0);
    let mut session =
        ResearchSession::start(&store, clock, "run-6", plan(), None, None).expect("start");
    session.approve_plan(None).expect("approve");
    let mut web = CorpusWeb {
        pages: common::corpus(),
    };
    let add = |sub_question: &str, quote: &str, source: &str| {
        ModelAction::AddNote(note(sub_question, quote, source))
    };
    let mut model = ScriptedModel {
        steps: vec![
            ModelAction::Report("Too early.".into()),
            ModelAction::Search {
                query: "quillmark license".into(),
                kind: SourceKind::Web,
            },
            ModelAction::Finish,
            ModelAction::Read { url: HOME.into() },
            add("1", "The latest stable release is 3.4", "s1"),
            ModelAction::Read {
                url: CHANGELOG.into(),
            },
            add("2", "All releases from 3.0.0 onward are MPL-2.0", "s2"),
            ModelAction::Read { url: BLOG.into() },
            add("3", "requested by our sponsor, Lumen & Oar Ltd", "s3"),
            ModelAction::Finish,
            ModelAction::Report(
                "Quillmark 3.4 is the current stable release [n1]. Every release since 3.0.0 is under MPL-2.0 [n2]. \
                 The license change was requested by the sponsor Lumen & Oar Ltd [n3]."
                    .into(),
            ),
        ],
        seen: Vec::new(),
    };
    let outcome = drive_run(&mut session, &mut web, &mut model, 30).expect("drive");
    let check = outcome.report.expect("report");
    assert!(check.passed, "{check:?}");
    assert_eq!(outcome.steps, 11);
    assert!(model.seen[1].contains("Do not write the report yet"));
    assert!(model.seen[3].contains("Not finished. No notes are kept"));
    assert!(model.seen[5].contains("Saved as n1."));
    assert!(model.seen[10].contains("Write the report now."));
    let run = session.run();
    assert_eq!(run.status, RunStatus::Done);
    assert_eq!(run.gather_nudges, 1);
    assert!(run.finish_refused);
    assert_eq!(run.notes.len(), 3);
    assert!(
        run.notes
            .iter()
            .all(|kept| kept.confidence == NoteConfidence::Confirmed)
    );
    let saved = store.saved_run("run-6").expect("saved");
    assert_eq!(saved.status, "done");
    let replayed = ResearchSession::resume(&store, ManualClock::new(T0), "run-6").expect("replay");
    assert_eq!(replayed.run(), session.run());
}

#[test]
fn a_rescued_source_and_a_contradiction_survive_a_resume_into_the_view() {
    let dir = tempfile::tempdir().expect("temp dir");
    let clock = ManualClock::new(T0);
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    let mut session = ResearchSession::start(
        SqliteResearchStore::new(storage.clone()),
        clock.clone(),
        "run-oa",
        plan(),
        None,
        None,
    )
    .expect("start");
    session.approve_plan(None).expect("approve");
    let rescued = PageRead {
        oa_provider: Some("arxiv".into()),
        rescued_url: Some("https://arxiv.org/html/2401.01234".into()),
        ..page(CHANGELOG)
    };
    let source = session.record_read(rescued).expect("read").expect("source");
    assert_eq!(source.oa_provider.as_deref(), Some("arxiv"));
    let text = common::corpus()[CHANGELOG].body.clone();
    let quotes: Vec<&str> = text
        .split(". ")
        .filter(|line| line.split_whitespace().count() > 4)
        .take(2)
        .collect();
    for quote in &quotes {
        let input = note("1", quote, &source.id);
        session.add_note(&input).expect("note").expect("kept");
    }
    session
        .record_contradiction("n1", "n2", "They disagree")
        .expect("record")
        .expect("valid");
    drop(session);

    let resumed = ResearchSession::resume(SqliteResearchStore::new(storage), clock, "run-oa")
        .expect("resume");
    let view = resumed.run_view();
    assert_eq!(view.sources[0].oa_provider.as_deref(), Some("arxiv"));
    assert_eq!(
        view.sources[0].rescued_url.as_deref(),
        Some("https://arxiv.org/html/2401.01234")
    );
    assert_eq!(view.contradictions.len(), 1);
    let wire = serde_json::to_value(&view).expect("view json");
    assert_eq!(wire["sources"][0]["oaProvider"], "arxiv");
    assert_eq!(wire["contradictions"][0]["noteIds"], json!(["n1", "n2"]));
}

const MINUTE: i64 = 60_000;
const DAY: i64 = 24 * 60 * MINUTE;

fn quick_run<'a>(
    store: &'a MemoryResearchStore,
    clock: &ManualClock,
) -> ResearchSession<&'a MemoryResearchStore, ManualClock> {
    let mut session =
        ResearchSession::start(store, clock.clone(), "run-t", plan(), None, None).expect("start");
    clock.advance(5 * MINUTE);
    session.approve_plan(None).expect("approve");
    session
}

/// Quick has two minutes. The app is killed after one, so nothing marks the end but the last step.
#[test]
fn a_run_resumed_the_next_day_has_the_time_it_had_left() {
    let clock = ManualClock::new(T0);
    let store = MemoryResearchStore::default();
    let mut session = quick_run(&store, &clock);
    clock.advance(MINUTE);
    assert!(!session.spend_call().expect("spend"));
    drop(session);

    clock.advance(DAY);
    let mut session = ResearchSession::resume(&store, clock.clone(), "run-t").expect("resume");
    let shown = session.run_view();
    assert_eq!(
        clock.now_ms() - shown.started_at,
        MINUTE,
        "the card's clock"
    );
    clock.advance(MINUTE / 2);
    assert!(
        !session.spend_call().expect("spend"),
        "half a minute is left"
    );
    drop(session);

    clock.advance(DAY);
    let mut session = ResearchSession::resume(&store, clock.clone(), "run-t").expect("resume");
    clock.advance(MINUTE / 2);
    assert!(
        session.spend_call().expect("spend"),
        "two minutes were used"
    );
    assert_eq!(session.run().stop_reason, Some(StopReason::Budget));
}

#[test]
fn the_time_a_computer_sleeps_does_not_count() {
    let clock = ManualClock::new(T0);
    let store = MemoryResearchStore::default();
    let mut session = quick_run(&store, &clock);
    clock.advance(MINUTE);
    clock.set(clock.now_ms() + DAY);
    assert!(!session.spend_call().expect("spend"));
    clock.advance(MINUTE);
    assert!(session.spend_call().expect("spend"));
}

#[test]
fn a_clock_set_back_neither_stops_nor_stretches_a_run() {
    let clock = ManualClock::new(T0);
    let store = MemoryResearchStore::default();
    let mut session = quick_run(&store, &clock);
    clock.advance(MINUTE);
    session.spend_call().expect("spend");
    clock.set(T0 - DAY);
    drop(session);

    let mut session = ResearchSession::resume(&store, clock.clone(), "run-t").expect("resume");
    assert_eq!(clock.now_ms() - session.run_view().started_at, MINUTE);
    assert!(!session.spend_call().expect("spend"));
    clock.advance(MINUTE);
    assert!(session.spend_call().expect("spend"));
}

#[test]
fn a_settled_run_keeps_the_time_it_took() {
    let clock = ManualClock::new(T0);
    let store = MemoryResearchStore::default();
    let mut session = quick_run(&store, &clock);
    clock.advance(MINUTE);
    session.spend_call().expect("spend");
    drop(session);
    clock.advance(DAY);
    let mut session = ResearchSession::resume(&store, clock.clone(), "run-t").expect("resume");
    session.cancel().expect("cancel");
    let ended = clock.now_ms();
    clock.advance(DAY);
    let shown = session.run_view();
    assert_eq!(shown.ended_at, Some(ended));
    assert_eq!(ended - shown.started_at, MINUTE);
    let saved = store.saved_run("run-t").expect("saved");
    assert_eq!(saved.started_at, T0 + 5 * MINUTE, "the date it began");
    assert!(
        (saved.budget_used - 0.5).abs() < 1e-9,
        "{}",
        saved.budget_used
    );
}

/// Runs written before the ledger kept the open time are counted up to their last step.
#[test]
fn an_older_ledger_counts_up_to_its_last_step() {
    let clock = ManualClock::new(T0);
    let store = MemoryResearchStore::default();
    let plan = serde_json::to_value(plan()).expect("plan");
    let rows = [
        (
            T0,
            json!({ "kind": "runStarted", "runId": "run-t", "plan": plan }),
        ),
        (T0, json!({ "kind": "planApproved", "plan": plan })),
        (T0 + MINUTE, json!({ "kind": "toolCallTicked" })),
    ];
    for (at, payload) in rows {
        let kind = payload["kind"].as_str().expect("kind");
        store
            .append_event("run-t", at, kind, &payload.to_string(), None, None)
            .expect("append");
    }
    clock.advance(DAY);
    let mut session = ResearchSession::resume(&store, clock.clone(), "run-t").expect("resume");
    assert!(!session.spend_call().expect("spend"));
    clock.advance(MINUTE);
    assert!(session.spend_call().expect("spend"));
}

#[test]
fn the_writing_brief_names_the_note_that_replaced_another() {
    let clock = ManualClock::new(T0);
    let store = MemoryResearchStore::default();
    let mut session = quick_run(&store, &clock);
    session.record_read(page(HOME)).expect("read");
    session.record_read(page(CHANGELOG)).expect("read");
    for (input, supersedes) in [
        (note("1", "The latest stable release is 3.4", "s1"), None),
        (
            note("2", "All releases from 3.0.0 onward are MPL-2.0", "s2"),
            Some("n1"),
        ),
    ] {
        let input = NoteInput {
            supersedes: supersedes.map(str::to_owned),
            ..input
        };
        session.add_note(&input).expect("note").expect("kept");
    }
    let FinishOutcome::Ready { brief, .. } = session.request_finish().expect("finish") else {
        panic!("the run should finish");
    };
    assert!(
        brief.contains("release is 3.4 (replaced by n2, write what n2 says)\nn2 "),
        "{brief}"
    );
    assert!(brief.contains("onward are MPL-2.0\n"), "{brief}");
}
