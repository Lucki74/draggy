//! Keyless web search: engine ranking by health, fan-out, rank fusion, pacing, coalescing and a cache.
//! Scrapers parse the page as received, so a page that needs JavaScript to fill in results parses empty.

mod dom;
pub mod health;
mod parse;

use std::collections::HashMap;
use std::collections::hash_map::RandomState;
use std::future::Future;
use std::hash::{BuildHasher, Hasher};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use futures_util::stream::{FuturesUnordered, StreamExt};
use tokio::sync::watch;

use crate::http::{HttpClient, HttpError, HttpRequest, Method};
use health::{Answer, HealthTable};

pub use parse::{
    ProviderError, block_reason, canonical_url, domain_of, normalise_results, parse_response,
    unwrap_redirect,
};

pub const RESULT_LIMIT: usize = 10;
/// The smallest gap between two requests to one engine. Firing five at once returns empty pages.
pub const PROVIDER_GAP_MS: u64 = 900;
/// At most this much is added to each gap, so requests to one engine do not tick like a clock.
pub const PACING_JITTER_MS: u64 = 400;
/// Repeated questions are answered from memory for this long.
pub const CACHE_TTL_MS: u64 = 5 * 60 * 1000;
pub const CACHE_LIMIT: usize = 80;
/// How long an engine that served a block page is left alone, by how many blocks in a row.
pub const COOLDOWNS_MS: [u64; 3] = [30_000, 120_000, 600_000];
/// How many engines one wave asks at once.
pub const FAN_OUT: usize = 3;
/// How long the rest of a wave may still take once one engine has found results.
pub const GRACE_MS: u64 = 1_000;
/// The `k` of Reciprocal Rank Fusion: a result at rank `r` (from 1) in one engine's list scores `1 / (k + r)`.
pub const RRF_K: f64 = 60.0;
pub const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const QUOTE_MARKS: [char; 3] = ['"', '\u{201C}', '\u{201D}'];
const PAGE_TIMEOUT: Duration = Duration::from_secs(30);

/// The engines, in the order an untried table ranks them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provider {
    DuckDuckGo,
    Startpage,
    DuckDuckGoLite,
    BraveHtml,
    Ecosia,
    Yahoo,
    Bing,
    Mojeek,
}

impl Provider {
    pub const ALL: [Provider; 8] = [
        Provider::DuckDuckGo,
        Provider::Startpage,
        Provider::DuckDuckGoLite,
        Provider::BraveHtml,
        Provider::Ecosia,
        Provider::Yahoo,
        Provider::Bing,
        Provider::Mojeek,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::DuckDuckGo => "duckduckgo",
            Self::Startpage => "startpage",
            Self::DuckDuckGoLite => "duckduckgo-lite",
            Self::BraveHtml => "brave-html",
            Self::Ecosia => "ecosia",
            Self::Yahoo => "yahoo",
            Self::Bing => "bing",
            Self::Mojeek => "mojeek",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.id() == id)
    }
}

/// The settings a search reads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SearchConfig {
    /// An engine id, or "auto". Empty, unknown and retired values ("brave", "searxng") mean "auto".
    pub search_provider: String,
}

/// The engine the user chose, or None for "auto".
fn chosen(config: &SearchConfig) -> Option<Provider> {
    Provider::from_id(&config.search_provider)
}

/// Every engine, the chosen one first and the others in their usual order.
pub fn build_chain(config: &SearchConfig) -> Vec<Provider> {
    let first = chosen(config);
    first
        .into_iter()
        .chain(
            Provider::ALL
                .into_iter()
                .filter(|provider| Some(*provider) != first),
        )
        .collect()
}

/// The headers a browser sends when it opens a page from the address bar, in its order.
const BROWSER_HEADERS: [(&str, &str); 8] = [
    ("User-Agent", DESKTOP_USER_AGENT),
    (
        "Accept",
        "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
    ),
    ("Accept-Language", "en-US,en;q=0.9"),
    ("Upgrade-Insecure-Requests", "1"),
    ("Sec-Fetch-Dest", "document"),
    ("Sec-Fetch-Mode", "navigate"),
    ("Sec-Fetch-Site", "none"),
    ("Sec-Fetch-User", "?1"),
];

/// Bing picks a market from the address it sees unless these say otherwise.
const BING_MARKET_COOKIE: &str = "_EDGE_CD=m=en-us&u=en-us; _EDGE_S=mkt=en-us&ui=en-us";

/// The page an engine is asked for. Every page goes through the scraping client, which holds each hop to the policy.
pub fn build_request(provider: Provider, term: &str) -> HttpRequest {
    let query = draggy_js::encode_uri_component(term);
    let url = match provider {
        Provider::DuckDuckGo => format!("https://html.duckduckgo.com/html/?q={query}"),
        Provider::Startpage => format!("https://www.startpage.com/sp/search?query={query}"),
        Provider::DuckDuckGoLite => format!("https://lite.duckduckgo.com/lite/?q={query}"),
        Provider::BraveHtml => format!("https://search.brave.com/search?q={query}"),
        Provider::Ecosia => format!("https://www.ecosia.org/search?q={query}"),
        Provider::Yahoo => format!("https://search.yahoo.com/search?p={query}"),
        Provider::Bing => format!("https://www.bing.com/search?q={query}"),
        Provider::Mojeek => format!("https://www.mojeek.com/search?q={query}"),
    };
    let mut headers: Vec<(String, String)> = BROWSER_HEADERS
        .iter()
        .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
        .collect();
    if provider == Provider::Bing {
        headers.push(("Cookie".to_owned(), BING_MARKET_COOKIE.to_owned()));
    }
    HttpRequest {
        method: Method::Get,
        url,
        headers,
        timeout: PAGE_TIMEOUT,
        follow_redirects: true,
        page: true,
    }
}

/// One result: a title, an http(s) url and a snippet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SearchResult {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

/// `Ok` means some engine answered with results. `Empty` means the web had nothing. `Unavailable` means nobody answered.
/// `Blocked` means no engine answered and at least one refused us with a block page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Empty,
    Unavailable,
    Blocked,
}

impl Status {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Empty => "empty",
            Self::Unavailable => "unavailable",
            Self::Blocked => "blocked",
        }
    }
}

/// What a search returned: the fused results, the engines whose results they are, the engines asked in order, and the
/// status. `cached` marks an answer from memory or from an identical search that was already running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub results: Vec<SearchResult>,
    pub answered: Vec<Provider>,
    pub tried: Vec<Provider>,
    pub status: Status,
    pub cached: bool,
}

impl Outcome {
    fn nothing(status: Status, tried: Vec<Provider>) -> Self {
        Self {
            results: Vec::new(),
            answered: Vec::new(),
            tried,
            status,
            cached: false,
        }
    }

    /// The engines that answered, as one label ("bing, mojeek"), or None when none did.
    pub fn provider_label(&self) -> Option<String> {
        (!self.answered.is_empty()).then(|| {
            self.answered
                .iter()
                .map(|provider| provider.id())
                .collect::<Vec<_>>()
                .join(", ")
        })
    }
}

/// Milliseconds, sleeping and jitter, injected so tests run pacing and the cache on a virtual clock.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
    fn sleep(&self, ms: u64) -> impl Future<Output = ()> + Send;
    /// A random wait below `max_ms`. A test clock keeps the default, none.
    fn jitter_ms(&self, max_ms: u64) -> u64 {
        let _ = max_ms;
        0
    }
}

/// Wall time and tokio sleeps.
#[derive(Debug, Clone, Copy, Default)]
pub struct SystemClock;

impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
            .unwrap_or_default()
    }

    fn sleep(&self, ms: u64) -> impl Future<Output = ()> + Send {
        tokio::time::sleep(Duration::from_millis(ms))
    }

    /// Each `RandomState` is keyed afresh, which is randomness enough for spacing requests.
    fn jitter_ms(&self, max_ms: u64) -> u64 {
        if max_ms == 0 {
            return 0;
        }
        let mut hasher = RandomState::new().build_hasher();
        hasher.write_u64(self.now_ms());
        hasher.finish() % max_ms
    }
}

struct CacheEntry {
    key: String,
    at_ms: u64,
    outcome: Outcome,
}

/// Where the health table is kept between runs, and the app version that stamps it.
struct HealthFile {
    path: PathBuf,
    version: String,
    /// Held only while the file is written, never across a request.
    writing: Mutex<()>,
}

/// A search for the same key that is already running, and the outcome it will publish.
type Flights = Mutex<HashMap<String, watch::Receiver<Option<Outcome>>>>;

/// Runs keyless searches. Every method takes `&self`: locks guard only in-memory tables and none is held across a
/// request, so searches run side by side and one slow engine holds up nobody else.
pub struct Search<H, C> {
    http: H,
    clock: C,
    health: RwLock<HealthTable>,
    /// The earliest time each engine may be asked next.
    pacing: Mutex<HashMap<Provider, u64>>,
    cache: RwLock<Vec<CacheEntry>>,
    in_flight: Flights,
    file: Option<HealthFile>,
}

/// Takes the guard of a lock even if a thread panicked while holding it: the tables stay usable.
fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One engine's parsed page, or why there is none.
type Reply = Result<Vec<SearchResult>, ProviderError>;

/// Whether a search asks the engines itself or waits for an identical one already running.
enum Flight {
    Lead(watch::Sender<Option<Outcome>>),
    Follow(watch::Receiver<Option<Outcome>>),
}

/// Removes a finished search from the in-flight table, also when its future is dropped half way.
struct Landing<'a> {
    flights: &'a Flights,
    key: String,
}

impl Drop for Landing<'_> {
    fn drop(&mut self) {
        locked(self.flights).remove(&self.key);
    }
}

impl<H: HttpClient, C: Clock> Search<H, C> {
    pub fn new(http: H, clock: C) -> Self {
        Self {
            http,
            clock,
            health: RwLock::new(HealthTable::default()),
            pacing: Mutex::new(HashMap::new()),
            cache: RwLock::new(Vec::new()),
            in_flight: Mutex::new(HashMap::new()),
            file: None,
        }
    }

    /// Reads the health table from `path` and writes it back after every search. A table written by another
    /// `version` is ignored, so a release whose parsers changed does not inherit cooldowns earned by the old ones.
    pub fn with_health_file(mut self, path: PathBuf, version: &str) -> Self {
        self.health = RwLock::new(HealthTable::load(&path, version));
        self.file = Some(HealthFile {
            path,
            version: version.to_owned(),
            writing: Mutex::new(()),
        });
        self
    }

    /// The health table as it stands, for logs and tests.
    pub fn health(&self) -> HealthTable {
        self.health
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// Searches until something answers. An empty query asks no engine. A quoted phrase that matches nothing is asked
    /// once more without its quotes, since an exact phrase misremembered by a word finds no page at all.
    pub async fn run(&self, query: &str, config: &SearchConfig) -> Outcome {
        let outcome = self.run_term(query, config).await;
        if outcome.status != Status::Empty || !query.contains(QUOTE_MARKS) {
            return outcome;
        }
        let loose = query.replace(QUOTE_MARKS, " ");
        let loose = loose.split_whitespace().collect::<Vec<_>>().join(" ");
        if loose.is_empty() {
            return outcome;
        }
        tracing::info!(target: "net.search", "search empty, asking again without quotes");
        let mut retried = self.run_term(&loose, config).await;
        let mut tried = outcome.tried;
        tried.append(&mut retried.tried);
        Outcome { tried, ..retried }
    }

    /// One term: from memory, from an identical search already running, or from the engines.
    async fn run_term(&self, query: &str, config: &SearchConfig) -> Outcome {
        let term = draggy_js::trim(query);
        if term.is_empty() {
            return Outcome::nothing(Status::Empty, Vec::new());
        }
        let mode = chosen(config).map_or("auto", Provider::id);
        let key = format!("{mode}::{}", term.to_lowercase());
        if let Some(hit) = self.read_cache(&key) {
            return Outcome {
                cached: true,
                ..hit
            };
        }
        match self.board(&key) {
            Flight::Lead(publish) => {
                let _landing = Landing {
                    flights: &self.in_flight,
                    key: key.clone(),
                };
                let outcome = self.fan_out(term, config, &key).await;
                publish.send_replace(Some(outcome.clone()));
                outcome
            }
            Flight::Follow(mut running) => {
                let published = running
                    .wait_for(Option::is_some)
                    .await
                    .ok()
                    .and_then(|done| done.clone());
                match published {
                    Some(outcome) => Outcome {
                        cached: true,
                        ..outcome
                    },
                    // The search we waited on was dropped before it finished, so this one asks the engines itself.
                    None => self.fan_out(term, config, &key).await,
                }
            }
        }
    }

    /// Joins the search already running for `key`, or registers this one as running.
    fn board(&self, key: &str) -> Flight {
        let mut flights = locked(&self.in_flight);
        if let Some(running) = flights.get(key) {
            return Flight::Follow(running.clone());
        }
        let (publish, running) = watch::channel(None);
        flights.insert(key.to_owned(), running);
        Flight::Lead(publish)
    }

    /// The engines to ask, healthiest first, and whether any was skipped for its cooldown. A chosen engine stays first
    /// unless it is cooling down. When every engine is cooling down, the one due back first is still asked, so a search
    /// never fails without a request.
    fn ranked(&self, config: &SearchConfig, now_ms: u64) -> (Vec<Provider>, bool) {
        let health = self.health.read().unwrap_or_else(PoisonError::into_inner);
        let chain = build_chain(config);
        let mut open: Vec<Provider> = chain
            .iter()
            .copied()
            .filter(|provider| !health.cooling(*provider, now_ms))
            .collect();
        let skipped = open.len() < chain.len();
        let pinned = usize::from(chosen(config).is_some() && open.first() == chain.first());
        open[pinned..].sort_by(|a, b| health.get(*b).score().total_cmp(&health.get(*a).score()));
        if open.is_empty() {
            open.extend(
                chain
                    .iter()
                    .copied()
                    .min_by_key(|provider| health.get(*provider).cooling_until_ms),
            );
        }
        (open, skipped)
    }

    /// Asks the ranked engines a wave at a time until a wave finds something, then fuses that wave's lists.
    async fn fan_out(&self, term: &str, config: &SearchConfig, key: &str) -> Outcome {
        let (order, mut any_blocked) = self.ranked(config, self.clock.now_ms());
        // A chosen engine is asked alone first, so its own results are what the user sees when it answers.
        let first_wave = if chosen(config).is_some() && order.first() == chosen(config).as_ref() {
            1
        } else {
            FAN_OUT
        };
        let mut tried = Vec::new();
        let mut any_answered = false;
        let mut rest = order.as_slice();
        while !rest.is_empty() {
            let size = if tried.is_empty() {
                first_wave
            } else {
                FAN_OUT
            };
            let (wave, later) = rest.split_at(size.min(rest.len()));
            rest = later;
            tried.extend_from_slice(wave);
            let answers = self.ask_wave(wave, term).await;
            let any_hits = answers
                .iter()
                .any(|answer| matches!(answer, Some(Ok(rows)) if !rows.is_empty()));
            let mut lists = Vec::new();
            let mut answered = Vec::new();
            let now_ms = self.clock.now_ms();
            {
                let mut health = self.health.write().unwrap_or_else(PoisonError::into_inner);
                for (provider, answer) in wave.iter().copied().zip(answers) {
                    let Some(answer) = answer else { continue };
                    match answer {
                        Ok(rows) if !rows.is_empty() => {
                            any_answered = true;
                            health.record(provider, Answer::Hits, now_ms);
                            answered.push(provider);
                            lists.push(rows);
                        }
                        Ok(_) => {
                            any_answered = true;
                            if any_hits {
                                tracing::warn!(target: "net.search", provider = provider.id(), "provider empty while others answered");
                                health.record(provider, Answer::SoftBlocked, now_ms);
                            } else {
                                health.record(provider, Answer::Empty, now_ms);
                            }
                        }
                        Err(ProviderError::Blocked(reason)) => {
                            any_blocked = true;
                            let cooldown_ms = health.record(provider, Answer::Blocked, now_ms);
                            tracing::warn!(target: "net.search", provider = provider.id(), reason, cooldown_ms, "provider blocked");
                        }
                        Err(ProviderError::Http(HttpError::Timeout)) => {
                            health.record(provider, Answer::TimedOut, now_ms);
                        }
                        Err(_) => {
                            health.record(provider, Answer::Failed, now_ms);
                        }
                    }
                }
            }
            self.save_health();
            if !lists.is_empty() {
                let outcome = Outcome {
                    results: fuse(&lists),
                    answered,
                    tried,
                    status: Status::Ok,
                    cached: false,
                };
                self.write_cache(key, &outcome);
                return outcome;
            }
        }

        // A block page parses to nothing, so it must never read as an empty web: that would be remembered.
        let status = if any_answered {
            Status::Empty
        } else if any_blocked {
            Status::Blocked
        } else {
            Status::Unavailable
        };
        let outcome = Outcome::nothing(status, tried);
        // An outage or a block is worth retrying later, so only a genuine empty result is remembered. Empty with an
        // engine blocked or skipped for its cooldown means part of the web went unasked, so it is not remembered either.
        if status == Status::Empty && !any_blocked {
            self.write_cache(key, &outcome);
        }
        outcome
    }

    /// Asks a wave at once, replies in wave order. After the first results the others get `GRACE_MS`, then are dropped:
    /// one that had that long to answer counts as timed out, one whose turn came later gets None.
    async fn ask_wave(&self, wave: &[Provider], term: &str) -> Vec<Option<Reply>> {
        let turns: Vec<u64> = wave
            .iter()
            .map(|provider| self.reserve_turn(*provider))
            .collect();
        let mut replies: Vec<Option<Reply>> = wave.iter().map(|_| None).collect();
        let mut asking: FuturesUnordered<_> = wave
            .iter()
            .zip(&turns)
            .enumerate()
            .map(|(place, (provider, turn_ms))| async move {
                (place, self.ask(*provider, term, *turn_ms).await)
            })
            .collect();
        // Lazy, so the grace starts at its first poll: after the first results, with an engine still out.
        let grace = async { self.clock.sleep(GRACE_MS).await };
        tokio::pin!(grace);
        let mut found = false;
        loop {
            tokio::select! {
                biased;
                next = asking.next() => {
                    let Some((place, reply)) = next else { break };
                    found |= matches!(&reply, Ok(rows) if !rows.is_empty());
                    replies[place] = Some(reply);
                }
                () = &mut grace, if found => break,
            }
        }
        drop(asking);
        let now_ms = self.clock.now_ms();
        for ((provider, turn_ms), reply) in wave.iter().zip(turns).zip(&mut replies) {
            let waited_ms = now_ms.saturating_sub(turn_ms);
            if reply.is_none() && waited_ms >= GRACE_MS {
                tracing::warn!(target: "net.search", provider = provider.id(), duration_ms = waited_ms, "provider too slow, dropped");
                *reply = Some(Err(HttpError::Timeout.into()));
            }
        }
        replies
    }

    /// One engine, once: waits for its turn, fetches, parses and logs how it went.
    async fn ask(&self, provider: Provider, term: &str, turn_ms: u64) -> Reply {
        let started = self.clock.now_ms();
        if turn_ms > started {
            self.clock.sleep(turn_ms - started).await;
        }
        let answer = self.fetch(provider, term).await;
        let duration_ms = self.clock.now_ms().saturating_sub(started);
        match &answer {
            Ok(rows) if rows.is_empty() => {
                tracing::info!(target: "net.search", provider = provider.id(), results = 0, duration_ms, "search empty");
            }
            Ok(rows) => {
                tracing::info!(target: "net.search", provider = provider.id(), results = rows.len(), duration_ms, "search answered");
            }
            Err(ProviderError::Blocked(_)) => {}
            Err(error) => {
                let logged = failure_log_text(&error.to_string(), term);
                tracing::warn!(target: "net.search", provider = provider.id(), duration_ms, error = logged, "provider failed");
            }
        }
        answer
    }

    /// Reserves the engine's next slot and returns when it is, so overlapping searches queue a jittered gap apart.
    fn reserve_turn(&self, provider: Provider) -> u64 {
        let now = self.clock.now_ms();
        let mut next = locked(&self.pacing);
        let slot = next.get(&provider).copied().unwrap_or_default().max(now);
        let gap = PROVIDER_GAP_MS + self.clock.jitter_ms(PACING_JITTER_MS);
        next.insert(provider, slot + gap);
        slot
    }

    async fn fetch(&self, provider: Provider, term: &str) -> Reply {
        let response = self.http.send(build_request(provider, term)).await?;
        // Scraped links resolve against the address that answered, which a redirect may have moved.
        parse_response(
            provider,
            &response.final_url,
            response.status,
            &response.body,
        )
    }

    fn save_health(&self) {
        let Some(file) = &self.file else {
            return;
        };
        let _writing = locked(&file.writing);
        let table = self.health();
        if let Err(error) = table.save(&file.path, &file.version) {
            tracing::warn!(target: "net.search", error = error.to_string(), "search health not saved");
        }
    }

    /// A hit refreshes nothing. An entry older than the TTL counts as a miss and is dropped on the next write.
    fn read_cache(&self, key: &str) -> Option<Outcome> {
        let cache = self.cache.read().unwrap_or_else(PoisonError::into_inner);
        let entry = cache.iter().find(|entry| entry.key == key)?;
        (self.clock.now_ms().saturating_sub(entry.at_ms) <= CACHE_TTL_MS)
            .then(|| entry.outcome.clone())
    }

    /// Drops expired entries and any older copy of the key, then evicts the oldest entries past the limit.
    fn write_cache(&self, key: &str, outcome: &Outcome) {
        let at_ms = self.clock.now_ms();
        let mut cache = self.cache.write().unwrap_or_else(PoisonError::into_inner);
        cache.retain(|entry| entry.key != key && at_ms.saturating_sub(entry.at_ms) <= CACHE_TTL_MS);
        cache.push(CacheEntry {
            key: key.to_owned(),
            at_ms,
            outcome: outcome.clone(),
        });
        let excess = cache.len().saturating_sub(CACHE_LIMIT);
        cache.drain(..excess);
    }
}

/// Reciprocal Rank Fusion: each page scores `1 / (RRF_K + rank)` in every list that holds it, and the same page under
/// two links counts once, by `canonical_url`. Ties keep the order of rank, then of the lists.
pub fn fuse(lists: &[Vec<SearchResult>]) -> Vec<SearchResult> {
    let mut fused: Vec<(f64, SearchResult)> = Vec::new();
    let mut seen: HashMap<String, usize> = HashMap::new();
    let longest = lists.iter().map(Vec::len).max().unwrap_or(0);
    let mut place = 0.0;
    for rank in 0..longest {
        place += 1.0;
        for list in lists {
            let Some(row) = list.get(rank) else { continue };
            let score = 1.0 / (RRF_K + place);
            match seen.get(&canonical_url(&row.url)) {
                Some(&at) => {
                    let (total, kept) = &mut fused[at];
                    *total += score;
                    if kept.snippet.is_empty() {
                        kept.snippet.clone_from(&row.snippet);
                    }
                }
                None => {
                    seen.insert(canonical_url(&row.url), fused.len());
                    fused.push((score, row.clone()));
                }
            }
        }
    }
    fused.sort_by(|a, b| b.0.total_cmp(&a.0));
    fused
        .into_iter()
        .map(|(_, row)| row)
        .take(RESULT_LIMIT)
        .collect()
}

/// The error text a failed engine logs: the query cut out, then at most 120 UTF-16 units.
pub fn failure_log_text(message: &str, term: &str) -> String {
    draggy_js::utf16_prefix(&redact_query(message, term), 120)
}

/// Engine error text can echo the request URL, so the query is cut out before it is logged.
fn redact_query(message: &str, term: &str) -> String {
    let encoded = draggy_js::encode_uri_component(term);
    let plus = encoded.replace("%20", "+");
    let mut text = message.to_owned();
    // A form equal to an earlier one is cut once; a second pass would wrap the marker again.
    let mut seen: Vec<&str> = Vec::new();
    for form in [term, encoded.as_str(), plus.as_str()] {
        if form.is_empty() || seen.contains(&form) {
            continue;
        }
        seen.push(form);
        text = text.replace(form, "[query]");
    }
    text
}

#[cfg(test)]
mod tests;
