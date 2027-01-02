//! The research tools with `search_web` and `read_url` feeding the run, offline: a scripted search, canned pages and
//! a temp database. Covers a whole run, a crash and resume, the turn hooks and the open-access rescue in `read_url`.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::Mutex;

use draggy_agent::agent_loop::{IdSource, ToolContext, ToolRuntime, WireMessage};
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::ToolRegistry;
use draggy_agent_tools::research::{ResearchApprover, ResearchGroup};
use draggy_agent_tools::web::{Found, SearchBackend, WebGroup};
use draggy_research::ports::ManualClock;
use draggy_research::session::ResearchSession;
use draggy_research::store::{OwnedSqliteResearchStore, SqliteResearchStore};
use draggy_research::types::{Depth, ResearchPlan};
use draggy_storage::Storage;
use draggy_web::http::HttpError;
use draggy_web::page::{Hop, PageSource, RawPage};
use draggy_web::search::Status;
use draggy_web::sources::SourceResult;
use serde_json::{Value, json};

const T0: i64 = 1_700_000_000_000;
const ARTICLE: &str = "https://example.com/bridge";
const QUOTE: &str =
    "Paragraph 3 explains how the harbour bridge was built over many years of careful work.";

#[derive(Default)]
struct Ids(usize);

impl IdSource for Ids {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }
}

#[derive(Default)]
struct Turn {
    steps: Vec<SearchStep>,
    ids: Ids,
    cancel: CancelSignal,
}

impl Turn {
    fn call(&mut self, registry: &mut ToolRegistry, name: &str, args: Value) -> String {
        let mut ctx = ToolContext {
            steps: &mut self.steps,
            ids: &mut self.ids,
            cancel: &self.cancel,
            plan: None,
            images: Vec::new(),
            show: None,
        };
        registry.run(name, &args, &mut ctx)
    }
}

/// Canned pages by address, with every fetch recorded in order.
#[derive(Default, Clone)]
struct Pages {
    pages: Arc<HashMap<String, (u16, String)>>,
    asked: Arc<Mutex<Vec<String>>>,
}

impl Pages {
    fn with(pages: &[(&str, u16, String)]) -> Self {
        Self {
            pages: Arc::new(
                pages
                    .iter()
                    .map(|(url, status, body)| ((*url).to_owned(), (*status, body.clone())))
                    .collect(),
            ),
            asked: Arc::default(),
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked.lock().expect("asked").clone()
    }
}

impl PageSource for Pages {
    fn fetch(&self, url: &str) -> impl Future<Output = Result<Hop, HttpError>> + Send {
        self.asked.lock().expect("asked").push(url.to_owned());
        let page = self.pages.get(url).cloned();
        let url = url.to_owned();
        async move {
            let (status, body) =
                page.ok_or_else(|| HttpError::Failed("no such page".to_owned()))?;
            Ok(Hop::Page(RawPage {
                status,
                content_type: "text/html".to_owned(),
                final_url: url,
                bytes: body.into_bytes(),
                cut: false,
            }))
        }
    }
}

fn article(title: &str, paragraphs: usize) -> String {
    let body: String = (0..paragraphs)
        .map(|at| format!("<p>Paragraph {at} explains how the harbour bridge was built over many years of careful work.</p>"))
        .collect();
    format!(
        "<html><head><title>{title}</title></head><body><article><h1>{title}</h1>{body}</article></body></html>"
    )
}

/// Every search finds the one article.
struct OneHit;

impl SearchBackend for OneHit {
    fn search<'a>(
        &'a self,
        _query: &'a str,
        _source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Found> + Send + 'a>> {
        Box::pin(async {
            Found {
                results: vec![SourceResult {
                    title: "Harbour bridge".to_owned(),
                    url: ARTICLE.to_owned(),
                    snippet: "How it was built".to_owned(),
                    ..SourceResult::default()
                }],
                provider: Some("fake".to_owned()),
                tried: vec!["fake".to_owned()],
                status: Status::Ok,
            }
        })
    }
}

struct Setup {
    _dir: tempfile::TempDir,
    storage: Arc<Storage>,
    clock: ManualClock,
    runtime: tokio::runtime::Runtime,
}

impl Setup {
    fn new() -> Self {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Arc::new(Storage::open(dir.path()).expect("open"));
        Self {
            _dir: dir,
            storage,
            clock: ManualClock::new(T0),
            runtime: tokio::runtime::Runtime::new().expect("runtime"),
        }
    }

    fn group(&self) -> ResearchGroup<OwnedSqliteResearchStore, ManualClock> {
        ResearchGroup::new(
            SqliteResearchStore::new(self.storage.clone()),
            self.clock.clone(),
        )
        .with_workspace("w1")
        .with_chat("chat-1")
    }

    fn registry(
        &self,
        research: ResearchGroup<OwnedSqliteResearchStore, ManualClock>,
        pages: Pages,
    ) -> ToolRegistry {
        let web = WebGroup::new(pages, self.runtime.handle().clone())
            .with_search(Arc::new(OneHit))
            .with_research(research.web_hook());
        ToolRegistry::new().with_group(web).with_group(research)
    }

    fn only_run_id(&self) -> String {
        let runs = self.storage.list_research_runs(None, 10).expect("list");
        assert_eq!(runs.len(), 1, "{runs:?}");
        runs[0].id.clone()
    }
}

fn start_args() -> Value {
    json!({
        "question": "How was the harbour bridge built?",
        "sub_questions": "Build | How was the harbour bridge built?\nCost | What did it cost?",
        "depth": "quick",
    })
}

#[test]
fn a_run_gathers_through_the_web_tools_and_settles_as_done_when_the_turn_ends() {
    let setup = Setup::new();
    let pages = Pages::with(&[(ARTICLE, 200, article("Harbour bridge", 12))]);
    let mut registry = setup.registry(setup.group(), pages);
    let mut turn = Turn::default();

    let started = turn.call(&mut registry, "start_research", start_args());
    assert!(
        started.starts_with("TOOL RESULT (start_research): The plan is approved."),
        "{started}"
    );
    assert!(
        started.contains("\n\nRESEARCH: How was the harbour bridge built?"),
        "{started}"
    );

    let searched = turn.call(
        &mut registry,
        "search_web",
        json!({ "query": "harbour bridge history" }),
    );
    assert!(
        searched.contains("then call add_note for each useful page."),
        "{searched}"
    );
    let again = turn.call(
        &mut registry,
        "search_web",
        json!({ "query": "Harbour bridge history!" }),
    );
    assert!(again.contains("You already searched for"), "{again}");

    let read = turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    assert!(
        read.starts_with("TOOL RESULT (read_url):\nSource id: s1. Next, call add_note"),
        "{read}"
    );
    assert!(read.contains("\n\nRESEARCH: "), "{read}");

    let wrong = turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 1, "claim": "It took years.", "quote": "It was built in a day by robots.", "source_id": "s1" }),
    );
    assert!(wrong.contains("The quote was not found on s1"), "{wrong}");
    let saved = turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
    );
    assert!(
        saved.starts_with("TOOL RESULT (add_note): Saved as n1."),
        "{saved}"
    );
    assert_eq!(
        registry
            .gather_nudge()
            .map(|text| text.contains("still gathering")),
        Some(true)
    );
    let held = turn.call(&mut registry, "finish_research", json!({}));
    assert!(
        held.contains("these sub-questions have no notes:\n\n2. What did it cost?"),
        "{held}"
    );
    turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 2, "claim": "It was paid for.", "quote": "Paragraph 5 explains how the harbour bridge was built over many years of careful work.", "source_id": "s1" }),
    );

    let finished = turn.call(&mut registry, "finish_research", json!({}));
    assert!(finished.contains("Write the report now"), "{finished}");
    assert!(finished.contains("n1 q1"), "{finished}");
    assert!(registry.gather_nudge().is_none());

    registry.finish_turn("The bridge took years [n1].", false, &mut Vec::new());
    let id = setup.only_run_id();
    let saved = setup
        .storage
        .get_research_run(&id)
        .expect("get")
        .expect("run");
    assert_eq!(saved.summary.status, "done");
    assert_eq!(saved.summary.chat_id.as_deref(), Some("chat-1"));
    assert_eq!(saved.notes.len(), 2);
    assert!(saved.notes.iter().all(|note| note.verified));
    assert!(
        registry.loop_limit(10) >= 40,
        "a quick run raises the loop cap"
    );
}

#[test]
fn a_stopped_turn_cancels_the_run() {
    let setup = Setup::new();
    let mut registry = setup.registry(setup.group(), Pages::default());
    let mut turn = Turn::default();
    turn.call(&mut registry, "start_research", start_args());
    registry.finish_turn("", true, &mut Vec::new());
    let id = setup.only_run_id();
    let summary = &setup.storage.list_research_runs(None, 10).expect("list")[0];
    assert_eq!(
        (summary.id.as_str(), summary.status.as_str()),
        (id.as_str(), "cancelled")
    );
}

#[test]
fn a_run_resumed_after_a_crash_keeps_its_pages_notes_and_contradictions() {
    let setup = Setup::new();
    let html = article("Harbour bridge", 12);
    let mut standard = start_args();
    standard["depth"] = json!("standard");
    {
        let mut registry =
            setup.registry(setup.group(), Pages::with(&[(ARTICLE, 200, html.clone())]));
        let mut turn = Turn::default();
        turn.call(&mut registry, "start_research", standard);
        turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
        let saved = turn.call(
            &mut registry,
            "add_note",
            json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
        );
        assert!(saved.contains("Saved as n1"), "{saved}");
        // The app quits here: no finish_turn, so the run stays open in the ledger.
    }
    let id = setup.only_run_id();
    let resumable = setup
        .storage
        .list_resumable_research_runs(None, 10)
        .expect("list");
    assert_eq!(resumable[0].id, id);

    let session = ResearchSession::resume(
        SqliteResearchStore::new(setup.storage.clone()),
        setup.clock.clone(),
        &id,
    )
    .expect("resume");
    let mut registry = setup.registry(setup.group().with_resumed(session), Pages::default());
    let mut turn = Turn::default();
    let again = turn.call(&mut registry, "start_research", start_args());
    assert!(again.contains("already going"), "{again}");
    let second = turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 2, "claim": "It cost little.", "quote": "Paragraph 7 explains how the harbour bridge was built over many years of careful work.", "source_id": "s1" }),
    );
    assert!(
        second.contains("Saved as n2"),
        "the resumed run reloaded the page: {second}"
    );
    let contradiction = turn.call(
        &mut registry,
        "record_contradiction",
        json!({ "first_note": "n1", "second_note": "n2", "summary": "Years or cheap" }),
    );
    assert!(
        contradiction.starts_with("TOOL RESULT (record_contradiction): Recorded c1"),
        "{contradiction}"
    );
    let missing = turn.call(
        &mut registry,
        "record_contradiction",
        json!({ "first_note": "n1", "second_note": "n9", "summary": "x" }),
    );
    assert!(missing.contains("There is no note n9"), "{missing}");
    let found = turn.call(&mut registry, "search_notes", json!({ "query": "cost" }));
    assert!(found.contains("n2 (s1): It cost little."), "{found}");
    assert!(!found.contains("n1 (s1)"), "{found}");
    let superseding = turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 2, "claim": "The cost is unclear.", "quote": "Paragraph 9 explains how the harbour bridge was built over many years of careful work.", "source_id": "s1", "supersedes": "n2" }),
    );
    assert!(superseding.contains("Saved as n3"), "{superseding}");
    assert!(
        !superseding.contains("Contradictions:"),
        "a superseded note settles it: {superseding}"
    );

    registry.finish_turn("Done [n1].", false, &mut Vec::new());
    assert!(
        setup
            .storage
            .list_resumable_research_runs(None, 10)
            .expect("list")
            .is_empty()
    );
}

#[test]
fn a_follow_up_without_a_run_searches_the_last_finished_run_of_the_chat() {
    let setup = Setup::new();
    {
        let pages = Pages::with(&[(ARTICLE, 200, article("Harbour bridge", 12))]);
        let mut registry = setup.registry(setup.group(), pages);
        let mut turn = Turn::default();
        turn.call(&mut registry, "start_research", start_args());
        turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
        turn.call(
            &mut registry,
            "add_note",
            json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
        );
        registry.finish_turn("Report [n1].", false, &mut Vec::new());
    }
    let mut registry = setup.registry(
        setup.group().with_prior_search(setup.storage.clone()),
        Pages::default(),
    );
    let mut turn = Turn::default();
    let found = turn.call(&mut registry, "search_notes", json!({ "query": "years" }));
    assert!(found.contains("n1 (s1): It took years."), "{found}");
    let none = turn.call(
        &mut registry,
        "search_notes",
        json!({ "query": "zeppelin" }),
    );
    assert!(
        none.contains("Nothing in the earlier research matches"),
        "{none}"
    );
    let mut lonely = setup.registry(setup.group(), Pages::default());
    let no_run = turn.call(&mut lonely, "search_notes", json!({ "query": "years" }));
    assert_eq!(
        no_run,
        "TOOL RESULT (search_notes): There is no research run."
    );
}

struct Refuse;

impl ResearchApprover for Refuse {
    fn approve(&self, _plan: &ResearchPlan) -> Option<ResearchPlan> {
        None
    }
}

#[test]
fn the_plan_is_approved_capped_or_refused_before_any_run_exists() {
    let setup = Setup::new();
    let mut registry = setup.registry(
        setup.group().with_approver(Arc::new(Refuse)),
        Pages::default(),
    );
    let mut turn = Turn::default();
    let refused = turn.call(&mut registry, "start_research", start_args());
    // The web loop's words for the card's Cancel, which both runtimes read from one file.
    let file: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../shared/fixtures/research/planRefused.json"
    ))
    .expect("fixture");
    let said = file["cases"][0]["expected"].clone();
    assert_eq!(serde_json::Value::String(refused), said);
    assert!(
        setup
            .storage
            .list_research_runs(None, 10)
            .expect("list")
            .is_empty()
    );

    let research = setup.group().with_max_depth(Depth::Quick);
    let mut registry = setup.registry(research, Pages::default());
    let mut args = start_args();
    args["depth"] = json!("deep");
    turn.call(&mut registry, "start_research", args);
    let id = setup.only_run_id();
    let saved = setup
        .storage
        .get_research_run(&id)
        .expect("get")
        .expect("run");
    assert_eq!(saved.summary.depth, "quick");

    let hidden = setup.registry(setup.group().with_model_start(false), Pages::default());
    let names: Vec<String> = hidden
        .specs()
        .iter()
        .map(|spec| spec.name().to_owned())
        .collect();
    assert!(!names.contains(&"start_research".to_owned()), "{names:?}");
    assert!(
        names.contains(&"record_contradiction".to_owned()),
        "{names:?}"
    );
}

#[test]
fn a_paywalled_paper_is_read_from_its_open_access_copy_and_the_run_keeps_both_addresses() {
    let setup = Setup::new();
    let abs = "https://arxiv.org/abs/2401.01234";
    let html = "https://arxiv.org/html/2401.01234";
    let pages = Pages::with(&[
        (abs, 200, "<html><head><title>Harbour bridges</title></head><body><p>A short abstract.</p></body></html>".to_owned()),
        (html, 200, article("Harbour bridges", 20)),
    ]);
    let mut registry = setup.registry(setup.group(), pages.clone());
    let mut turn = Turn::default();
    turn.call(&mut registry, "start_research", start_args());
    let read = turn.call(&mut registry, "read_url", json!({ "url": abs }));
    assert!(
        read.contains(&format!("\nOpen-Access Rescue: arxiv ({html})\n")),
        "{read}"
    );
    assert!(read.contains("Paragraph 19 explains"), "{read}");
    assert_eq!(pages.asked(), [abs, html]);
    let saved = turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
    );
    assert!(
        saved.contains("Saved as n1"),
        "the copy's text is what quotes are checked against: {saved}"
    );
    let events = setup
        .storage
        .load_research_events(&setup.only_run_id(), None)
        .expect("events");
    let settled = events
        .iter()
        .find(|row| row.kind == "sourceSettled")
        .expect("settled");
    let payload: Value = serde_json::from_str(&settled.payload_json).expect("json");
    assert_eq!(payload["url"], abs);
    assert_eq!(payload["oaProvider"], "arxiv");
    assert_eq!(payload["rescuedUrl"], html);
}

#[test]
fn receipts_shrink_a_noted_page_on_the_wire() {
    let setup = Setup::new();
    let pages = Pages::with(&[(ARTICLE, 200, article("Harbour bridge", 12))]);
    let mut registry = setup.registry(setup.group(), pages);
    let mut turn = Turn::default();
    turn.call(&mut registry, "start_research", start_args());
    let read = turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
    );
    let mut wire = vec![WireMessage::text("tool", read.clone())];
    registry.prepare_wire(&mut wire);
    assert!(wire[0].content.len() < read.len(), "{}", wire[0].content);
    assert!(wire[0].content.contains("n1"), "{}", wire[0].content);
}

#[test]
fn the_research_web_port_searches_and_reads_papers_through_the_rescue() {
    use draggy_agent_tools::research::DraggyResearchWeb;
    use draggy_research::ports::ResearchWeb;
    use draggy_research::types::SourceKind;

    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let abs = "https://arxiv.org/abs/2401.01234";
    let pages = Pages::with(&[
        (abs, 200, "<html><head><title>Harbour bridges</title></head><body><p>A short abstract.</p></body></html>".to_owned()),
        ("https://arxiv.org/html/2401.01234", 200, article("Harbour bridges", 20)),
    ]);
    let mut web = DraggyResearchWeb::new(Arc::new(OneHit), pages, runtime.handle().clone());
    let hits = web.search("harbour bridge", SourceKind::Web).expect("hits");
    assert_eq!(hits[0].url, ARTICLE);
    let page = web.read(abs).expect("page");
    assert_eq!(page.url, abs);
    assert!(page.text.contains("Paragraph 19 explains"), "{}", page.text);
    assert!(web.read("http://127.0.0.1/admin").is_err());
}

/// The `research_run` steps of the timeline; a run shows exactly one.
fn run_steps(steps: &[SearchStep]) -> Vec<&SearchStep> {
    steps
        .iter()
        .filter(|step| step.kind == "research_run")
        .collect()
}

fn run_step(steps: &[SearchStep]) -> &SearchStep {
    let found = run_steps(steps);
    assert_eq!(found.len(), 1, "{steps:?}");
    found[0]
}

fn view(step: &SearchStep) -> &Value {
    step.extra.get("researchRun").expect("a run view")
}

#[test]
fn the_run_step_follows_the_run_from_approval_to_the_report() {
    let setup = Setup::new();
    // A DOI page too short to hold the paper is read from its arXiv copy, on another host.
    let doi = "https://doi.org/10.48550/arXiv.2401.01234";
    let copy = "https://arxiv.org/html/2401.01234";
    let pages = Pages::with(&[
        (doi, 200, "<html><head><title>Harbour bridges</title></head><body><p>A short abstract.</p></body></html>".to_owned()),
        (copy, 200, article("Harbour bridges", 20)),
    ]);
    let updates: Arc<Mutex<Vec<SearchStep>>> = Arc::default();
    let heard = updates.clone();
    let research = setup
        .group()
        .with_on_update(Box::new(move |step: &SearchStep| {
            heard.lock().expect("updates").push(step.clone());
        }));
    let mut registry = setup.registry(research, pages);
    let mut turn = Turn::default();

    turn.call(&mut registry, "start_research", start_args());
    let id = setup.only_run_id();
    let step = run_step(&turn.steps);
    assert_eq!(step.id.as_deref(), Some(id.as_str()));
    assert_eq!(step.content.as_deref(), Some("Research"));
    assert_eq!(step.is_complete, Some(false));
    assert_eq!(view(step)["id"], json!(id));
    assert_eq!(view(step)["gathering"], json!(true));

    turn.call(
        &mut registry,
        "search_web",
        json!({ "query": "harbour bridge history" }),
    );
    let read = turn.call(&mut registry, "read_url", json!({ "url": doi }));
    assert!(read.contains("Open-Access Rescue: arxiv"), "{read}");
    let step = run_step(&turn.steps);
    assert_eq!(view(step)["sources"][0]["status"], "read");
    assert_eq!(view(step)["sources"][0]["rescuedUrl"], copy);
    let hosts = view(step)["hosts"].as_array().expect("hosts");
    assert!(
        hosts.contains(&json!("arxiv.org")),
        "the copy's host counts as contacted: {hosts:?}"
    );
    // The page showed as reading while it was fetched, before the call came back.
    assert!(
        updates
            .lock()
            .expect("updates")
            .iter()
            .any(|update| view(update)["sources"][0]["status"] == "reading")
    );

    turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
    );
    assert_eq!(view(run_step(&turn.steps))["notes"][0]["id"], "n1");
    turn.call(&mut registry, "finish_research", json!({}));
    assert_eq!(run_step(&turn.steps).is_complete, Some(false));

    registry.finish_turn("The bridge took years [n1].", false, &mut turn.steps);
    let step = run_step(&turn.steps);
    assert_eq!(step.is_complete, Some(true));
    assert!(view(step)["endedAt"].is_number(), "{step:?}");
    let last = updates.lock().expect("updates").last().cloned();
    assert_eq!(last.as_ref(), Some(step), "the host heard the final state");
}

#[test]
fn a_stopped_turn_closes_the_step_on_the_cancelled_run() {
    let setup = Setup::new();
    let mut registry = setup.registry(setup.group(), Pages::default());
    let mut turn = Turn::default();
    turn.call(&mut registry, "start_research", start_args());
    registry.finish_turn("", true, &mut turn.steps);
    let step = run_step(&turn.steps);
    assert_eq!(step.is_complete, Some(true));
    assert_eq!(view(step)["gathering"], json!(false));
}

#[test]
fn a_failed_turn_detaches_the_run_so_it_can_be_resumed() {
    let setup = Setup::new();
    let pages = Pages::with(&[(ARTICLE, 200, article("Harbour bridge", 12))]);
    let mut registry = setup.registry(setup.group(), pages);
    let mut turn = Turn::default();
    turn.call(&mut registry, "start_research", start_args());
    turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));

    registry.detach_turn(&mut turn.steps);
    let step = run_step(&turn.steps);
    assert_eq!(step.is_complete, Some(true));
    assert_eq!(view(step)["sources"][0]["status"], "read");
    assert_eq!(
        view(step)["gathering"],
        json!(true),
        "the run is left as it stood"
    );
    let resumable = setup
        .storage
        .list_resumable_research_runs(None, 10)
        .expect("list");
    assert_eq!(resumable[0].id, setup.only_run_id());
    let after = turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
    );
    assert_eq!(
        after,
        "TOOL RESULT (add_note): There is no research run. Call start_research first."
    );
}

/// A standard run with one page read and one note, left open as a crash leaves it.
fn crashed_run(setup: &Setup) -> String {
    let mut standard = start_args();
    standard["depth"] = json!("standard");
    let pages = Pages::with(&[(ARTICLE, 200, article("Harbour bridge", 12))]);
    let mut registry = setup.registry(setup.group(), pages);
    let mut turn = Turn::default();
    turn.call(&mut registry, "start_research", standard);
    turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    turn.call(
        &mut registry,
        "add_note",
        json!({ "sub_question": 1, "claim": "It took years.", "quote": QUOTE, "source_id": "s1" }),
    );
    setup.only_run_id()
}

fn resumed(setup: &Setup, id: &str) -> ResearchGroup<OwnedSqliteResearchStore, ManualClock> {
    let session = ResearchSession::resume(
        SqliteResearchStore::new(setup.storage.clone()),
        setup.clock.clone(),
        id,
    )
    .expect("resume");
    setup.group().with_resumed(session)
}

#[test]
fn a_resumed_run_says_where_it_stands_and_shows_its_step_again() {
    let setup = Setup::new();
    let id = crashed_run(&setup);
    let research = resumed(&setup, &id);
    let prompt = research.resume_prompt().expect("a prompt");
    let (said, footer) = prompt.split_once("\n\nRESEARCH: ").expect("a footer");
    assert_eq!(
        said,
        "This research run was interrupted and is resuming from its saved state: 1 pages read, 1 notes kept, 0 contradictions recorded. These sub-questions have no notes yet: What did it cost?. Search and read for them, and call add_note after each useful page. Do not repeat searches or pages listed below. Call finish_research when the sub-questions are covered or time runs out, then write the report."
    );
    assert!(
        footer.starts_with("How was the harbour bridge built?"),
        "{footer}"
    );

    let mut registry = setup.registry(research, Pages::default());
    let mut turn = Turn::default();
    turn.call(&mut registry, "search_notes", json!({ "query": "years" }));
    let step = run_step(&turn.steps);
    assert_eq!(step.id.as_deref(), Some(id.as_str()));
    assert_eq!(step.is_complete, Some(false));
    assert_eq!(view(step)["notes"][0]["id"], "n1");

    // A day the app was closed costs nothing. A day it was open spends the budget, and the model is told to write.
    let day = 24 * 60 * 60 * 1000;
    setup.clock.advance(day);
    let research = resumed(&setup, &id);
    assert_eq!(research.resume_prompt().expect("a prompt"), prompt);
    setup.clock.advance(day);
    let late = research.resume_prompt().expect("a prompt");
    assert!(
        late.contains("0 contradictions recorded. Gathering is over. Call finish_research now, then write the report from the notes it returns.\n\nRESEARCH: "),
        "{late}"
    );
}

#[test]
fn a_resumed_run_that_ends_without_a_call_still_shows_its_settled_step() {
    let setup = Setup::new();
    let id = crashed_run(&setup);
    let mut registry = setup.registry(resumed(&setup, &id), Pages::default());
    let mut steps = Vec::new();
    registry.finish_turn("Done [n1].", false, &mut steps);
    let step = run_step(&steps);
    assert_eq!(step.is_complete, Some(true));
    assert_eq!(step.content.as_deref(), Some("Research"));
    assert!(
        resumed(&setup, &id).resume_prompt().is_none(),
        "a settled run does not carry on"
    );
}
