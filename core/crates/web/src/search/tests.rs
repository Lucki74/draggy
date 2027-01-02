use std::future::{Future, ready};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;
use crate::http::{HttpError, HttpResponse};
use crate::policy::UrlPolicy;

/// A virtual clock: sleeping moves time on at once.
#[derive(Clone, Default)]
struct Virtual(Arc<Mutex<u64>>);

impl Clock for Virtual {
    fn now_ms(&self) -> u64 {
        *self.0.lock().unwrap()
    }

    fn sleep(&self, ms: u64) -> impl Future<Output = ()> + Send {
        *self.0.lock().unwrap() += ms;
        ready(())
    }
}

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build()
        .unwrap()
}

fn page(body: &str, url: String) -> Result<HttpResponse, HttpError> {
    Ok(HttpResponse {
        status: 200,
        body: body.to_owned(),
        final_url: url,
    })
}

const CAPTCHA: &str = "<html><head><title>Captcha</title></head><body></body></html>";
const EMPTY: &str = "<html><body></body></html>";

/// A result page in `provider`'s own markup, with one result per link, in order.
fn page_of(provider: Provider, links: &[&str]) -> String {
    let items: String = links
        .iter()
        .map(|link| {
            let title = format!("Page {link}");
            match provider {
                Provider::DuckDuckGo => format!(r#"<div class="result"><a class="result__a" href="{link}">{title}</a></div>"#),
                Provider::Startpage => format!(r#"<div class="w-gl__result"><a class="w-gl__result-title" href="{link}"><h3>{title}</h3></a></div>"#),
                Provider::DuckDuckGoLite => format!(r#"<tr><td><a class="result-link" href="{link}">{title}</a></td></tr>"#),
                Provider::BraveHtml => format!(r#"<div class="snippet"><a href="{link}"><div class="title">{title}</div></a></div>"#),
                Provider::Ecosia => format!(r#"<article data-test-id="organic-result"><a data-test-id="result-link" href="{link}">{title}</a></article>"#),
                Provider::Yahoo => format!(r#"<div class="dd algo"><div class="compTitle"><a href="{link}"><h3>{title}</h3></a></div></div>"#),
                Provider::Bing => format!(r#"<li class="b_algo"><h2><a href="{link}">{title}</a></h2></li>"#),
                Provider::Mojeek => format!(r#"<li><h2><a class="title" href="{link}">{title}</a></h2></li>"#),
            }
        })
        .collect();
    let wrapped = match provider {
        Provider::DuckDuckGoLite => format!("<table>{items}</table>"),
        Provider::BraveHtml => format!(r#"<div id="results">{items}</div>"#),
        Provider::Bing => format!(r#"<ol id="b_results">{items}</ol>"#),
        Provider::Mojeek => format!(r#"<ul class="results-standard">{items}</ul>"#),
        _ => items,
    };
    format!("<html><body>{wrapped}</body></html>")
}

/// A DuckDuckGo page, for tests that read one page directly.
fn rows(links: &[&str]) -> String {
    page_of(Provider::DuckDuckGo, links)
}

/// The engine a request went to, from its address.
fn engine_of(url: &str) -> Provider {
    Provider::ALL
        .into_iter()
        .find(|provider| {
            build_request(*provider, "").url.split('?').next() == url.split('?').next()
        })
        .unwrap()
}

/// Answers each engine with the body `answer` picks for it, and counts requests.
struct Scripted<F> {
    answer: F,
    calls: AtomicUsize,
}

impl<F: Fn(Provider, &str) -> String + Send + Sync> Scripted<F> {
    fn new(answer: F) -> Self {
        Self {
            answer,
            calls: AtomicUsize::new(0),
        }
    }
}

impl<F: Fn(Provider, &str) -> String + Send + Sync> HttpClient for Scripted<F> {
    fn send(
        &self,
        request: HttpRequest,
    ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send {
        self.calls.fetch_add(1, Ordering::SeqCst);
        let body = (self.answer)(engine_of(&request.url), &request.url);
        ready(page(&body, request.url))
    }
}

fn auto() -> SearchConfig {
    SearchConfig::default()
}

#[test]
fn relative_links_resolve_against_the_final_url() {
    struct Moved;
    impl HttpClient for Moved {
        fn send(
            &self,
            _request: HttpRequest,
        ) -> impl Future<Output = Result<HttpResponse, HttpError>> + Send {
            ready(page(
                &rows(&["/item/1"]),
                "https://final.example.net/dir/page".to_owned(),
            ))
        }
    }
    let search = Search::new(Moved, Virtual::default());
    let rows = runtime()
        .block_on(search.fetch(Provider::DuckDuckGo, "term"))
        .unwrap();
    assert_eq!(rows[0].url, "https://final.example.net/item/1");
}

#[test]
fn a_wave_asks_three_engines_and_fuses_their_lists() {
    let http = Scripted::new(|provider, _url: &str| match provider {
        Provider::DuckDuckGo => page_of(
            provider,
            &["https://a.test/", "https://shared.test/page?utm_source=x"],
        ),
        Provider::Startpage => page_of(provider, &["https://shared.test/page/", "https://b.test/"]),
        _ => page_of(provider, &["https://c.test/"]),
    });
    let search = Search::new(http, Virtual::default());
    let outcome = runtime().block_on(search.run("term", &auto()));
    assert_eq!(outcome.status, Status::Ok);
    assert_eq!(
        outcome.tried,
        [
            Provider::DuckDuckGo,
            Provider::Startpage,
            Provider::DuckDuckGoLite
        ]
    );
    assert_eq!(
        outcome.provider_label().as_deref(),
        Some("duckduckgo, startpage, duckduckgo-lite")
    );
    let urls: Vec<&str> = outcome.results.iter().map(|row| row.url.as_str()).collect();
    // The shared page is in two lists, so it beats every page that is first in only one.
    assert_eq!(
        urls,
        [
            "https://shared.test/page/",
            "https://a.test/",
            "https://c.test/",
            "https://b.test/",
        ]
    );
    assert_eq!(search.http.calls.load(Ordering::SeqCst), 3);
}

#[test]
fn rank_fusion_scores_by_reciprocal_rank_and_dedupes_by_canonical_url() {
    let result = |url: &str, snippet: &str| SearchResult {
        title: url.to_owned(),
        url: url.to_owned(),
        snippet: snippet.to_owned(),
    };
    let fused = fuse(&[
        vec![
            result("https://x.test/", "x"),
            result("https://y.test/a", ""),
        ],
        vec![
            result("https://z.test/", "z"),
            result("https://y.test/a/#top", "y"),
        ],
    ]);
    let urls: Vec<&str> = fused.iter().map(|row| row.url.as_str()).collect();
    assert_eq!(
        urls,
        ["https://y.test/a", "https://x.test/", "https://z.test/"]
    );
    assert_eq!(
        fused[0].snippet, "y",
        "an empty snippet is filled from the duplicate"
    );
}

/// Holds every request until `parties` requests are open at once. Sequential requests would never get through.
struct Gate {
    barrier: tokio::sync::Barrier,
}

impl HttpClient for Gate {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        self.barrier.wait().await;
        let engine = engine_of(&request.url);
        page(
            &page_of(engine, &[&format!("https://{}.test/", engine.id())]),
            request.url,
        )
    }
}

#[test]
fn a_wave_and_two_searches_run_side_by_side() {
    let gate = Gate {
        barrier: tokio::sync::Barrier::new(2 * FAN_OUT),
    };
    let search = Search::new(gate, Virtual::default());
    let config = auto();
    let both = async { tokio::join!(search.run("first", &config), search.run("second", &config)) };
    let (first, second) = runtime()
        .block_on(async { tokio::time::timeout(Duration::from_secs(5), both).await })
        .expect("six requests were open at once");
    assert_eq!(first.status, Status::Ok);
    assert_eq!(second.status, Status::Ok);
}

/// Answers after a real pause, so a second identical search arrives while the first is still out.
struct Slow {
    calls: AtomicUsize,
}

impl HttpClient for Slow {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(20)).await;
        page(
            &page_of(engine_of(&request.url), &["https://a.test/"]),
            request.url,
        )
    }
}

#[test]
fn identical_searches_in_flight_share_one_set_of_requests() {
    let search = Search::new(
        Slow {
            calls: AtomicUsize::new(0),
        },
        Virtual::default(),
    );
    let config = auto();
    let (first, second) = runtime()
        .block_on(async { tokio::join!(search.run("Same", &config), search.run("same", &config)) });
    assert_eq!(search.http.calls.load(Ordering::SeqCst), FAN_OUT);
    assert!(!first.cached);
    assert!(second.cached);
    assert_eq!(first.results, second.results);
    assert!(locked(&search.in_flight).is_empty());
}

#[test]
fn an_engine_empty_while_others_answer_is_ranked_down() {
    let http = Scripted::new(|provider, _url: &str| match provider {
        Provider::Startpage => EMPTY.to_owned(),
        _ => page_of(provider, &["https://a.test/"]),
    });
    let search = Search::new(http, Virtual::default());
    let runtime = runtime();
    runtime.block_on(search.run("common", &auto()));
    let health = search.health();
    assert!(health.get(Provider::Startpage).score() < 0.0);
    assert!(health.get(Provider::DuckDuckGo).score() > 0.0);
    let next = runtime.block_on(search.run("another", &auto()));
    assert_eq!(
        next.tried,
        [
            Provider::DuckDuckGo,
            Provider::DuckDuckGoLite,
            Provider::BraveHtml
        ]
    );
}

#[test]
fn an_empty_wave_moves_on_to_the_next_engines() {
    let http = Scripted::new(|provider, _url: &str| match provider {
        Provider::BraveHtml => page_of(provider, &["https://late.test/"]),
        _ => EMPTY.to_owned(),
    });
    let search = Search::new(http, Virtual::default());
    let outcome = runtime().block_on(search.run("term", &auto()));
    assert_eq!(outcome.status, Status::Ok);
    assert_eq!(outcome.answered, [Provider::BraveHtml]);
    assert_eq!(outcome.tried.len(), 2 * FAN_OUT);
}

#[test]
fn a_chosen_engine_is_asked_alone_first() {
    let http = Scripted::new(|provider, _url: &str| page_of(provider, &["https://a.test/"]));
    let search = Search::new(http, Virtual::default());
    let config = SearchConfig {
        search_provider: "mojeek".to_owned(),
    };
    let outcome = runtime().block_on(search.run("term", &config));
    assert_eq!(outcome.tried, [Provider::Mojeek]);
    assert_eq!(outcome.answered, [Provider::Mojeek]);
}

#[test]
fn retired_and_unknown_choices_mean_auto() {
    for retired in ["brave", "searxng", "", "nonsense"] {
        let config = SearchConfig {
            search_provider: retired.to_owned(),
        };
        assert_eq!(build_chain(&config), Provider::ALL);
    }
}

#[test]
fn all_cooling_down_still_asks_the_engine_due_back_first() {
    let search = Search::new(
        Scripted::new(|_provider, _url: &str| CAPTCHA.to_owned()),
        Virtual::default(),
    );
    let runtime = runtime();
    let first = runtime.block_on(search.run("term", &auto()));
    assert_eq!(first.status, Status::Blocked);
    assert_eq!(first.tried, Provider::ALL);
    let second = runtime.block_on(search.run("term", &auto()));
    assert_eq!(second.status, Status::Blocked);
    assert_eq!(second.tried, [Provider::DuckDuckGo]);
}

#[test]
fn a_repeat_call_to_one_engine_waits_out_its_gap() {
    let search = Search::new(
        Scripted::new(|provider, _url: &str| page_of(provider, &["https://a.test/"])),
        Virtual::default(),
    );
    let runtime = runtime();
    runtime.block_on(search.run("one", &auto()));
    let before = search.clock.now_ms();
    runtime.block_on(search.run("two", &auto()));
    assert_eq!(search.clock.now_ms() - before, PROVIDER_GAP_MS);
}

#[test]
fn a_quoted_phrase_that_finds_nothing_is_asked_again_without_quotes() {
    let http = Scripted::new(|provider, url: &str| {
        if url.contains("%22") {
            EMPTY.to_owned()
        } else {
            page_of(provider, &["https://a.test/"])
        }
    });
    let search = Search::new(http, Virtual::default());
    let outcome = runtime().block_on(search.run("\"machine that thinks\" Simon", &auto()));
    assert_eq!(outcome.status, Status::Ok);
    assert!(!outcome.results.is_empty());
}

#[test]
fn empty_with_an_engine_blocked_is_not_remembered() {
    let http = Scripted::new(|provider, _url: &str| {
        if provider == Provider::DuckDuckGo {
            CAPTCHA.to_owned()
        } else {
            EMPTY.to_owned()
        }
    });
    let search = Search::new(http, Virtual::default());
    let runtime = runtime();
    let first = runtime.block_on(search.run("term", &auto()));
    assert_eq!(first.status, Status::Empty);
    let second = runtime.block_on(search.run("term", &auto()));
    assert!(!second.cached);
    assert!(!second.tried.contains(&Provider::DuckDuckGo));
}

#[test]
fn a_saved_cooldown_holds_for_the_same_version_and_clears_on_a_new_one() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("search-health.json");
    let clock = Virtual::default();
    let http = |_: ()| {
        Scripted::new(|provider, _url: &str| {
            if provider == Provider::DuckDuckGo {
                CAPTCHA.to_owned()
            } else {
                page_of(provider, &["https://a.test/"])
            }
        })
    };
    let first = Search::new(http(()), clock.clone()).with_health_file(path.clone(), "3.0.0");
    runtime().block_on(first.run("term", &auto()));
    let now = clock.now_ms();

    let same = Search::new(http(()), clock.clone()).with_health_file(path.clone(), "3.0.0");
    assert!(same.health().cooling(Provider::DuckDuckGo, now));
    let outcome = runtime().block_on(same.run("other", &auto()));
    assert!(!outcome.tried.contains(&Provider::DuckDuckGo));

    let upgraded = Search::new(http(()), clock).with_health_file(path, "3.0.1");
    assert!(!upgraded.health().cooling(Provider::DuckDuckGo, now));
}

#[test]
fn every_engine_page_is_public_and_policed_on_each_hop() {
    for provider in Provider::ALL {
        let request = build_request(provider, "term");
        assert!(
            request.page,
            "{provider:?} goes through the scraping client"
        );
        assert!(
            request.follow_redirects,
            "{provider:?} lets the policy check each hop"
        );
        assert!(UrlPolicy::new().is_fetchable_url(&request.url, false));
        let names: Vec<&str> = request
            .headers
            .iter()
            .map(|(name, _)| name.as_str())
            .collect();
        assert_eq!(
            names[..4],
            [
                "User-Agent",
                "Accept",
                "Accept-Language",
                "Upgrade-Insecure-Requests"
            ]
        );
    }
    let bing = build_request(Provider::Bing, "term");
    assert!(
        bing.headers
            .iter()
            .any(|(name, value)| name == "Cookie" && value.contains("_EDGE_S=mkt=en-us"))
    );
}

/// Tokio's paused clock: waits take no real time, yet requests and sleeps still finish in the order they would.
#[derive(Clone)]
struct Paused(tokio::time::Instant);

impl Clock for Paused {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.0.elapsed().as_millis()).unwrap()
    }

    fn sleep(&self, ms: u64) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(Duration::from_millis(ms))
    }
}

/// How one engine behaves in a timed search.
#[derive(Clone, Copy)]
enum Pace {
    After(u64),
    EmptyAfter(u64),
    RefusedAfter(u64),
    Stalled,
}

/// Lets each engine answer at its own pace and counts the requests that are open.
struct Timed<F> {
    pace: F,
    open: AtomicUsize,
}

/// Counts a request as closed when it finishes or is dropped.
struct OpenRequest<'a>(&'a AtomicUsize);

impl Drop for OpenRequest<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

impl<F: Fn(Provider) -> Pace + Send + Sync> HttpClient for Timed<F> {
    async fn send(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        self.open.fetch_add(1, Ordering::SeqCst);
        let _open = OpenRequest(&self.open);
        let engine = engine_of(&request.url);
        let pause = |ms| tokio::time::sleep(Duration::from_millis(ms));
        match (self.pace)(engine) {
            Pace::After(ms) => {
                pause(ms).await;
                let link = format!("https://{}.test/", engine.id());
                page(&page_of(engine, &[&link]), request.url)
            }
            Pace::EmptyAfter(ms) => {
                pause(ms).await;
                page(EMPTY, request.url)
            }
            Pace::RefusedAfter(ms) => {
                pause(ms).await;
                Err(HttpError::Failed("connection refused".to_owned()))
            }
            Pace::Stalled => {
                tokio::time::sleep(request.timeout).await;
                Err(HttpError::Timeout)
            }
        }
    }
}

/// A search over engines that answer at the pace `pace` gives them. Call it inside a paused runtime.
fn timed<F: Fn(Provider) -> Pace + Send + Sync>(pace: F) -> Search<Timed<F>, Paused> {
    let http = Timed {
        pace,
        open: AtomicUsize::new(0),
    };
    Search::new(http, Paused(tokio::time::Instant::now()))
}

/// Runs one search and says how long it took. No request may outlive it.
async fn time_search<F: Fn(Provider) -> Pace + Send + Sync>(
    search: &Search<Timed<F>, Paused>,
    query: &str,
) -> (Outcome, u64) {
    let started = search.clock.now_ms();
    let outcome = search.run(query, &auto()).await;
    assert_eq!(search.http.open.load(Ordering::SeqCst), 0);
    (outcome, search.clock.now_ms() - started)
}

const FIRST_WAVE: [Provider; FAN_OUT] = [
    Provider::DuckDuckGo,
    Provider::Startpage,
    Provider::DuckDuckGoLite,
];

#[tokio::test(start_paused = true)]
async fn healthy_engines_are_all_waited_for_and_fused_in_wave_order() {
    // The last engine of the wave answers first, which must not move its results or its name up.
    let search = timed(|provider| match provider {
        Provider::DuckDuckGo => Pace::After(900),
        Provider::Startpage => Pace::After(500),
        _ => Pace::After(100),
    });
    let (outcome, took_ms) = time_search(&search, "term").await;
    assert_eq!(outcome.answered, FIRST_WAVE);
    let urls: Vec<&str> = outcome.results.iter().map(|row| row.url.as_str()).collect();
    assert_eq!(
        urls,
        [
            "https://duckduckgo.test/",
            "https://startpage.test/",
            "https://duckduckgo-lite.test/",
        ]
    );
    assert!((900..950).contains(&took_ms), "{took_ms} ms");
}

#[tokio::test(start_paused = true)]
async fn a_stalled_engine_is_dropped_after_the_grace_and_not_asked_next_time() {
    let search = timed(|provider| match provider {
        Provider::Startpage => Pace::Stalled,
        _ => Pace::After(200),
    });
    let (first, took_ms) = time_search(&search, "one").await;
    assert_eq!(first.status, Status::Ok);
    assert_eq!(first.tried, FIRST_WAVE);
    assert_eq!(
        first.answered,
        [Provider::DuckDuckGo, Provider::DuckDuckGoLite]
    );
    assert!(
        (200 + GRACE_MS..250 + GRACE_MS).contains(&took_ms),
        "{took_ms} ms"
    );
    assert!(search.health().get(Provider::Startpage).score() < 0.0);

    let (second, _) = time_search(&search, "two").await;
    assert_eq!(second.answered.len(), FAN_OUT);
    assert!(!second.tried.contains(&Provider::Startpage));
}

#[tokio::test(start_paused = true)]
async fn an_empty_page_or_a_refusal_does_not_start_the_grace() {
    let search = timed(|provider| match provider {
        Provider::DuckDuckGo => Pace::EmptyAfter(50),
        Provider::Startpage => Pace::RefusedAfter(50),
        _ => Pace::After(5_000),
    });
    let (outcome, took_ms) = time_search(&search, "term").await;
    assert_eq!(outcome.answered, [Provider::DuckDuckGoLite]);
    assert!((5_000..5_050).contains(&took_ms), "{took_ms} ms");
}

#[tokio::test(start_paused = true)]
async fn a_refused_connection_costs_no_grace_and_keeps_its_rank() {
    let search = timed(|provider| match provider {
        Provider::Startpage => Pace::RefusedAfter(10),
        _ => Pace::After(200),
    });
    let (outcome, took_ms) = time_search(&search, "term").await;
    assert_eq!(
        outcome.answered,
        [Provider::DuckDuckGo, Provider::DuckDuckGoLite]
    );
    assert!((200..250).contains(&took_ms), "{took_ms} ms");
    assert!(search.health().get(Provider::Startpage).score() >= 0.0);
}

#[tokio::test(start_paused = true)]
async fn a_wave_of_stalled_engines_times_out_and_the_next_wave_answers() {
    let search = timed(|provider| {
        if FIRST_WAVE.contains(&provider) {
            Pace::Stalled
        } else {
            Pace::After(200)
        }
    });
    let (first, took_ms) = time_search(&search, "one").await;
    assert_eq!(first.status, Status::Ok);
    assert_eq!(first.tried.len(), 2 * FAN_OUT);
    assert!((30_200..30_300).contains(&took_ms), "{took_ms} ms");

    let (second, took_ms) = time_search(&search, "two").await;
    assert!(
        !second
            .tried
            .iter()
            .any(|provider| FIRST_WAVE.contains(provider))
    );
    assert!(took_ms < 1_500, "{took_ms} ms");
}

#[tokio::test(start_paused = true)]
async fn engines_that_all_stall_end_as_unavailable() {
    let search = timed(|_provider| Pace::Stalled);
    let (outcome, took_ms) = time_search(&search, "term").await;
    assert_eq!(outcome.status, Status::Unavailable);
    assert_eq!(outcome.tried, Provider::ALL);
    assert!((90_000..90_100).contains(&took_ms), "{took_ms} ms");
}

#[tokio::test(start_paused = true)]
async fn an_engine_dropped_while_queued_for_its_turn_is_not_marked_down() {
    let search = timed(|_provider| Pace::After(200));
    // As if other searches had booked the engine for the next five seconds.
    locked(&search.pacing).insert(Provider::Startpage, 5_000);
    let (outcome, took_ms) = time_search(&search, "term").await;
    assert_eq!(
        outcome.answered,
        [Provider::DuckDuckGo, Provider::DuckDuckGoLite]
    );
    assert!(took_ms < 250 + GRACE_MS, "{took_ms} ms");
    assert_eq!(
        search.health().get(Provider::Startpage),
        health::EngineHealth::default()
    );
}

/// Sends Startpage's requests to a local server. The other engines answer once that server has sent half its page.
struct HalfPage {
    http: crate::http::ReqwestClient,
    server: String,
    half_sent: tokio::sync::Semaphore,
}

impl HttpClient for HalfPage {
    async fn send(&self, mut request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let engine = engine_of(&request.url);
        if engine == Provider::Startpage {
            request.url.clone_from(&self.server);
            request.follow_redirects = false;
            return self.http.send(request).await;
        }
        let _sent = self.half_sent.acquire().await.unwrap();
        page(&page_of(engine, &["https://a.test/"]), request.url)
    }
}

#[tokio::test]
async fn an_engine_that_stalls_half_way_through_its_page_is_dropped_and_disconnected() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let search = Search::new(
        HalfPage {
            http: crate::http::ReqwestClient::new().unwrap(),
            server: format!("http://{}/", listener.local_addr().unwrap()),
            half_sent: tokio::sync::Semaphore::new(0),
        },
        Virtual::default(),
    );
    let serve = async {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut buffer = [0; 4096];
        assert!(socket.read(&mut buffer).await.unwrap() > 0);
        let half = "HTTP/1.1 200 OK\r\nContent-Length: 1000\r\n\r\n<html><body>";
        socket.write_all(half.as_bytes()).await.unwrap();
        search.http.half_sent.add_permits(FAN_OUT);
        // The client hanging up ends the read, with nothing or with a reset.
        matches!(socket.read(&mut buffer).await, Ok(0) | Err(_))
    };
    let config = auto();
    let both = async { tokio::join!(search.run("term", &config), serve) };
    let (outcome, hung_up) = tokio::time::timeout(Duration::from_secs(10), both)
        .await
        .expect("the stalled page was dropped");
    assert!(hung_up);
    assert_eq!(
        outcome.answered,
        [Provider::DuckDuckGo, Provider::DuckDuckGoLite]
    );
    assert!(search.health().get(Provider::Startpage).score() < 0.0);
}
