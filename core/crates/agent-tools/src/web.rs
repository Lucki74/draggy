//! `search_web` and `read_url` from `app/src/tools/builtin.ts`. Web search runs through `draggy_web::search::Search`, the
//! paper, wiki and code sources through `draggy_web::sources::search_source`, and pages through
//! `draggy_web::page::read_page`. Every page address passes the URL policy there, redirects included.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::{SearchResult as StepResult, SearchStep};
use draggy_agent::task_manager::CancelSignal;
use draggy_documents::office_pdf::read_pdf;
use draggy_research::passages::ReadPage;
use draggy_research::session::PageRead as RunPageRead;
use draggy_research::types::SourceKind;
use draggy_research::web_marks::{CitedPage, WebMarks, keep_passages};
use draggy_web::http::HttpClient;
use draggy_web::oa_rescue::read_page_with_rescue;
use draggy_web::page::{BlockKind, PageCache, PageRead, PageSource, ReadOutcome, read_page};
use draggy_web::search::{Clock, Search, SearchConfig, Status, domain_of};
use draggy_web::sources::{SourceKeys, SourceResult, search_source};
use serde_json::{Map, Value, json};
use tokio::runtime::Handle;
use unicode_normalization::char::is_combining_mark;

use crate::registry::{ConcurrentGroup, TextLookup, ToolGroup, ToolOutcome};
use crate::research::ResearchWebHook;
use crate::spec::{ToolSpec, parse_specs};
use crate::{js, patch_step};

/// How many empty or failed searches switch searching off for the turn. A model that gets one empty answer rewords the
/// same question indefinitely.
pub const SEARCH_FAILURE_BUDGET: usize = 3;

/// Where `search_web` can look. Anything else reads as `web`.
const SOURCE_KINDS: [&str; 4] = ["web", "papers", "wiki", "code"];

/// How often an in-flight search or page read checks whether the turn was stopped.
const CANCEL_POLL: Duration = Duration::from_millis(50);

/// What one search found, whichever source answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub results: Vec<SourceResult>,
    /// The engines or source that answered, as the model is told ("bing, mojeek" or "papers").
    pub provider: Option<String>,
    pub tried: Vec<String>,
    pub status: Status,
}

/// Runs the searches `search_web` asks for. `source` is one of `web`, `papers`, `wiki` or `code`.
pub trait SearchBackend: Send + Sync {
    fn search<'a>(
        &'a self,
        query: &'a str,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Found> + Send + 'a>>;
}

/// The keyless backend: web search through one shared `Search`, the other sources through their public APIs.
pub struct KeylessSearch<H, C> {
    web: Arc<Search<H, C>>,
    http: H,
    version: String,
    keys: SourceKeys,
}

impl<H, C> KeylessSearch<H, C> {
    /// `http` sends the source API requests; `version` names the app in their User-Agent.
    pub fn new(web: Arc<Search<H, C>>, http: H, version: impl Into<String>) -> Self {
        Self {
            web,
            http,
            version: version.into(),
            keys: SourceKeys::default(),
        }
    }
}

impl<H: HttpClient, C: Clock> SearchBackend for KeylessSearch<H, C> {
    fn search<'a>(
        &'a self,
        query: &'a str,
        source: &'a str,
    ) -> Pin<Box<dyn Future<Output = Found> + Send + 'a>> {
        Box::pin(async move {
            if source == "web" {
                let outcome = self.web.run(query, &SearchConfig::default()).await;
                return Found {
                    provider: outcome.provider_label(),
                    results: outcome
                        .results
                        .into_iter()
                        .map(|row| SourceResult {
                            title: row.title,
                            url: row.url,
                            snippet: row.snippet,
                            ..SourceResult::default()
                        })
                        .collect(),
                    tried: outcome.tried.iter().map(|id| id.id().to_owned()).collect(),
                    status: outcome.status,
                };
            }
            let outcome = search_source(&self.http, source, query, &self.version, &self.keys).await;
            Found {
                results: outcome.results,
                provider: outcome.provider.map(str::to_owned),
                tried: outcome.tried.iter().map(|id| (*id).to_owned()).collect(),
                status: outcome.status,
            }
        })
    }
}

pub struct WebGroup<S> {
    specs: Vec<ToolSpec>,
    source: S,
    /// Pages read so far, shared by calls that run at once and, when a host passes one in, by later turns.
    cache: Arc<Mutex<PageCache>>,
    runtime: Handle,
    search: Option<Arc<dyn SearchBackend>>,
    /// What each search of this turn returned, by its normalised query, so a repeat is answered unchanged.
    asked: Mutex<HashMap<String, String>>,
    /// Empty or failed searches since the last one that found something.
    failures: AtomicUsize,
    /// The OpenAlex key the paper rescue sends when the user set one.
    keys: SourceKeys,
    /// The research run searches and reads feed, when the turn has one.
    research: Option<Arc<dyn ResearchWebHook>>,
    /// The pages the reply can mark its statements with, where the reader draws marks.
    marks: Option<Mutex<WebMarks>>,
}

/// Asks for a mark after each statement from a page. It comes with the page, so a turn that reads none pays nothing.
fn mark_request(id: &str) -> String {
    format!(
        "Source id: {id}. In your answer, put [{id}] after each fact from this page, also in lists and tables.\n"
    )
}

/// What a search or read says once the run has stopped gathering.
fn run_spent(tool: &str, hook: &dyn ResearchWebHook) -> String {
    format!(
        "TOOL RESULT ({tool}): Gathering has ended for the reason below. Stop gathering, call finish_research and write the report from your notes.{}",
        hook.run_footer()
    )
}

fn run_kind(kind: &str) -> SourceKind {
    SourceKind::ALL
        .into_iter()
        .find(|known| known.as_str() == kind)
        .unwrap_or_default()
}

/// The group's specs: `search_web` only when there is a backend to run it.
fn web_specs(with_search: bool) -> Vec<ToolSpec> {
    parse_specs(include_str!("../../../../shared/tools/web.json"))
        .into_iter()
        .filter(|spec| with_search || spec.name() != "search_web")
        .collect()
}

impl<S: PageSource> WebGroup<S> {
    /// `runtime` drives the fetches; a call may come from inside one of its tasks. Offers `read_url` only, until
    /// `with_search` adds `search_web`.
    pub fn new(source: S, runtime: Handle) -> Self {
        Self {
            specs: web_specs(false),
            source,
            cache: Arc::new(Mutex::new(PageCache::new())),
            runtime,
            search: None,
            asked: Mutex::new(HashMap::new()),
            failures: AtomicUsize::new(0),
            keys: SourceKeys::default(),
            research: None,
            marks: None,
        }
    }

    /// Lets the reply show which page a statement comes from. `earlier` is how many pages the chat's earlier replies
    /// read, as `draggy_research::web_marks::pages_read` counts them.
    pub fn with_marks(mut self, earlier: usize) -> Self {
        self.marks = Some(Mutex::new(WebMarks::new(earlier)));
        self
    }

    /// Keeps a page for the reply's marks, names it on the step that read it, and gives the words that ask for marks.
    fn keep_for_marks(&self, page: &PageRead, step: &mut SearchStep) -> String {
        let Some(marks) = &self.marks else {
            return String::new();
        };
        let id = marks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .add(&ReadPage {
                url: page.final_url.clone(),
                title: page.title.clone(),
                site: page.meta.site.clone(),
                published: page.meta.published.clone(),
                text: page.text.clone(),
            });
        let request = mark_request(&id);
        let cited = CitedPage {
            id,
            title: page.title.clone(),
            url: page.final_url.clone(),
            passages: Vec::new(),
        };
        step.extra.insert("cited".to_owned(), json!(cited));
        request
    }

    /// The OpenAlex key `read_url` passes to the paper rescue. Nothing else of `keys` is read here.
    pub fn with_keys(mut self, keys: SourceKeys) -> Self {
        self.keys = keys;
        self
    }

    /// Feeds searches and reads to a research run, as `ResearchGroup::web_hook` hands out.
    pub fn with_research(mut self, hook: Arc<dyn ResearchWebHook>) -> Self {
        self.research = Some(hook);
        self
    }

    fn footer(&self) -> String {
        self.research
            .as_ref()
            .map(|hook| hook.run_footer())
            .unwrap_or_default()
    }

    /// Reads through `cache`, which the host keeps across turns.
    pub fn with_shared_cache(mut self, cache: Arc<Mutex<PageCache>>) -> Self {
        self.cache = cache;
        self
    }

    /// Offers `search_web`, run by `backend`. The host keeps one backend across turns, so engine health and the
    /// cache outlive a turn; the dedupe memo and the failure budget belong to this group, which lives for one turn.
    pub fn with_search(mut self, backend: Arc<dyn SearchBackend>) -> Self {
        self.search = Some(backend);
        self.specs = web_specs(true);
        self
    }

    fn search(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let query = js::string(args.get("query"));
        let wanted = match args.get("source") {
            None | Some(Value::Null) => "web".to_owned(),
            source => js::string(source).trim().to_lowercase(),
        };
        let kind = SOURCE_KINDS
            .into_iter()
            .find(|kind| *kind == wanted)
            .unwrap_or("web");
        let key = if kind == "web" {
            normalise_query(&query)
        } else {
            format!("{kind}:{}", normalise_query(&query))
        };

        let repeat = self
            .asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .cloned();
        if let Some(repeat) = repeat {
            return format!(
                "TOOL RESULT (search_web): You already searched for \"{query}\" in this turn. Here is what it returned, unchanged:\n{repeat}\n\nDo not search for this again. Use what you have, or read one of the URLs."
            );
        }
        if let Some(hook) = &self.research {
            if let Some(urls) = hook.repeated_search(&query, run_kind(kind)) {
                let found = if urls.is_empty() {
                    "(nothing)".to_owned()
                } else {
                    urls.join("\n")
                };
                return format!(
                    "TOOL RESULT (search_web): This research already ran a search like \"{query}\". It found:\n{found}\n\nSearch for a different sub-question, or read one of these.{}",
                    hook.run_footer()
                );
            }
            if hook.spend_call() {
                return run_spent("search_web", hook.as_ref());
            }
        }
        // Read fresh after the search too: searches run side by side, and a count taken before would let each one
        // overwrite the others.
        if self.failures.load(Ordering::SeqCst) >= SEARCH_FAILURE_BUDGET {
            return "TOOL RESULT (search_web): The last few searches came back empty or failed, so searching has been switched off for this reply. Do not call search_web again. Answer from your notes and your own knowledge and say plainly which parts you could not check.".to_owned();
        }
        let Some(backend) = &self.search else {
            return "TOOL RESULT (search_web): Web search is unavailable in this build. Answer from your own knowledge.".to_owned();
        };

        let step_id = ctx.new_id();
        let mut step = SearchStep {
            id: Some(step_id.clone()),
            kind: "searching".to_owned(),
            content: Some(format!("{} **{query}**", text.text("searchingFor"))),
            is_complete: Some(false),
            ..SearchStep::default()
        };
        step.extra.insert("tool".to_owned(), json!("search_web"));
        ctx.steps.push(step);
        ctx.show_steps();

        let Some(found) = block_on_until(&self.runtime, backend.search(&query, kind), ctx.cancel)
        else {
            patch_step(ctx.steps, &step_id, |step| {
                step.is_complete = Some(true);
                step.kind = "error".to_owned();
            });
            return "Tool execution cancelled.".to_owned();
        };

        if found.results.is_empty() {
            if let Some(hook) = &self.research
                && !matches!(found.status, Status::Blocked | Status::Unavailable)
            {
                hook.record_search(&query, run_kind(kind), Vec::new());
            }
            let failures = self.failures.fetch_add(1, Ordering::SeqCst);
            patch_step(ctx.steps, &step_id, |step| {
                step.is_complete = Some(true);
                step.kind = "error".to_owned();
            });
            let more = SEARCH_FAILURE_BUDGET.saturating_sub(failures + 1) > 0;
            let tried = if found.tried.is_empty() {
                "none".to_owned()
            } else {
                found.tried.join(", ")
            };
            // An engine that will not answer is an outage, not evidence that nothing exists. Saying so stops the model
            // inventing more queries.
            return match found.status {
                Status::Blocked => format!(
                    "TOOL RESULT (search_web): The search was blocked: the engines asked for a CAPTCHA or refused automated requests (tried {tried}). This is temporary and says nothing about whether the subject exists.{}",
                    if more {
                        " Retry later or rephrase the question once; do not conclude that nothing exists."
                    } else {
                        " Answer from your own knowledge and say which parts you could not check."
                    }
                ),
                Status::Unavailable => format!(
                    "TOOL RESULT (search_web): No search engine would answer just now (tried {tried}). This is a temporary outage, not a sign that nothing exists on the subject.{}",
                    if more {
                        " Do not reword the question; if you retry at all, wait for a different question."
                    } else {
                        " Answer from your own knowledge and say which parts you could not check."
                    }
                ),
                Status::Ok | Status::Empty => format!(
                    "TOOL RESULT (search_web): No results for \"{query}\".{}",
                    if more {
                        " Try one clearly different query, using fewer and more common words."
                    } else {
                        " Stop searching and answer from your own knowledge."
                    }
                ),
            };
        }

        // A hit clears the run of failures: the engines are evidently working.
        self.failures.store(0, Ordering::SeqCst);
        patch_step(ctx.steps, &step_id, |step| {
            step.is_complete = Some(true);
            step.content = Some(format!("{} **{query}**", text.text("searchedFor")));
        });
        let via = found
            .provider
            .as_deref()
            .map_or_else(String::new, |provider| format!(" · {provider}"));
        let results_id = ctx.new_id();
        ctx.steps.push(SearchStep {
            id: Some(results_id),
            kind: "results".to_owned(),
            content: Some(format!(
                "{} **{query}**{via}",
                text.text("searchResultsFor")
            )),
            is_complete: Some(true),
            results: Some(found.results.iter().map(step_result).collect()),
            ..SearchStep::default()
        });

        let summary = format_results(&found.results);
        self.asked
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(key, summary.clone());
        if let Some(hook) = &self.research {
            let urls = found.results.iter().map(|row| row.url.clone()).collect();
            hook.record_search(&query, run_kind(kind), urls);
        }
        let footer = self.footer();
        let next = if footer.is_empty() {
            "Read the most relevant URL(s) with read_url when you need the full text. If you already have enough to answer, stop calling tools and reply.".to_owned()
        } else {
            format!(
                "Read the most relevant URL(s) with read_url, then call add_note for each useful page.{footer}"
            )
        };
        format!(
            "TOOL RESULT (search_web, via {}):\n{summary}\n\n{next}",
            found.provider.as_deref().unwrap_or("unknown")
        )
    }

    /// A page from the cache, else a fetch made without holding the cache, so reads that run at once never wait on
    /// each other. Only a fresh read looks for an open-access copy of a paywalled paper; a rescue is cached.
    fn fetch(&self, url: &str, wanted: u64, cancel: &CancelSignal) -> Option<ReadOutcome> {
        let pdf = |bytes: &[u8]| read_pdf(bytes).map_err(|error| error.to_string());
        let now = now_ms();
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.holds(url, now) {
            let read = read_page(&mut cache, &self.source, url, Some(wanted), now, &pdf);
            return block_on_until(&self.runtime, read, cancel);
        }
        drop(cache);
        let mut fresh = PageCache::new();
        let read = read_page_with_rescue(
            &mut fresh,
            &self.source,
            &self.keys,
            url,
            Some(wanted),
            now,
            &pdf,
        );
        let outcome = block_on_until(&self.runtime, read, cancel)?;
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .absorb(fresh);
        Some(outcome)
    }

    fn read(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let url = js::string(args.get("url"));
        let wanted = parse_page_arg(args.get("page"));
        let hook = self.research.as_deref();
        if let Some(hook) = hook
            && hook.spend_call()
        {
            return run_spent("read_url", hook);
        }
        let step_id = ctx.new_id();
        let mut step = SearchStep {
            id: Some(step_id.clone()),
            kind: "reading".to_owned(),
            content: Some(format!("{} **{url}**", text.text("readingSite"))),
            is_complete: Some(false),
            ..SearchStep::default()
        };
        step.extra.insert("url".to_owned(), json!(url));
        step.extra.insert("retryUrl".to_owned(), json!(url));
        ctx.steps.push(step);
        ctx.show_steps();
        if let Some(hook) = hook {
            hook.record_reading(&url);
        }

        let failed = |step: &mut SearchStep| {
            step.is_complete = Some(true);
            step.kind = "error".to_owned();
        };
        let Some(outcome) = self.fetch(&url, wanted, ctx.cancel) else {
            patch_step(ctx.steps, &step_id, failed);
            return "Tool execution cancelled.".to_owned();
        };
        if let (Some(hook), ReadOutcome::Blocked(_)) = (hook, &outcome) {
            hook.record_read(RunPageRead {
                url: url.clone(),
                ..RunPageRead::default()
            });
        }
        match outcome {
            ReadOutcome::Blocked(blocked) if blocked.kind == BlockKind::HumanVerification => {
                patch_step(ctx.steps, &step_id, failed);
                let id = ctx.new_id();
                ctx.steps.push(SearchStep {
                    id: Some(id),
                    kind: "error".to_owned(),
                    content: Some(format!("{} {url}", text.text("pageNeedsVerification"))),
                    is_complete: Some(true),
                    ..SearchStep::default()
                });
                format!(
                    "TOOL RESULT (read_url): This page is behind a human-verification challenge (such as Cloudflare) and cannot be read automatically. Do not retry this URL or try to work around the check. Tell the user the page needs them to open it and pass the check themselves, and give them the link: {url}"
                )
            }
            // An address the tools will not fetch. Saying so once, and why, stops the model looking for a way around.
            ReadOutcome::Blocked(blocked) => {
                patch_step(ctx.steps, &step_id, failed);
                let reason = if blocked.reason.is_empty() {
                    "That address cannot be opened."
                } else {
                    &blocked.reason
                };
                format!("TOOL RESULT (read_url): {reason}")
            }
            ReadOutcome::Page(page) => {
                patch_step(ctx.steps, &step_id, |step| {
                    step.is_complete = Some(true);
                    step.content = Some(format!("{} **{url}**", text.text("readSite")));
                });
                let mut ask = String::new();
                let mut keep = || {
                    patch_step(ctx.steps, &step_id, |step| {
                        ask = self.keep_for_marks(&page, step);
                    });
                };
                let Some(hook) = hook else {
                    keep();
                    return format!(
                        "TOOL RESULT (read_url):\n{ask}{}",
                        format_page_read(&url, &page)
                    );
                };
                if let Some(rescue) = &page.rescue {
                    hook.record_contact(&rescue.rescued_url);
                }
                let source_id = hook.record_read(RunPageRead {
                    url: url.clone(),
                    title: Some(page.title.clone()),
                    text: Some(page.text.clone()),
                    site: page.meta.site.clone(),
                    published: page.meta.published.clone(),
                    author: page.meta.author.clone(),
                    kind: SourceKind::Web,
                    ok: true,
                    oa_provider: page
                        .rescue
                        .as_ref()
                        .map(|rescue| rescue.provider.to_owned()),
                    rescued_url: page
                        .rescue
                        .as_ref()
                        .map(|rescue| rescue.rescued_url.clone()),
                });
                // The run asks for notes instead, and its report has marks of its own.
                if source_id.is_none() {
                    keep();
                }
                let cite = source_id.map_or(ask, |id| {
                    format!("Source id: {id}. Next, call add_note for each fact on this page that answers a sub-question, with this id and the exact sentence.\n")
                });
                format!(
                    "TOOL RESULT (read_url):\n{cite}{}{}",
                    format_page_read(&url, &page),
                    hook.run_footer()
                )
            }
        }
    }
}

pub use draggy_web::page::parse_page_arg;

/// One key for a search in any script, so case and punctuation make no new search. `+` and `#` stay, as C++ and C# are
/// not C. A query of signs alone keeps them, or every such query would share the empty key.
fn normalise_query(query: &str) -> String {
    let words = query
        .to_lowercase()
        .split(|ch: char| {
            !(ch.is_alphanumeric() || is_combining_mark(ch) || matches!(ch, '+' | '#'))
        })
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if words.is_empty() {
        draggy_js::trim(query).to_owned()
    } else {
        words
    }
}

/// The first eight results as the model reads them, with the source, year, authors and DOI a paper, wiki or code
/// result carries.
pub fn format_results(results: &[SourceResult]) -> String {
    results
        .iter()
        .take(8)
        .enumerate()
        .map(|(at, result)| {
            let extras: Vec<String> = [
                (
                    "Source",
                    (!result.source.is_empty()).then(|| result.source.to_owned()),
                ),
                ("Year", result.year.map(|year| year.to_string())),
                ("Authors", result.authors.clone()),
                ("DOI", result.doi.clone()),
            ]
            .into_iter()
            .filter_map(|(label, value)| Some(format!("\n{label}: {}", value?)))
            .collect();
            format!(
                "[Result #{}] {}\nDomain: {}\nURL: {}{}\nSnippet: {}",
                at + 1,
                result.title,
                domain_of(&result.url),
                result.url,
                extras.concat(),
                result.snippet
            )
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// A result as the step's card shows it: the fields the result has, and nothing for the ones it lacks.
fn step_result(result: &SourceResult) -> StepResult {
    let mut extra = Map::new();
    extra.insert("snippet".to_owned(), json!(result.snippet));
    if !result.source.is_empty() {
        extra.insert("source".to_owned(), json!(result.source));
    }
    if let Some(year) = result.year {
        extra.insert("year".to_owned(), json!(year));
    }
    for (key, value) in [
        ("authors", &result.authors),
        ("doi", &result.doi),
        ("pdf", &result.pdf),
    ] {
        if let Some(value) = value {
            extra.insert(key.to_owned(), json!(value));
        }
    }
    StepResult {
        title: result.title.clone(),
        url: result.url.clone(),
        extra,
    }
}

/// The title, the facts the page states about itself, and its text, as the model reads a page.
pub fn format_page_read(url: &str, page: &PageRead) -> String {
    let meta = &page.meta;
    let labelled = [
        ("Site", &meta.site),
        ("Author", &meta.author),
        ("Published", &meta.published),
        ("Modified", &meta.modified),
        ("Language", &meta.language),
    ];
    let mut facts: Vec<String> = labelled
        .into_iter()
        .filter_map(|(label, value)| {
            let value = value.as_deref().filter(|value| !value.is_empty())?;
            Some(format!("{label}: {value}"))
        })
        .collect();
    if let Some(rescue) = &page.rescue {
        facts.push(format!(
            "Open-Access Rescue: {} ({})",
            rescue.provider, rescue.rescued_url
        ));
    } else if !page.canonical_url.is_empty() && page.canonical_url != url {
        facts.push(format!("Canonical: {}", page.canonical_url));
    }
    if !page.page_note.is_empty() {
        facts.push(page.page_note.clone());
    }
    let meta = if facts.is_empty() {
        String::new()
    } else {
        format!("{}\n", facts.join("\n"))
    };
    format!("Title: {}\n{meta}Content:\n{}", page.title, page.text)
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| {
            u64::try_from(since.as_millis()).unwrap_or(u64::MAX)
        })
}

/// Waits for `future` on `runtime`, also from inside one of its tasks.
pub fn block_on<F: Future>(runtime: &Handle, future: F) -> F::Output {
    if Handle::try_current().is_ok() {
        tokio::task::block_in_place(|| runtime.block_on(future))
    } else {
        runtime.block_on(future)
    }
}

/// Waits for `future` until it finishes or `cancel` fires, returning `None` if cancelled.
fn block_on_until<F: Future>(
    runtime: &Handle,
    future: F,
    cancel: &CancelSignal,
) -> Option<F::Output> {
    if cancel.is_aborted() {
        return None;
    }
    let stop = cancel.clone();
    block_on(runtime, async move {
        tokio::select! {
            output = future => Some(output),
            () = async {
                while !stop.is_aborted() {
                    tokio::time::sleep(CANCEL_POLL).await;
                }
            } => None,
        }
    })
}

impl<S: PageSource> WebGroup<S> {
    fn run_named(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        if name == "search_web" {
            self.search(args, ctx, text)
        } else {
            self.read(args, ctx, text)
        }
    }
}

impl<S: PageSource> ToolGroup for WebGroup<S> {
    fn group(&self) -> &'static str {
        "web"
    }

    fn check_marks(
        &mut self,
        text: &str,
        streaming: bool,
        steps: &mut Vec<SearchStep>,
    ) -> Option<String> {
        let marks = self.marks.as_mut()?;
        let marks = marks.get_mut().unwrap_or_else(PoisonError::into_inner);
        let settled = marks.settle(text, streaming);
        for step in steps {
            keep_passages(&settled.cited, &mut step.extra);
        }
        Some(settled.text)
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.run_named(name, args, ctx, text)
    }

    fn concurrent(&self) -> Option<&dyn ConcurrentGroup> {
        Some(self)
    }
}

impl<S: PageSource> ConcurrentGroup for WebGroup<S> {
    fn is_concurrent(&self, _name: &str) -> bool {
        true
    }

    fn run_concurrent(
        &self,
        name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        ToolOutcome::read(self.run_named(name, args, ctx, text))
    }
}
