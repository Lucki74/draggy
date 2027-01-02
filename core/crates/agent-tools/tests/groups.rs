//! The registry contract and every tool group, offline: fake pages, fake video, temp folders and a temp database.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use draggy_agent::agent_loop::{
    MAX_TURN_IMAGES, PlanItem, PlanStatus, ToolContext, ToolRuntime, WireMessage,
};
use draggy_agent::permissions::ToolAnnotations;
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::documents::{DocumentsGroup, PdfWriter};
use draggy_agent_tools::memory::{ChatSearch, MemoryGroup, StorageChatSearch};
use draggy_agent_tools::plan::PlanGroup;
use draggy_agent_tools::skills::{FsSkillSource, SkillsGroup};
use draggy_agent_tools::video::{
    ChatVideo, Frame, Frames, ImportedVideo, VideoBackend, VideoGroup,
};
use draggy_agent_tools::web::{
    Found, KeylessSearch, SEARCH_FAILURE_BUDGET, SearchBackend, WebGroup,
};
use draggy_agent_tools::{TextLookup, ToolGroup, ToolRegistry, ToolSpec, parse_specs};
use draggy_media::{Segment, SegmentKind, Thresholds, VideoIndex, VideoMeta};
use draggy_storage::{Chat, SearchHit, Storage};
use draggy_tools::fs_guard::Guard;
use draggy_tools::skills::Roots;
use draggy_web::http::{HttpClient, HttpError, HttpRequest, HttpResponse};
use draggy_web::page::{Hop, PageSource, RawPage};
use draggy_web::search::{Search, Status, SystemClock};
use draggy_web::sources::SourceResult;
use serde_json::{Value, json};

// ---------------------------------------------------------------------------------------------------------------
// A turn to run calls in
// ---------------------------------------------------------------------------------------------------------------

#[derive(Default)]
struct Ids(usize);

impl draggy_agent::agent_loop::IdSource for Ids {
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
    images: Vec<String>,
    plan: Option<Vec<PlanItem>>,
}

impl Turn {
    fn call(&mut self, registry: &mut ToolRegistry, name: &str, args: Value) -> String {
        let mut ctx = ToolContext {
            steps: &mut self.steps,
            ids: &mut self.ids,
            cancel: &self.cancel,
            plan: None,
            images: std::mem::take(&mut self.images),
            show: None,
        };
        let result = registry.run(name, &args, &mut ctx);
        self.images = ctx.images;
        self.plan = ctx.plan;
        result
    }

    fn step(&self, kind: &str) -> &SearchStep {
        self.steps
            .iter()
            .find(|step| step.kind == kind)
            .unwrap_or_else(|| panic!("no {kind} step in {:?}", self.steps))
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Registry
// ---------------------------------------------------------------------------------------------------------------

/// A group that echoes its arguments, raises the loop cap and marks the wire, to watch the registry forward.
struct Echo {
    specs: Vec<ToolSpec>,
    wired: Arc<AtomicUsize>,
}

impl Echo {
    fn new(wired: Arc<AtomicUsize>) -> Self {
        let specs = parse_specs(
            &json!([{
                "type": "function",
                "function": {
                    "name": "echo",
                    "description": "Says it back.",
                    "parameters": { "type": "object", "properties": { "say": { "type": "string" } }, "required": ["say"] }
                },
                "annotations": { "readOnly": true, "destructive": false, "idempotent": true, "openWorld": false, "sandboxed": false, "executes": false }
            }])
            .to_string(),
        );
        Self { specs, wired }
    }
}

impl ToolGroup for Echo {
    fn group(&self) -> &'static str {
        "echo"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        _name: &str,
        args: &Value,
        _ctx: &mut ToolContext<'_>,
        _text: &dyn TextLookup,
    ) -> String {
        format!(
            "TOOL RESULT (echo): {}",
            args["say"].as_str().unwrap_or_default()
        )
    }

    fn prepare_wire(&mut self, _wire: &mut [WireMessage]) {
        self.wired.fetch_add(1, Ordering::SeqCst);
    }

    fn loop_limit(&self, base: usize) -> usize {
        base * 3
    }
}

fn registry_with_echo() -> (ToolRegistry, Arc<AtomicUsize>) {
    let wired = Arc::new(AtomicUsize::new(0));
    let registry = ToolRegistry::new()
        .with_group(PlanGroup::new())
        .with_group(Echo::new(Arc::clone(&wired)));
    (registry, wired)
}

#[test]
fn an_unknown_tool_names_the_ones_there_are_and_counts_as_failed() {
    let (mut registry, _) = registry_with_echo();
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "fly", json!({}));
    assert_eq!(
        result,
        "TOOL ERROR: There is no tool called \"fly\". Available tools: update_plan, echo."
    );
    assert!(registry.last_failed());
    assert_eq!(registry.annotations("fly"), ToolAnnotations::default());
}

#[test]
fn a_filtered_tool_is_not_there_and_reads_as_cautious() {
    let (registry, _) = registry_with_echo();
    let mut registry = registry.with_allowed_groups(["echo"]);
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "update_plan", json!({ "steps": "[ ] One" }));
    assert_eq!(
        result,
        "TOOL RESULT (update_plan): This tool is not available here."
    );
    assert!(!registry.last_failed());
    assert!(turn.steps.is_empty());
    assert_eq!(
        registry.annotations("update_plan"),
        ToolAnnotations::default()
    );
    let names: Vec<String> = registry
        .definitions()
        .into_iter()
        .map(|definition| definition.function.name)
        .collect();
    assert_eq!(names, ["echo"]);
    assert!(registry.annotations("echo").read_only);
    assert_eq!(registry.loop_limit(10), 30);
}

#[test]
fn an_allowed_tool_list_hides_the_rest() {
    let (registry, _) = registry_with_echo();
    let mut registry = registry.with_allowed_tools(["update_plan"]);
    let mut turn = Turn::default();
    assert_eq!(
        turn.call(&mut registry, "echo", json!({ "say": "hi" })),
        "TOOL RESULT (echo): This tool is not available here."
    );
    assert_eq!(registry.specs().len(), 1);
    assert_eq!(registry.specs()[0].name(), "update_plan");
}

#[test]
fn absent_null_and_empty_required_arguments_are_refused() {
    let (mut registry, _) = registry_with_echo();
    let mut turn = Turn::default();
    for args in [
        json!({}),
        json!({ "say": null }),
        json!({ "say": "" }),
        json!("not an object"),
    ] {
        assert_eq!(
            turn.call(&mut registry, "echo", args.clone()),
            "TOOL ERROR (echo): missing required argument(s): say.",
            "{args}"
        );
        assert!(registry.last_failed());
    }
    assert_eq!(
        turn.call(&mut registry, "echo", json!({ "say": 0 })),
        "TOOL RESULT (echo): "
    );
    assert!(!registry.last_failed(), "a success clears the last failure");
}

#[test]
fn the_wire_and_the_loop_cap_reach_every_group() {
    let (mut registry, wired) = registry_with_echo();
    registry.prepare_wire(&mut []);
    assert_eq!(wired.load(Ordering::SeqCst), 1);
    assert_eq!(registry.loop_limit(10), 30);
    assert_eq!(ToolRegistry::new().loop_limit(10), 10);
}

#[test]
fn missing_arguments_match_the_shared_fixture() {
    let specs: Vec<ToolSpec> = [
        include_str!("../../../../shared/tools/files.json"),
        include_str!("../../../../shared/tools/documents.json"),
        include_str!("../../../../shared/tools/commands.json"),
        include_str!("../../../../shared/tools/web.json"),
    ]
    .into_iter()
    .flat_map(parse_specs)
    .collect();
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../shared/fixtures/tools/missing-arguments.json"
    ))
    .expect("the fixture");
    for case in fixture["cases"].as_array().expect("cases") {
        let input = &case["input"];
        let spec = specs
            .iter()
            .find(|spec| input["tool"] == spec.name())
            .expect("a tool");
        assert_eq!(
            json!(spec.missing_args(&input["args"])),
            case["expected"]["missing"],
            "{}",
            case["name"]
        );
    }
}

#[test]
fn every_shared_spec_parses_with_its_required_arguments() {
    let files = [
        include_str!("../../../../shared/tools/plan.json"),
        include_str!("../../../../shared/tools/skills.json"),
        include_str!("../../../../shared/tools/web.json"),
        include_str!("../../../../shared/tools/documents.json"),
        include_str!("../../../../shared/tools/video.json"),
        include_str!("../../../../shared/tools/memory.json"),
    ];
    let specs: Vec<ToolSpec> = files.iter().flat_map(|file| parse_specs(file)).collect();
    let names: Vec<&str> = specs.iter().map(ToolSpec::name).collect();
    assert_eq!(
        names,
        [
            "update_plan",
            "use_skill",
            "search_web",
            "read_url",
            "create_file",
            "video_info",
            "video_view",
            "video_frame",
            "save_memory",
            "search_chats"
        ]
    );
    let create = &specs[4];
    assert_eq!(create.required_args(), ["filename", "content"]);
    assert!(create.annotations.sandboxed && !create.annotations.read_only);
}

// ---------------------------------------------------------------------------------------------------------------
// Plan
// ---------------------------------------------------------------------------------------------------------------

#[test]
fn a_plan_is_recorded_and_announced_once() {
    let mut registry = ToolRegistry::new().with_group(PlanGroup::new());
    let mut turn = Turn::default();
    assert_eq!(
        turn.call(&mut registry, "update_plan", json!({ "steps": "   " })),
        "TOOL RESULT (update_plan): That plan was empty. Send one step per line."
    );
    assert!(turn.plan.is_none());

    let result = turn.call(
        &mut registry,
        "update_plan",
        json!({ "steps": "[x] Read the config\n[>] Change the port\n- Run the tests" }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (update_plan): Plan recorded, 1 of 3 done. The user can see it and may edit it.\n[x] Read the config\n[>] Change the port\n[ ] Run the tests"
    );
    let plan = turn.plan.clone().expect("the plan goes to the host");
    assert_eq!(plan[1].status, PlanStatus::Doing);
    assert_eq!(turn.step("plan").content.as_deref(), Some("Planned **3**"));

    turn.call(
        &mut registry,
        "update_plan",
        json!({ "steps": "[x] One\n[x] Two" }),
    );
    assert_eq!(
        turn.steps.iter().filter(|step| step.kind == "plan").count(),
        1
    );
    assert_eq!(turn.plan.expect("updated").len(), 2);
}

// ---------------------------------------------------------------------------------------------------------------
// Skills
// ---------------------------------------------------------------------------------------------------------------

fn skill_folder() -> tempfile::TempDir {
    let dir = tempfile::tempdir().expect("temp dir");
    let skill = dir.path().join("invoices");
    std::fs::create_dir_all(skill.join("templates")).expect("skill folder");
    std::fs::write(
        skill.join("SKILL.md"),
        "---\nname: Invoices\ndescription: How we write an invoice.\n---\n\nAlways put the date first.\n",
    )
    .expect("skill file");
    std::fs::write(skill.join("templates").join("report.md"), "# Report").expect("template");
    dir
}

fn skills_registry(folder: &Path) -> ToolRegistry {
    let roots = Roots {
        user: Some(folder.to_path_buf()),
        ..Roots::default()
    };
    let source = FsSkillSource::new(roots, BTreeMap::new());
    ToolRegistry::new().with_group(SkillsGroup::new(Box::new(source), ""))
}

#[test]
fn a_skill_loads_its_instructions_and_stays_loaded() {
    let folder = skill_folder();
    let mut registry = skills_registry(folder.path());
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "use_skill", json!({ "id": "invoices" }));
    assert!(
        result
            .starts_with("TOOL RESULT (use_skill):\nSKILL: Invoices\n\nAlways put the date first."),
        "{result}"
    );
    assert!(result.contains("- templates/report.md"), "{result}");
    let step = turn.step("skill");
    assert_eq!(step.content.as_deref(), Some("Used **Invoices**"));
    assert_eq!(step.is_complete, Some(true));
    assert_eq!(step.extra["skill"], "invoices");
}

#[test]
fn a_skill_file_is_read_once_and_a_missing_skill_is_an_error_step() {
    let folder = skill_folder();
    let mut registry = skills_registry(folder.path());
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "use_skill",
        json!({ "id": "invoices", "file": " templates/report.md " }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (use_skill):\nSKILL FILE: invoices/templates/report.md\n\n# Report"
    );
    assert_eq!(
        turn.steps[0].content.as_deref(),
        Some("Used **invoices/templates/report.md**")
    );
    assert!(!turn.steps[0].extra.contains_key("skill"));

    let missing = turn.call(&mut registry, "use_skill", json!({ "id": "nope" }));
    assert_eq!(
        missing,
        "TOOL RESULT (use_skill): There is no skill called \"nope\"."
    );
    assert_eq!(turn.steps[1].kind, "error");
}

// ---------------------------------------------------------------------------------------------------------------
// Web
// ---------------------------------------------------------------------------------------------------------------

#[derive(Default)]
struct FakeWeb {
    pages: HashMap<String, RawPage>,
    fetches: Arc<AtomicUsize>,
}

impl FakeWeb {
    fn page(mut self, url: &str, content_type: &str, bytes: Vec<u8>) -> Self {
        self.pages.insert(
            url.to_owned(),
            RawPage {
                status: 200,
                content_type: content_type.to_owned(),
                final_url: url.to_owned(),
                bytes,
                cut: false,
            },
        );
        self
    }
}

impl PageSource for FakeWeb {
    fn fetch(&self, url: &str) -> impl Future<Output = Result<Hop, HttpError>> + Send {
        self.fetches.fetch_add(1, Ordering::SeqCst);
        let page = self.pages.get(url).cloned();
        async move {
            page.map(Hop::Page)
                .ok_or_else(|| HttpError::Failed("no such page".to_owned()))
        }
    }
}

const ARTICLE: &str = "https://example.com/article";

fn article_html(paragraphs: usize) -> Vec<u8> {
    let body: String = (0..paragraphs)
        .map(|at| format!("<p>Paragraph {at} explains how the harbour bridge was built over many years of careful work.</p>"))
        .collect();
    format!(
        "<html lang=\"en\"><head><title>Harbour bridge</title><meta property=\"og:site_name\" content=\"Example News\">\
         <meta name=\"author\" content=\"Ada Lovelace\"></head><body><article>{body}</article></body></html>"
    )
    .into_bytes()
}

/// A one-page PDF that says `Hello`, with a correct cross-reference table.
fn tiny_pdf() -> Vec<u8> {
    let content = "BT /F1 12 Tf 72 720 Td (Hello) Tj ET\n";
    let objects = [
        "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
        "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_owned(),
        "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>".to_owned(),
        format!("<< /Length {} >>\nstream\n{content}endstream", content.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
    ];
    let mut out = String::from("%PDF-1.4\n");
    let mut offsets = Vec::new();
    for (at, object) in objects.iter().enumerate() {
        offsets.push(out.len());
        out.push_str(&format!("{} 0 obj\n{object}\nendobj\n", at + 1));
    }
    let table = out.len();
    out.push_str(&format!(
        "xref\n0 {}\n0000000000 65535 f \n",
        objects.len() + 1
    ));
    for offset in offsets {
        out.push_str(&format!("{offset:010} 00000 n \n"));
    }
    out.push_str(&format!(
        "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{table}\n%%EOF\n",
        objects.len() + 1
    ));
    out.into_bytes()
}

fn web_registry(source: FakeWeb, runtime: &tokio::runtime::Runtime) -> ToolRegistry {
    ToolRegistry::new().with_group(WebGroup::new(source, runtime.handle().clone()))
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Runtime::new().expect("runtime")
}

#[test]
fn a_page_reads_as_markdown_with_its_facts() {
    let runtime = runtime();
    let mut registry = web_registry(
        FakeWeb::default().page(ARTICLE, "text/html", article_html(12)),
        &runtime,
    );
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    assert!(
        result.starts_with("TOOL RESULT (read_url):\nTitle: Harbour bridge\n"),
        "{result}"
    );
    assert!(result.contains("\nSite: Example News\n"), "{result}");
    assert!(result.contains("\nAuthor: Ada Lovelace\n"), "{result}");
    assert!(result.contains("\nContent:\n"), "{result}");
    assert!(
        result.contains("Paragraph 11 explains how the harbour bridge"),
        "{result}"
    );
    assert!(!registry.last_failed());
    let step = turn.step("reading");
    assert_eq!(
        step.content.as_deref(),
        Some(format!("Read **{ARTICLE}**").as_str())
    );
    assert_eq!(step.is_complete, Some(true));
    assert_eq!(step.extra["retryUrl"], ARTICLE);
}

#[test]
fn a_page_read_for_marks_is_named_and_proves_the_statements_from_it() {
    let runtime = runtime();
    let mut source = FakeWeb::default().page(ARTICLE, "text/html", article_html(12));
    let answered = "https://example.org/moved";
    answered.clone_into(&mut source.pages.get_mut(ARTICLE).unwrap().final_url);
    let group = WebGroup::new(source, runtime.handle().clone()).with_marks(2);
    let mut registry = ToolRegistry::new().with_group(group);
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    let request = "Source id: s3. In your answer, put [s3] after each fact from this page, also in lists and tables.";
    assert!(
        result.starts_with(&format!(
            "TOOL RESULT (read_url):\n{request}\nTitle: Harbour bridge\n"
        )),
        "{result}"
    );
    let cited = json!({"id": "s3", "title": "Harbour bridge", "url": answered, "passages": []});
    assert_eq!(turn.step("reading").extra["cited"], cited);

    let reply = "The harbour bridge was built over many years [s3]. It is painted green [s3].";
    let checked = registry.check_marks(reply, false, &mut turn.steps);
    assert_eq!(
        checked.as_deref(),
        Some("The harbour bridge was built over many years. [s3.1] It is painted green.")
    );
    let passages = &turn.step("reading").extra["cited"]["passages"];
    assert_eq!(
        passages[0][0],
        "Paragraph 0 explains how the harbour bridge was built over many years of careful work."
    );
}

#[test]
fn without_marks_a_reply_is_left_as_it_is() {
    let runtime = runtime();
    let mut registry = web_registry(FakeWeb::default(), &runtime);
    let checked = registry.check_marks("Row [s1].", false, &mut Vec::new());
    assert_eq!(checked, None);
}

#[test]
fn a_long_page_comes_in_parts_from_one_fetch() {
    let runtime = runtime();
    let source = FakeWeb::default().page(ARTICLE, "text/html", article_html(400));
    let fetches = Arc::clone(&source.fetches);
    let mut registry = web_registry(source, &runtime);
    let mut turn = Turn::default();
    let first = turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    assert!(
        first.contains("More follows: call read_url again with the same url and page=2"),
        "{first}"
    );
    let second = turn.call(
        &mut registry,
        "read_url",
        json!({ "url": ARTICLE, "page": "2" }),
    );
    assert!(second.contains("\nPage 2 of "), "{second}");
    assert_eq!(
        fetches.load(Ordering::SeqCst),
        1,
        "the second part comes from the cache"
    );
}

#[test]
fn a_pdf_is_read_as_text() {
    let runtime = runtime();
    let url = "https://example.com/paper.pdf";
    let mut registry = web_registry(
        FakeWeb::default().page(url, "application/pdf", tiny_pdf()),
        &runtime,
    );
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "read_url", json!({ "url": url }));
    assert!(
        result.ends_with("Content:\n--- Page 1 ---\nHello"),
        "{result}"
    );
}

#[test]
fn a_local_address_is_refused_without_a_fetch() {
    let runtime = runtime();
    let source = FakeWeb::default();
    let fetches = Arc::clone(&source.fetches);
    let mut registry = web_registry(source, &runtime);
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "read_url",
        json!({ "url": "http://127.0.0.1/admin" }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (read_url): Refused: that address is on this machine or its local network, which is not reachable from here. Only public web pages can be read."
    );
    assert_eq!(fetches.load(Ordering::SeqCst), 0);
    assert_eq!(turn.steps[0].kind, "error");
    assert_eq!(turn.steps[0].is_complete, Some(true));
}

#[test]
fn a_verification_wall_is_named_once_with_the_link() {
    let runtime = runtime();
    let wall = b"<html><head><title>Just a moment...</title></head><body>Checking your browser before accessing.</body></html>";
    let mut registry = web_registry(
        FakeWeb::default().page(ARTICLE, "text/html", wall.to_vec()),
        &runtime,
    );
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    assert_eq!(
        result,
        format!(
            "TOOL RESULT (read_url): This page is behind a human-verification challenge (such as Cloudflare) and cannot be read automatically. Do not retry this URL or try to work around the check. Tell the user the page needs them to open it and pass the check themselves, and give them the link: {ARTICLE}"
        )
    );
    let kinds: Vec<&str> = turn.steps.iter().map(|step| step.kind.as_str()).collect();
    assert_eq!(kinds, ["error", "error"]);
    assert_eq!(
        turn.steps[1].content.as_deref(),
        Some(format!("This page needs you to pass a verification check: {ARTICLE}").as_str())
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_page_read_from_inside_the_runtime_does_not_deadlock() {
    let mut registry = ToolRegistry::new().with_group(WebGroup::new(
        FakeWeb::default(),
        tokio::runtime::Handle::current(),
    ));
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "read_url", json!({ "url": ARTICLE }));
    assert_eq!(
        result,
        "TOOL RESULT (read_url): That page could not be fetched."
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Search
// ---------------------------------------------------------------------------------------------------------------

/// Answers every search with the same `Found` and counts the searches it ran.
struct FakeSearch {
    found: Found,
    calls: Arc<AtomicUsize>,
}

impl SearchBackend for FakeSearch {
    fn search<'a>(
        &'a self,
        _query: &'a str,
        _source: &'a str,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Found> + Send + 'a>> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Box::pin(std::future::ready(self.found.clone()))
    }
}

fn found(results: Vec<SourceResult>, status: Status) -> Found {
    Found {
        provider: (!results.is_empty()).then(|| "bing, mojeek".to_owned()),
        results,
        tried: vec!["bing".to_owned(), "mojeek".to_owned()],
        status,
    }
}

fn search_registry(
    found: Found,
    runtime: &tokio::runtime::Runtime,
) -> (ToolRegistry, Arc<AtomicUsize>) {
    let calls = Arc::new(AtomicUsize::new(0));
    let backend = FakeSearch {
        found,
        calls: Arc::clone(&calls),
    };
    let group =
        WebGroup::new(FakeWeb::default(), runtime.handle().clone()).with_search(Arc::new(backend));
    (ToolRegistry::new().with_group(group), calls)
}

fn paper() -> SourceResult {
    SourceResult {
        title: "Attention Is All You Need".to_owned(),
        url: "https://doi.org/10.48550/arxiv.1706.03762".to_owned(),
        snippet: "The dominant sequence transduction models.".to_owned(),
        source: "arxiv",
        year: Some(2017),
        authors: Some("Ashish Vaswani, Noam Shazeer, Niki Parmar, et al.".to_owned()),
        doi: Some("10.48550/arxiv.1706.03762".to_owned()),
        pdf: None,
    }
}

#[test]
fn search_web_is_offered_only_with_a_backend() {
    let runtime = runtime();
    let names = |registry: &ToolRegistry| -> Vec<String> {
        registry
            .specs()
            .iter()
            .map(|spec| spec.name().to_owned())
            .collect()
    };
    assert_eq!(
        names(&web_registry(FakeWeb::default(), &runtime)),
        ["read_url"]
    );
    let (registry, _) = search_registry(found(Vec::new(), Status::Empty), &runtime);
    assert_eq!(names(&registry), ["search_web", "read_url"]);
}

/// `shared/fixtures/tools/repeated-search.json` pins for both runtimes which second search is the first one again.
#[test]
fn only_the_same_search_again_gets_the_first_results() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../shared/fixtures/tools/repeated-search.json"
    ))
    .expect("the fixture");
    let runtime = runtime();
    for source in ["web", "papers"] {
        for case in fixture["cases"].as_array().expect("cases") {
            let (mut registry, calls) = search_registry(found(vec![paper()], Status::Ok), &runtime);
            let mut turn = Turn::default();
            for query in [&case["input"]["first"], &case["input"]["second"]] {
                turn.call(
                    &mut registry,
                    "search_web",
                    json!({ "query": query, "source": source }),
                );
            }
            let repeat = calls.load(Ordering::SeqCst) == 1;
            assert_eq!(
                json!({ "repeat": repeat }),
                case["expected"],
                "{} ({source})",
                case["name"]
            );
        }
    }
}

#[test]
fn search_web_formats_results_and_shows_searching_then_results() {
    let runtime = runtime();
    let (mut registry, _) = search_registry(found(vec![paper()], Status::Ok), &runtime);
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "search_web",
        json!({ "query": "transformers", "source": " Papers " }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (search_web, via bing, mojeek):\n[Result #1] Attention Is All You Need\nDomain: doi.org\nURL: https://doi.org/10.48550/arxiv.1706.03762\nSource: arxiv\nYear: 2017\nAuthors: Ashish Vaswani, Noam Shazeer, Niki Parmar, et al.\nDOI: 10.48550/arxiv.1706.03762\nSnippet: The dominant sequence transduction models.\n\nRead the most relevant URL(s) with read_url when you need the full text. If you already have enough to answer, stop calling tools and reply."
    );
    let searching = turn.step("searching");
    assert_eq!(
        searching.content.as_deref(),
        Some("Searched for **transformers**")
    );
    assert_eq!(searching.is_complete, Some(true));
    assert_eq!(searching.extra["tool"], "search_web");
    let results = turn.step("results");
    assert_eq!(
        results.content.as_deref(),
        Some("Search results for **transformers** · bing, mojeek")
    );
    let card = &results.results.as_ref().unwrap()[0];
    assert_eq!(card.extra["year"], 2017);
    assert_eq!(card.extra["source"], "arxiv");
}

#[test]
fn search_web_answers_a_repeat_in_the_turn_from_memory() {
    let runtime = runtime();
    let (mut registry, calls) = search_registry(found(vec![paper()], Status::Ok), &runtime);
    let mut turn = Turn::default();
    turn.call(
        &mut registry,
        "search_web",
        json!({ "query": "Rust's borrow-checker?" }),
    );
    let repeat = turn.call(
        &mut registry,
        "search_web",
        json!({ "query": "rust s borrow checker" }),
    );
    assert!(
        repeat.starts_with("TOOL RESULT (search_web): You already searched for \"rust s borrow checker\" in this turn."),
        "{repeat}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    // The same words in another source are another search.
    turn.call(
        &mut registry,
        "search_web",
        json!({ "query": "rust s borrow checker", "source": "code" }),
    );
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[test]
fn search_web_switches_itself_off_after_three_empty_searches() {
    let runtime = runtime();
    let (mut registry, calls) = search_registry(found(Vec::new(), Status::Blocked), &runtime);
    let mut turn = Turn::default();
    let first = turn.call(&mut registry, "search_web", json!({ "query": "one" }));
    assert!(first.contains("The search was blocked") && first.contains("(tried bing, mojeek)"));
    assert!(
        first.ends_with("do not conclude that nothing exists."),
        "{first}"
    );
    turn.call(&mut registry, "search_web", json!({ "query": "two" }));
    let third = turn.call(&mut registry, "search_web", json!({ "query": "three" }));
    assert!(
        third.ends_with("say which parts you could not check."),
        "{third}"
    );
    let fourth = turn.call(&mut registry, "search_web", json!({ "query": "four" }));
    assert!(
        fourth.contains("searching has been switched off for this reply"),
        "{fourth}"
    );
    assert_eq!(calls.load(Ordering::SeqCst), SEARCH_FAILURE_BUDGET);
    assert_eq!(
        turn.steps
            .iter()
            .filter(|step| step.kind == "error")
            .count(),
        3
    );
}

#[test]
fn search_web_and_read_url_may_run_beside_other_calls() {
    let runtime = runtime();
    let group = WebGroup::new(FakeWeb::default(), runtime.handle().clone()).with_search(Arc::new(
        FakeSearch {
            found: found(Vec::new(), Status::Empty),
            calls: Arc::default(),
        },
    ));
    let concurrent = group
        .concurrent()
        .expect("the web group runs beside other calls");
    assert!(concurrent.is_concurrent("search_web"));
    assert!(concurrent.is_concurrent("read_url"));
}

/// Every engine answers its own result page with one link.
struct Engines;

impl HttpClient for Engines {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl std::future::Future<Output = Result<HttpResponse, HttpError>> + Send {
        let body = if request.url.starts_with("https://html.duckduckgo.com/") {
            r#"<div class="result"><a class="result__a" href="https://www.rust-lang.org/">Rust</a><div class="result__snippet">A language.</div></div>"#
        } else {
            "<html><body></body></html>"
        };
        std::future::ready(Ok(HttpResponse {
            status: 200,
            body: body.to_owned(),
            final_url: request.url,
        }))
    }
}

#[test]
fn keyless_search_runs_web_search_through_the_engines() {
    let runtime = runtime();
    let backend = KeylessSearch::new(
        Arc::new(Search::new(Engines, SystemClock)),
        Engines,
        "3.0.0",
    );
    let group =
        WebGroup::new(FakeWeb::default(), runtime.handle().clone()).with_search(Arc::new(backend));
    let mut registry = ToolRegistry::new().with_group(group);
    let mut turn = Turn::default();
    let result = turn.call(&mut registry, "search_web", json!({ "query": "rust" }));
    assert!(
        result.starts_with(
            "TOOL RESULT (search_web, via duckduckgo):\n[Result #1] Rust\nDomain: rust-lang.org\n"
        ),
        "{result}"
    );
}

// ---------------------------------------------------------------------------------------------------------------
// Documents
// ---------------------------------------------------------------------------------------------------------------

#[derive(Default)]
struct FakePdf(Arc<std::sync::Mutex<Vec<(PathBuf, String)>>>);

impl PdfWriter for FakePdf {
    fn write_pdf(&mut self, path: &Path, content: &str) -> Result<(), String> {
        self.0
            .lock()
            .expect("lock")
            .push((path.to_path_buf(), content.to_owned()));
        std::fs::write(path, b"%PDF-1.4").map_err(|error| error.to_string())
    }
}

#[test]
fn a_markdown_file_is_written_and_reported() {
    let folder = tempfile::tempdir().expect("temp dir");
    let target = folder.path().join("created");
    let mut registry = ToolRegistry::new().with_group(DocumentsGroup::new(target.clone(), false));
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "create_file",
        json!({ "filename": "../notes.md", "content": "# Notes" }),
    );
    let written = target.join("notes.md");
    assert_eq!(
        result,
        format!(
            "TOOL RESULT (create_file): Saved to {}. Mention the file in your reply so the user knows it was created.",
            written.display()
        )
    );
    assert_eq!(
        std::fs::read_to_string(&written).expect("written"),
        "# Notes"
    );
    let step = turn.step("create_file");
    assert_eq!(step.content.as_deref(), Some("Created **../notes.md**"));
    assert_eq!(
        step.filepath.as_deref(),
        Some(written.to_string_lossy().as_ref())
    );
    assert_eq!(step.extra["fileContent"], "# Notes");
}

#[test]
fn office_files_are_built_from_markdown() {
    let folder = tempfile::tempdir().expect("temp dir");
    let mut registry =
        ToolRegistry::new().with_group(DocumentsGroup::new(folder.path().to_path_buf(), false));
    let mut turn = Turn::default();
    for name in ["report.docx", "table.xlsx", "deck.pptx"] {
        let content = "# Title\n\n| A | B |\n| - | - |\n| 1 | 2 |\n\nBody text.";
        let result = turn.call(
            &mut registry,
            "create_file",
            json!({ "filename": name, "content": content }),
        );
        assert!(
            result.starts_with("TOOL RESULT (create_file): Saved to "),
            "{name}: {result}"
        );
        let bytes = std::fs::read(folder.path().join(name)).expect("written");
        assert!(bytes.starts_with(b"PK"), "{name} is a zip package");
    }
}

#[test]
fn unsafe_names_are_refused_and_the_step_fails() {
    let folder = tempfile::tempdir().expect("temp dir");
    let mut registry =
        ToolRegistry::new().with_group(DocumentsGroup::new(folder.path().to_path_buf(), false));
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "create_file",
        json!({ "filename": "setup.bat", "content": "echo" }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (create_file): Failed to create file: Refused to write setup.bat: Draggy does not create executable or script files that Windows would run on a double-click. Use a .txt or .md extension instead."
    );
    assert!(registry.last_failed());
    let step = turn.step("error");
    assert_eq!(
        step.content.as_deref(),
        Some("Could not create **setup.bat**")
    );
    assert!(
        step.extra["reason"]
            .as_str()
            .is_some_and(|reason| reason.starts_with("Refused to write"))
    );

    let colon = turn.call(
        &mut registry,
        "create_file",
        json!({ "filename": "D:x.md", "content": "x" }),
    );
    assert_eq!(
        colon,
        "TOOL RESULT (create_file): Failed to create file: That file name is not usable."
    );
    assert_eq!(std::fs::read_dir(folder.path()).expect("listed").count(), 0);
}

#[test]
fn a_pdf_needs_a_writer_and_the_open_step_is_reused() {
    let folder = tempfile::tempdir().expect("temp dir");
    let mut registry =
        ToolRegistry::new().with_group(DocumentsGroup::new(folder.path().to_path_buf(), true));
    let mut turn = Turn::default();
    let without = turn.call(
        &mut registry,
        "create_file",
        json!({ "filename": "a.pdf", "content": "# A" }),
    );
    assert!(
        without.starts_with(
            "TOOL RESULT (create_file): Failed to create file: PDF files cannot be made here."
        ),
        "{without}"
    );

    let printed = FakePdf::default();
    let calls = Arc::clone(&printed.0);
    let mut registry = ToolRegistry::new().with_group(
        DocumentsGroup::new(folder.path().to_path_buf(), true).with_pdf_writer(Box::new(printed)),
    );
    let mut turn = Turn::default();
    turn.steps.push(SearchStep {
        id: Some("streaming".to_owned()),
        kind: "create_file".to_owned(),
        is_complete: Some(false),
        ..SearchStep::default()
    });
    let result = turn.call(
        &mut registry,
        "create_file",
        json!({ "filename": "a.pdf", "content": "# A" }),
    );
    let written = folder.path().join("a.pdf");
    assert_eq!(
        result,
        format!(
            "TOOL RESULT (create_file): Saved to {}. It is in this chat's folder, where run_command runs, so use the bare file name there. Mention the file in your reply so the user knows it was created.",
            written.display()
        )
    );
    assert_eq!(*calls.lock().expect("lock"), [(written, "# A".to_owned())]);
    assert_eq!(turn.steps.len(), 1, "the streaming step is the one settled");
    assert_eq!(turn.steps[0].content.as_deref(), Some("Created **a.pdf**"));
}

// ---------------------------------------------------------------------------------------------------------------
// Video
// ---------------------------------------------------------------------------------------------------------------

const HASH: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn meta(duration_s: f64) -> VideoMeta {
    VideoMeta {
        duration_s,
        fps: 30.0,
        width: 1920,
        height: 1080,
        codec: "h264".to_owned(),
        rotation: 0,
        has_audio: true,
        frame_count_estimate: (duration_s * 30.0) as u64,
    }
}

fn segment(
    start_s: f64,
    end_s: f64,
    kind: SegmentKind,
    changes: u32,
    change_score: f64,
) -> Segment {
    Segment {
        start_s,
        end_s,
        rep_s: (start_s + end_s) / 2.0,
        change_score,
        kind,
        changes,
    }
}

fn index() -> VideoIndex {
    VideoIndex {
        version: draggy_media::INDEX_VERSION,
        meta: meta(60.0),
        threshold: Thresholds::default(),
        sample_fps: 4.0,
        segments: vec![
            segment(0.0, 20.0, SegmentKind::Static, 1, 0.0),
            segment(20.0, 21.5, SegmentKind::Motion, 3, 0.9),
            segment(21.5, 40.0, SegmentKind::Static, 1, 0.4),
            segment(40.0, 60.0, SegmentKind::Static, 1, 0.2),
        ],
    }
}

#[derive(Default)]
struct Calls {
    frames: Vec<(Vec<f64>, bool)>,
    imported: Vec<PathBuf>,
}

struct FakeVideo {
    index: Option<VideoIndex>,
    calls: Arc<std::sync::Mutex<Calls>>,
}

impl FakeVideo {
    fn new(index: Option<VideoIndex>) -> (Self, Arc<std::sync::Mutex<Calls>>) {
        let calls = Arc::new(std::sync::Mutex::new(Calls::default()));
        (
            Self {
                index,
                calls: Arc::clone(&calls),
            },
            calls,
        )
    }
}

impl VideoBackend for FakeVideo {
    fn index(&mut self, _hash: &str) -> Option<VideoIndex> {
        self.index.clone()
    }

    fn stored_index(&mut self, _hash: &str) -> Option<VideoIndex> {
        self.index.clone()
    }

    fn import(&mut self, path: &Path) -> Result<ImportedVideo, String> {
        self.calls
            .lock()
            .expect("lock")
            .imported
            .push(path.to_path_buf());
        Ok(ImportedVideo {
            hash: "b".repeat(64),
            name: "clip.mp4".to_owned(),
            meta: meta(5.0),
        })
    }

    fn frames(&mut self, _hash: &str, times: &[f64], grid: bool) -> Result<Frames, String> {
        self.calls
            .lock()
            .expect("lock")
            .frames
            .push((times.to_vec(), grid));
        if grid {
            return Ok(Frames::Sheet {
                cols: 2,
                jpeg_base64: "sheet".to_owned(),
            });
        }
        Ok(Frames::Separate(
            times
                .iter()
                .map(|time_s| Frame {
                    time_s: *time_s,
                    jpeg_base64: format!("frame@{time_s}"),
                })
                .collect(),
        ))
    }

    fn frame(&mut self, _hash: &str, time_s: f64) -> Result<Frame, String> {
        if time_s > 59.0 {
            return Err("E_NO_FRAME: no frame at that time".to_owned());
        }
        Ok(Frame {
            time_s,
            jpeg_base64: "one".to_owned(),
        })
    }
}

fn chat_video() -> ChatVideo {
    ChatVideo {
        id: "v1".to_owned(),
        hash: HASH.to_owned(),
        name: "demo.mp4".to_owned(),
        meta: Some(meta(60.0)),
    }
}

fn video_registry(
    index: Option<VideoIndex>,
    vision: bool,
) -> (ToolRegistry, Arc<std::sync::Mutex<Calls>>) {
    let (backend, calls) = FakeVideo::new(index);
    let group = VideoGroup::new(Box::new(backend), vec![chat_video()], vision);
    (ToolRegistry::new().with_group(group), calls)
}

#[test]
fn video_info_reads_the_timeline() {
    let (mut registry, _) = video_registry(Some(index()), true);
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "video_info",
        json!({ "video": "V1", "end": "0:30" }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (video_info): v1 \"demo.mp4\"\n1m00s (60.0s), 1920x1080, 30fps, with audio\n4 distinct segments. Timeline 00:00.0-00:30.0:\n00:00.0-00:20.0 static\n00:20.0-00:21.5 motion (3 changes)\n00:21.5-00:40.0 static"
    );
    let step = turn.step("video");
    assert_eq!(
        step.content.as_deref(),
        Some("Reading the timeline of demo.mp4")
    );
    assert_eq!(
        step.extra["videoSeen"],
        "Read the timeline of v1 \"demo.mp4\"."
    );
    assert_eq!(
        turn.call(
            &mut registry,
            "video_info",
            json!({ "video": "v1", "start": 30, "end": 10 })
        ),
        "TOOL RESULT (video_info): end must come after start."
    );
}

#[test]
fn video_info_without_an_index_says_it_is_building() {
    let (mut registry, _) = video_registry(None, false);
    let mut turn = Turn::default();
    assert_eq!(
        turn.call(&mut registry, "video_info", json!({ "video": "demo.mp4" })),
        "TOOL RESULT (video_info): v1 \"demo.mp4\"\n1m00s (60.0s), 1920x1080, 30fps, with audio\nThe index is still building. video_view still works with evenly spaced frames; try video_info again shortly."
    );
    assert_eq!(
        turn.call(&mut registry, "video_info", json!({ "video": "v9" })),
        "TOOL RESULT (video_info): There is no video v9 in this chat. Known videos: v1."
    );
}

#[test]
fn video_view_shows_one_frame_per_stretch_and_refuses_a_second_identical_look() {
    let (mut registry, calls) = video_registry(Some(index()), true);
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "video_view",
        json!({ "video": "v1", "max_frames": "3" }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (video_view): v1 00:00.0-01:00.0. The frames follow this message.\nimage 1: t=10.0s, covers 0.0-20.0s, unchanged\nimage 2: t=20.8s, covers 20.0-21.5s, motion (3 changes)\nimage 3: t=50.0s, covers 40.0-60.0s, unchanged\n1 more distinct segments in this range were not shown. Call again with a narrower range to see them."
    );
    assert_eq!(turn.images, ["frame@10", "frame@20.75", "frame@50"]);
    let step = turn.step("video");
    assert_eq!(
        step.content.as_deref(),
        Some("Watching demo.mp4, 00:00.0-01:00.0")
    );
    assert_eq!(
        step.extra["videoSeen"],
        "Looked at v1 \"demo.mp4\" 00:00.0-01:00.0 (3 frames)."
    );
    assert_eq!(
        step.extra["videoFrames"],
        json!({ "hash": HASH, "times": [10.0, 20.75, 50.0] })
    );

    let again = turn.call(
        &mut registry,
        "video_view",
        json!({ "video": "v1", "max_frames": 3 }),
    );
    assert_eq!(
        again,
        "TOOL RESULT (video_view): You already looked at exactly this in this turn and its frames are above. Do not call it again: answer the user now from what you saw."
    );
    assert_eq!(calls.lock().expect("lock").frames.len(), 1);
}

#[test]
fn video_view_sends_a_contact_sheet_and_counts_what_the_budget_refused() {
    let (mut registry, _) = video_registry(Some(index()), true);
    let mut turn = Turn {
        images: vec![String::new(); MAX_TURN_IMAGES],
        ..Turn::default()
    };
    let result = turn.call(
        &mut registry,
        "video_view",
        json!({ "video": "v1", "start": "0:15", "end": 25, "grid": "true" }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (video_view): v1 00:15.0-00:25.0. The frames follow this message.\nOne contact sheet, 2 tiles per row, read left to right then top to bottom:\ntile 1: t=10.0s, covers 0.0-20.0s, unchanged\ntile 2: t=20.8s, covers 20.0-21.5s, motion (3 changes)\ntile 3: t=30.8s, covers 21.5-40.0s, unchanged\n3 frames were not sent: this turn's image budget is used up. Answer from what you have seen."
    );
}

#[test]
fn video_view_without_an_index_spreads_frames_evenly() {
    let (mut registry, calls) = video_registry(None, true);
    let mut turn = Turn::default();
    let result = turn.call(
        &mut registry,
        "video_view",
        json!({ "video": "v1", "end": 40, "max_frames": 2 }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (video_view): v1 00:00.0-00:40.0. The frames follow this message.\nimage 1: t=10.0s\nimage 2: t=30.0s\nThe index is still building, so these frames are evenly spaced rather than one per distinct stretch."
    );
    assert_eq!(
        calls.lock().expect("lock").frames,
        [(vec![10.0, 30.0], false)]
    );
}

#[test]
fn video_tools_that_show_frames_need_vision() {
    let (mut registry, _) = video_registry(Some(index()), false);
    let mut turn = Turn::default();
    assert_eq!(
        turn.call(&mut registry, "video_view", json!({ "video": "v1" })),
        "TOOL RESULT (video_view): This model cannot see video frames. Say so instead of guessing."
    );
    assert_eq!(
        turn.call(
            &mut registry,
            "video_frame",
            json!({ "video": "v1", "time": 3 })
        ),
        "TOOL RESULT (video_frame): This model cannot see video frames. Say so instead of guessing."
    );
    assert!(turn.steps.is_empty());
}

#[test]
fn video_frame_shows_one_moment_and_names_its_segment() {
    let (mut registry, _) = video_registry(Some(index()), true);
    let mut turn = Turn::default();
    assert_eq!(
        turn.call(
            &mut registry,
            "video_frame",
            json!({ "video": "v1", "time": 1, "frame": 2 })
        ),
        "TOOL RESULT (video_frame): give either time or frame, not both and not neither."
    );
    let result = turn.call(
        &mut registry,
        "video_frame",
        json!({ "video": "v1", "frame": 615 }),
    );
    assert_eq!(
        result,
        "TOOL RESULT (video_frame): v1 at t=20.52s (frame 615). It belongs to the motion (3 changes) segment 00:20.0-00:21.5. The image follows this message."
    );
    assert_eq!(turn.images, ["one"]);
    let step = turn.step("video");
    assert_eq!(
        step.content.as_deref(),
        Some("Looking at demo.mp4 at 00:20.5")
    );
    assert_eq!(
        step.extra["videoSeen"],
        "Looked at the frame of v1 \"demo.mp4\" at 00:20.5."
    );
    assert_eq!(
        turn.call(
            &mut registry,
            "video_frame",
            json!({ "video": "v1", "time": "x" })
        ),
        "TOOL RESULT (video_frame): the time or frame could not be read."
    );
    assert_eq!(
        turn.call(
            &mut registry,
            "video_frame",
            json!({ "video": "v1", "time": "0:59.5" })
        ),
        "TOOL RESULT (video_frame): E_NO_FRAME: no frame at that time"
    );

    let mut full = Turn {
        images: vec![String::new(); MAX_TURN_IMAGES],
        ..Turn::default()
    };
    assert_eq!(
        full.call(
            &mut registry,
            "video_frame",
            json!({ "video": "v1", "time": "0:05" })
        ),
        "TOOL RESULT (video_frame): the frame at t=5.00s was not sent: this turn's image budget is used up."
    );
}

#[test]
fn a_video_named_by_path_is_imported_only_from_the_project_folder() {
    let project = tempfile::tempdir().expect("temp dir");
    std::fs::write(project.path().join("clip.mp4"), b"not really a video").expect("clip");
    let outside = tempfile::tempdir().expect("temp dir");
    std::fs::write(outside.path().join("other.mp4"), b"x").expect("other");
    let (backend, calls) = FakeVideo::new(None);
    let group = VideoGroup::new(Box::new(backend), vec![chat_video()], true)
        .with_project(project.path().to_path_buf(), Guard::new([]));
    let mut registry = ToolRegistry::new().with_group(group);
    let mut turn = Turn::default();

    let result = turn.call(&mut registry, "video_info", json!({ "video": "clip.mp4" }));
    assert!(
        result.starts_with("TOOL RESULT (video_info): v2 \"clip.mp4\"\n5s (5.0s)"),
        "{result}"
    );
    assert_eq!(calls.lock().expect("lock").imported.len(), 1);

    let refused = turn.call(
        &mut registry,
        "video_info",
        json!({ "video": outside.path().join("other.mp4").to_string_lossy() }),
    );
    assert!(
        refused.contains("in this chat. Known videos: v1, v2."),
        "{refused}"
    );
    assert_eq!(calls.lock().expect("lock").imported.len(), 1);
}

/// `shared/fixtures/tools/video-paths.json`, which the page and the desktop app run too.
#[cfg(unix)]
#[test]
fn a_video_path_leads_where_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../shared/fixtures/tools/video-paths.json"
    ))
    .expect("the fixture");
    let dir = tempfile::tempdir().expect("temp dir");
    let base = dir.path().canonicalize().expect("the real path");
    for file in fixture["tree"]["files"].as_array().expect("files") {
        let file = base.join(file.as_str().expect("a file"));
        std::fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        std::fs::write(file, "a video").expect("a file");
    }
    for (link, target) in fixture["tree"]["links"].as_object().expect("links") {
        let target = base.join(target.as_str().expect("a target"));
        std::os::unix::fs::symlink(target, base.join(link)).expect("a link");
    }
    for case in fixture["cases"].as_array().expect("cases") {
        let (backend, calls) = FakeVideo::new(None);
        let group = VideoGroup::new(Box::new(backend), vec![chat_video()], true)
            .with_project(base.join("project"), Guard::new([]));
        let mut registry = ToolRegistry::new().with_group(group);
        let video = case["input"]["video"].as_str().expect("a name");
        let video = video.replace("{base}", &base.to_string_lossy());
        Turn::default().call(&mut registry, "video_info", json!({ "video": video }));
        let opened = &calls.lock().expect("lock").imported;
        let expected: Vec<_> = case["expected"]
            .as_str()
            .map(|file| base.join(file))
            .into_iter()
            .collect();
        assert_eq!(*opened, expected, "{}", case["name"]);
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Memory
// ---------------------------------------------------------------------------------------------------------------

fn save(storage: &Storage, id: &str, title: &str, texts: &[&str]) {
    let messages: Vec<Value> = texts
        .iter()
        .enumerate()
        .map(|(at, text)| json!({ "role": "user", "id": format!("{id}-m{at}"), "content": text }))
        .collect();
    let chat: Chat =
        serde_json::from_value(json!({ "id": id, "title": title, "messages": messages }))
            .expect("chat");
    storage.save_chat(&chat).expect("saved");
}

#[test]
fn search_chats_finds_other_chats_once_each() {
    let data = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(data.path()).expect("storage"));
    save(
        &storage,
        "chat-1",
        "Kubernetes notes",
        &["how do I tune the ingress controller", "the ingress again"],
    );
    save(&storage, "chat-2", "This chat", &["ingress here too"]);
    save(&storage, "chat-3", "Cluster", &["an ingress rule"]);
    let group = MemoryGroup::new(
        Box::new(StorageChatSearch(Arc::clone(&storage))),
        Some("chat-2".to_owned()),
    );
    let mut registry = ToolRegistry::new().with_group(group);
    let mut turn = Turn::default();

    let result = turn.call(
        &mut registry,
        "search_chats",
        json!({ "query": " ingress " }),
    );
    let lines: Vec<&str> = result.lines().collect();
    assert_eq!(
        lines[0],
        "TOOL RESULT (search_chats): 2 chat(s) match \"ingress\":"
    );
    assert_eq!(lines.len(), 3, "{result}");
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("- \"Kubernetes notes\" (chat chat-1): "))
    );
    assert!(
        lines
            .iter()
            .any(|line| line.starts_with("- \"Cluster\" (chat chat-3): "))
    );
    assert!(!result.contains("chat-2"));

    let one = turn.call(
        &mut registry,
        "search_chats",
        json!({ "query": "ingress", "limit": "1" }),
    );
    assert_eq!(one.lines().count(), 2);
    assert_eq!(
        turn.call(&mut registry, "search_chats", json!({ "query": "zebra" })),
        "TOOL RESULT (search_chats): No other chat matches \"zebra\"."
    );
    assert_eq!(
        turn.call(&mut registry, "search_chats", json!({ "query": "   " })),
        "TOOL RESULT (search_chats): Give some words to search for."
    );
}

struct ManyHits;

impl ChatSearch for ManyHits {
    fn search(&self, _query: &str) -> Vec<SearchHit> {
        (0..40)
            .map(|at| SearchHit {
                chat_id: format!("c{at}"),
                message_id: "m".to_owned(),
                title: "T".repeat(400),
                excerpt: format!("word\n\n {}", "x".repeat(500)),
            })
            .collect()
    }
}

#[test]
fn search_chats_caps_snippets_count_and_size() {
    let mut registry = ToolRegistry::new().with_group(MemoryGroup::new(Box::new(ManyHits), None));
    let mut turn = Turn::default();
    let capped = turn.call(
        &mut registry,
        "search_chats",
        json!({ "query": "word", "limit": 99 }),
    );
    let lines: Vec<&str> = capped.lines().skip(1).collect();
    assert!(
        lines[0].ends_with(&format!("(chat c0): word {}", "x".repeat(235))),
        "{}",
        lines[0]
    );
    let size: usize = lines.iter().map(|line| line.len()).sum();
    assert!(size <= 6000, "{size}");
    assert!(
        size + lines[0].len() > 6000,
        "the next line would not have fit"
    );
    assert!(lines.len() < 20);

    let default = turn.call(
        &mut registry,
        "search_chats",
        json!({ "query": "word", "limit": "lots" }),
    );
    assert_eq!(default.lines().count(), 1 + 5);
}
