//! Handlers for the web search and page channels.
//! Keys stay in the keystore: the renderer gets only whether one is set.

pub(crate) mod keys;
mod sources;

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use draggy_documents::office_pdf::read_pdf;
use draggy_web::http::ReqwestClient;
use draggy_web::oa_rescue::read_page_with_rescue;
use draggy_web::page::{
    BlockKind, PageCache, PageRead, ReadOutcome, ReqwestPageSource, parse_page_arg, read_page,
};
use draggy_web::search::{
    Clock, Outcome, Provider, Search, SearchConfig, SearchResult, Status, SystemClock,
};
use draggy_web::sources::SourceKeys;
use serde_json::{Map, Value, json};
use tauri::{AppHandle, Manager};

use super::{IpcError, Registry};
use crate::AppState;

pub fn register_all(registry: &mut Registry) {
    register!(registry, "search-web" => search_web);
    register!(registry, "search-web-detailed" => search_web_detailed);
    register!(registry, "search-source" => search_source);
    register!(registry, "get-page-content" => get_page_content);
    register!(registry, "set-search-config" => set_search_config);
    register!(registry, "search:service-key-status" => service_key_status);
    register!(registry, "search:set-service-key" => set_service_key);
}

/// The engine the user chose, or "auto".
static CONFIG: Mutex<SearchConfig> = Mutex::new(SearchConfig {
    search_provider: String::new(),
});

type Engine = Search<ReqwestClient, SystemClock>;

/// One search engine for the app, shared by every search without a lock: engine health, pacing and the cache live
/// inside it. Health is kept in the data folder between runs. `None` when the TLS backend cannot start.
static ENGINE: OnceLock<Option<Arc<Engine>>> = OnceLock::new();
static HTTP: OnceLock<Option<ReqwestClient>> = OnceLock::new();
static PAGE_SOURCE: OnceLock<Option<ReqwestPageSource>> = OnceLock::new();
static PAGE_CACHE: OnceLock<tokio::sync::Mutex<PageCache>> = OnceLock::new();

pub(crate) fn engine(app: &AppHandle) -> Option<Arc<Engine>> {
    ENGINE
        .get_or_init(|| {
            let http = ReqwestClient::new().ok()?;
            let file = app
                .state::<AppState>()
                .storage
                .data_dir()
                .join("search-health.json");
            let version = app.package_info().version.to_string();
            Some(Arc::new(
                Search::new(http, SystemClock).with_health_file(file, &version),
            ))
        })
        .clone()
}

pub(crate) fn http() -> Option<&'static ReqwestClient> {
    HTTP.get_or_init(|| ReqwestClient::new().ok()).as_ref()
}

/// The page fetcher the window's reads use. A clone shares its connections and cookies.
pub(crate) fn page_source() -> Option<ReqwestPageSource> {
    PAGE_SOURCE.get_or_init(ReqwestPageSource::new).clone()
}

/// `String(value ?? "")`: a string as it is, nothing for a missing or null value, the JSON text otherwise.
fn text(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        Some(Value::String(text)) => text.clone(),
        Some(other) => other.to_string(),
    }
}

fn result_json(row: &SearchResult) -> Value {
    json!({ "title": row.title, "url": row.url, "snippet": row.snippet })
}

fn search_outcome_json(outcome: &Outcome) -> Value {
    let mut out = json!({
        "results": outcome.results.iter().map(result_json).collect::<Vec<_>>(),
        "provider": outcome.provider_label(),
        "tried": outcome.tried.iter().map(|provider| provider.id()).collect::<Vec<_>>(),
        "status": outcome.status.as_str(),
    });
    if outcome.cached {
        out["cached"] = json!(true);
    }
    out
}

/// One search with the saved settings. Searches run side by side; identical ones in flight share one set of requests.
async fn run_search(app: &AppHandle, query: &str) -> Outcome {
    let config = CONFIG
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let Some(engine) = engine(app) else {
        return Outcome {
            results: Vec::new(),
            answered: Vec::new(),
            tried: Vec::new(),
            status: Status::Unavailable,
            cached: false,
        };
    };
    let outcome = engine.run(query, &config).await;
    // Core tracing is not routed to the app logs, so the outcome is logged here.
    app.state::<AppState>().diag.info(
        "net.search",
        "search finished",
        Some(json!({
            "status": outcome.status.as_str(),
            "provider": outcome.provider_label(),
            "tried": outcome.tried.iter().map(|provider| provider.id()).collect::<Vec<_>>(),
            "results": outcome.results.len(),
            "cached": outcome.cached,
        })),
    );
    outcome
}

/// The results of one search as title, link and snippet. An error when no provider answered.
pub(crate) async fn search_hits(
    app: &AppHandle,
    query: &str,
) -> Result<Vec<(String, String, String)>, String> {
    let outcome = run_search(app, query).await;
    match outcome.status {
        Status::Ok | Status::Empty => Ok(outcome
            .results
            .into_iter()
            .map(|result| (result.title, result.url, result.snippet))
            .collect()),
        _ => Err("No search provider answered.".to_owned()),
    }
}

async fn search_web(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let outcome = run_search(&app, &text(args.first())).await;
    Ok(Value::Array(
        outcome.results.iter().map(result_json).collect(),
    ))
}

async fn search_web_detailed(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let outcome = run_search(&app, &text(args.first())).await;
    Ok(search_outcome_json(&outcome))
}

async fn search_source(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let query = text(args.first());
    let source = text(args.get(1));
    let Some(http) = http() else {
        return Ok(
            json!({ "results": [], "provider": null, "tried": [], "status": "unavailable" }),
        );
    };
    let keys = SourceKeys {
        openalex: keys::OPENALEX.key(&app),
        github: keys::GITHUB.key(&app),
    };
    let version = app.package_info().version.to_string();
    let outcome = draggy_web::sources::search_source(http, &source, &query, &version, &keys).await;
    // Core tracing is not routed to the app logs, so the outcome is logged here.
    app.state::<AppState>().diag.info(
        "net.sources",
        "source search finished",
        Some(json!({
            "source": source,
            "status": outcome.status.as_str(),
            "tried": outcome.tried,
            "results": outcome.results.len(),
        })),
    );
    Ok(sources::outcome_json(&outcome))
}

async fn set_search_config(_app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let config = args.first().unwrap_or(&Value::Null);
    // A retired choice ("brave", "searxng") or an unknown one runs the automatic waves.
    let provider = config
        .get("searchProvider")
        .and_then(Value::as_str)
        .and_then(Provider::from_id)
        .map_or("auto", Provider::id);
    CONFIG
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .search_provider = provider.to_owned();
    Ok(json!({ "success": true }))
}

/// Only OpenAlex and GitHub have a service key. The status never carries any part of the key.
fn service_slot(id: Option<&Value>) -> Option<&'static keys::Slot> {
    match id?.as_str()? {
        "openalex" => Some(&keys::OPENALEX),
        "github" => Some(&keys::GITHUB),
        _ => None,
    }
}

async fn service_key_status(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(match service_slot(args.first()) {
        Some(slot) => slot.status(&app),
        None => json!({ "hasKey": false, "keystore": false }),
    })
}

async fn set_service_key(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    Ok(match service_slot(args.first()) {
        Some(slot) => slot.set(&app, &text(args.get(1))),
        None => json!({ "success": false, "kept": false }),
    })
}

fn page_json(page: PageRead) -> Value {
    let mut out = Map::new();
    out.insert("title".to_owned(), json!(page.title));
    out.insert("text".to_owned(), json!(page.text));
    out.insert("url".to_owned(), json!(page.url));
    out.insert("canonicalUrl".to_owned(), json!(page.canonical_url));
    out.insert("finalUrl".to_owned(), json!(page.final_url));
    let optional = [
        ("site", page.meta.site),
        ("author", page.meta.author),
        ("published", page.meta.published),
        ("modified", page.meta.modified),
        ("language", page.meta.language),
    ];
    for (key, value) in optional {
        if let Some(value) = value {
            out.insert(key.to_owned(), json!(value));
        }
    }
    out.insert("pageCount".to_owned(), json!(page.page_count));
    out.insert("page".to_owned(), json!(page.page));
    out.insert("pageNote".to_owned(), json!(page.page_note));
    if let Some(rescue) = page.rescue {
        out.insert(
            "oaRescue".to_owned(),
            json!({
                "provider": rescue.provider,
                "originalUrl": rescue.original_url,
                "rescuedUrl": rescue.rescued_url,
                "doi": rescue.doi,
            }),
        );
    }
    Value::Object(out)
}

/// The renderer's blocked shapes: `blocked` names the kind, `reason` is absent for human verification.
fn blocked_json(url: &str, kind: &str, reason: &str) -> Value {
    let mut out = json!({ "title": "", "text": "", "blocked": kind, "url": url });
    if !reason.is_empty() {
        out["reason"] = json!(reason);
    }
    out
}

fn read_json(outcome: ReadOutcome, url: &str) -> Value {
    match outcome {
        ReadOutcome::Page(page) => page_json(page),
        ReadOutcome::Blocked(blocked) => {
            let kind = match blocked.kind {
                BlockKind::Refused => "refused",
                BlockKind::Unreachable => "unreachable",
                BlockKind::HumanVerification => "human-verification",
            };
            blocked_json(url, kind, &blocked.reason)
        }
    }
}

async fn get_page_content(app: AppHandle, args: Vec<Value>) -> Result<Value, IpcError> {
    let url = text(args.first());
    let page = parse_page_arg(args.get(1));
    let Some(source) = PAGE_SOURCE.get_or_init(ReqwestPageSource::new).as_ref() else {
        return Ok(blocked_json(
            &url,
            "unreachable",
            "That page could not be fetched.",
        ));
    };
    let pages = PAGE_CACHE.get_or_init(|| tokio::sync::Mutex::new(PageCache::new()));
    let pdf = |bytes: &[u8]| read_pdf(bytes).map_err(|error| error.to_string());
    let now = SystemClock.now_ms();
    let outcome = {
        let mut cache = pages.lock().await;
        if cache.holds(&url, now) {
            Some(read_page(&mut cache, source, &url, Some(page), now, &pdf).await)
        } else {
            None
        }
    };
    let outcome = match outcome {
        Some(cached) => cached,
        None => {
            // Fetch and rescue outside the shared cache lock so parallel reads never stall behind one slow paper.
            let keys = SourceKeys {
                openalex: keys::OPENALEX.key(&app),
                github: String::new(),
            };
            let mut fresh = PageCache::new();
            let outcome =
                read_page_with_rescue(&mut fresh, source, &keys, &url, Some(page), now, &pdf).await;
            pages.lock().await.absorb(fresh);
            outcome
        }
    };
    if let ReadOutcome::Page(PageRead {
        rescue: Some(rescue),
        ..
    }) = &outcome
    {
        // Core tracing is not routed to the app logs, so the rescue is logged here, by host only.
        let host = |address: &str| {
            tauri::Url::parse(address)
                .ok()
                .and_then(|parsed| parsed.host_str().map(str::to_owned))
        };
        app.state::<AppState>().diag.info(
            "net.oa_rescue",
            "page read from an open-access copy",
            Some(json!({
                "provider": rescue.provider,
                "from": host(&rescue.original_url),
                "to": host(&rescue.rescued_url),
            })),
        );
    }
    Ok(read_json(outcome, &url))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_shapes_match_the_renderer() {
        assert_eq!(
            blocked_json("https://a.test", "refused", "No."),
            json!({ "title": "", "text": "", "blocked": "refused", "url": "https://a.test", "reason": "No." })
        );
        assert_eq!(
            blocked_json("https://a.test", "human-verification", ""),
            json!({ "title": "", "text": "", "blocked": "human-verification", "url": "https://a.test" })
        );
    }

    #[test]
    fn search_outcome_leaves_cached_out_unless_true() {
        let mut outcome = Outcome {
            results: Vec::new(),
            answered: vec![Provider::Bing, Provider::Mojeek],
            tried: vec![Provider::Bing, Provider::Mojeek],
            status: Status::Ok,
            cached: false,
        };
        let value = search_outcome_json(&outcome);
        assert!(value.get("cached").is_none());
        assert_eq!(value["provider"], "bing, mojeek");
        outcome.cached = true;
        assert_eq!(search_outcome_json(&outcome)["cached"], true);
    }

    #[test]
    fn a_rescued_page_names_its_open_access_copy() {
        let page = PageRead {
            title: "Paper".to_owned(),
            text: "Body".to_owned(),
            url: "https://publisher.example/p".to_owned(),
            canonical_url: "https://arxiv.org/html/2401.01234".to_owned(),
            final_url: "https://arxiv.org/html/2401.01234".to_owned(),
            meta: draggy_web::page::PageMeta::default(),
            page_count: 1,
            page: 1,
            page_note: String::new(),
            rescue: Some(draggy_web::page::OaRescue {
                provider: "arxiv",
                original_url: "https://publisher.example/p".to_owned(),
                rescued_url: "https://arxiv.org/html/2401.01234".to_owned(),
                doi: None,
            }),
        };
        assert_eq!(
            page_json(page)["oaRescue"],
            json!({ "provider": "arxiv", "originalUrl": "https://publisher.example/p",
                "rescuedUrl": "https://arxiv.org/html/2401.01234", "doi": null })
        );
    }

    #[test]
    fn service_slots_are_the_two_known_ids() {
        assert!(service_slot(Some(&json!("openalex"))).is_some());
        assert!(service_slot(Some(&json!("github"))).is_some());
        assert!(service_slot(Some(&json!("brave"))).is_none());
        assert!(service_slot(None).is_none());
    }
}
