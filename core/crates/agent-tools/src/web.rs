//! `read_url` from `app/src/tools/builtin.ts`, over `draggy_web::page::read_page`. Every address passes the URL policy
//! there, redirects included. `search_web` is not here: a later change replaces web search.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use draggy_agent::agent_loop::ToolContext;
use draggy_agent::resume::SearchStep;
use draggy_documents::office_pdf::read_pdf;
use draggy_web::page::{BlockKind, PageCache, PageRead, PageSource, ReadOutcome, read_page};
use serde_json::{Value, json};
use tokio::runtime::Handle;

use crate::registry::{ConcurrentGroup, TextLookup, ToolGroup, ToolOutcome};
use crate::spec::{ToolSpec, parse_specs};
use crate::{js, patch_step};

pub struct WebGroup<S> {
    specs: Vec<ToolSpec>,
    source: S,
    /// Pages read so far, shared by calls that run at once and, when a host passes one in, by later turns.
    cache: Arc<Mutex<PageCache>>,
    runtime: Handle,
}

impl<S: PageSource> WebGroup<S> {
    /// `runtime` drives the fetches; a call may come from inside one of its tasks.
    pub fn new(source: S, runtime: Handle) -> Self {
        Self {
            specs: parse_specs(include_str!("../../../../shared/tools/web.json")),
            source,
            cache: Arc::new(Mutex::new(PageCache::new())),
            runtime,
        }
    }

    /// Reads through `cache`, which the host keeps across turns.
    pub fn with_shared_cache(mut self, cache: Arc<Mutex<PageCache>>) -> Self {
        self.cache = cache;
        self
    }

    /// A page from the cache, else a fetch made without holding the cache, so reads that run at once never wait on
    /// each other.
    fn fetch(&self, url: &str, wanted: u64) -> ReadOutcome {
        let pdf = |bytes: &[u8]| read_pdf(bytes).map_err(|error| error.to_string());
        let now = now_ms();
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if cache.holds(url, now) {
            let read = read_page(&mut cache, &self.source, url, Some(wanted), now, &pdf);
            return block_on(&self.runtime, read);
        }
        drop(cache);
        let mut fresh = PageCache::new();
        let read = read_page(&mut fresh, &self.source, url, Some(wanted), now, &pdf);
        let outcome = block_on(&self.runtime, read);
        self.cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .absorb(fresh);
        outcome
    }

    fn read(&self, args: &Value, ctx: &mut ToolContext<'_>, text: &dyn TextLookup) -> String {
        let url = js::string(args.get("url"));
        let wanted = parse_page_arg(args.get("page"));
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

        let outcome = self.fetch(&url, wanted);

        let failed = |step: &mut SearchStep| {
            step.is_complete = Some(true);
            step.kind = "error".to_owned();
        };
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
                format!("TOOL RESULT (read_url):\n{}", format_page_read(&url, &page))
            }
        }
    }
}

pub use draggy_web::page::parse_page_arg;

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
    if !page.canonical_url.is_empty() && page.canonical_url != url {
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
pub(crate) fn block_on<F: Future>(runtime: &Handle, future: F) -> F::Output {
    if Handle::try_current().is_ok() {
        tokio::task::block_in_place(|| runtime.block_on(future))
    } else {
        runtime.block_on(future)
    }
}

impl<S: PageSource> ToolGroup for WebGroup<S> {
    fn group(&self) -> &'static str {
        "web"
    }

    fn specs(&self) -> &[ToolSpec] {
        &self.specs
    }

    fn run(
        &mut self,
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> String {
        self.read(args, ctx, text)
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
        _name: &str,
        args: &Value,
        ctx: &mut ToolContext<'_>,
        text: &dyn TextLookup,
    ) -> ToolOutcome {
        ToolOutcome::read(self.read(args, ctx, text))
    }
}
