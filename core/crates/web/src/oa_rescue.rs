//! Open-access rescue for `read_url`: a paper whose publisher page is a paywall, an error or a challenge is looked for
//! on arXiv, Europe PMC and OpenAlex, all keyless. A page that is not academic costs no extra request.

use crate::page::{
    BlockKind, Fetched, OaRescue, PageCache, PageMeta, PageRead, PageSource, PdfReader,
    ReadOutcome, decode_body, decode_entities, fetch_following, host_for_log, percent_decode,
    read_page,
};
use crate::policy::UrlPolicy;
use crate::sources::{SourceKeys, normalise_doi};
use serde_json::Value;
use url::Url;

/// The least text a rescued copy must have to count as the article.
pub const MIN_RESCUED_CHARS: usize = 800;
/// A one-page read shorter than this may be an abstract page or a paywall.
const SHORT_PAGE_CHARS: usize = 1_500;
/// A title shorter than this is too vague to match a paper by.
const MIN_TITLE_CHARS: usize = 15;
const MIN_TITLE_WORDS: usize = 4;
/// Shared words a title search hit needs with the page title, as a share of all their words.
const TITLE_MATCH: f64 = 0.8;
/// OpenAlex copies tried per rescue, so a paper with many listed locations cannot fan out.
const OPENALEX_TRIES: usize = 2;
const OPENALEX_FIELDS: &str = "id,doi,display_name,open_access,best_oa_location,locations";
const EUROPE_PMC: &str = "https://www.ebi.ac.uk/europepmc/webservices/rest";
const TARGET: &str = "net.oa_rescue";

/// Publishers and indexes whose pages hold papers. A short page on one of these may be a paywall.
pub const ACADEMIC_HOSTS: &[&str] = &[
    "doi.org",
    "arxiv.org",
    "biorxiv.org",
    "medrxiv.org",
    "ncbi.nlm.nih.gov",
    "europepmc.org",
    "sciencedirect.com",
    "springer.com",
    "nature.com",
    "wiley.com",
    "tandfonline.com",
    "sagepub.com",
    "jstor.org",
    "ieee.org",
    "acm.org",
    "oup.com",
    "cambridge.org",
    "science.org",
    "pnas.org",
    "cell.com",
    "thelancet.com",
    "nejm.org",
    "jamanetwork.com",
    "bmj.com",
    "acs.org",
    "iop.org",
    "aps.org",
    "annualreviews.org",
    "karger.com",
    "degruyter.com",
    "emerald.com",
    "ssrn.com",
    "researchgate.net",
    "semanticscholar.org",
    "frontiersin.org",
    "mdpi.com",
    "plos.org",
    "elifesciences.org",
    "ahajournals.org",
];

/// Phrases a publisher shows in place of the article to a reader without access.
const PAYWALL_MARKERS: &[&str] = &[
    "access through your institution",
    "purchase this article",
    "buy this article",
    "buy article",
    "purchase pdf",
    "rent this article",
    "get access",
    "check access",
    "access options",
    "institutional access",
    "log in to access",
    "sign in to access",
    "subscribe to access",
    "subscription required",
    "you do not have access",
    "this content is only available",
    "full text access",
];

/// The identifiers a paper can be found by. Any of them may be missing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PaperIds {
    pub arxiv_id: Option<String>,
    pub doi: Option<String>,
    pub pmcid: Option<String>,
    pub pmid: Option<String>,
    pub title: Option<String>,
}

impl PaperIds {
    fn any(&self) -> bool {
        self.arxiv_id.is_some() || self.doi.is_some() || self.pmcid.is_some() || self.pmid.is_some()
    }
}

fn host_of(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()?
        .host_str()
        .map(|host| host.trim_start_matches("www.").to_ascii_lowercase())
}

fn on_host(host: &str, site: &str) -> bool {
    host == site || host.ends_with(&format!(".{site}"))
}

pub fn is_academic_host(url: &str) -> bool {
    host_of(url).is_some_and(|host| ACADEMIC_HOSTS.iter().any(|site| on_host(&host, site)))
}

pub fn looks_like_paywall(text: &str) -> bool {
    let lower = text.to_lowercase();
    PAYWALL_MARKERS.iter().any(|marker| lower.contains(marker))
}

/// `2401.01234`, `2401.01234v2` or the old `hep-th/9901001`.
fn arxiv_shape(id: &str) -> bool {
    let (stem, _) = id.split_once('v').map_or((id, ""), |(stem, version)| {
        if version.bytes().all(|byte| byte.is_ascii_digit()) && !version.is_empty() {
            (stem, version)
        } else {
            (id, "")
        }
    });
    if let Some((year_month, number)) = stem.split_once('.') {
        return year_month.len() == 4
            && year_month.bytes().all(|byte| byte.is_ascii_digit())
            && (4..=5).contains(&number.len())
            && number.bytes().all(|byte| byte.is_ascii_digit());
    }
    stem.split_once('/').is_some_and(|(archive, number)| {
        !archive.is_empty()
            && archive
                .bytes()
                .all(|byte| byte.is_ascii_alphabetic() || matches!(byte, b'-' | b'.'))
            && number.len() == 7
            && number.bytes().all(|byte| byte.is_ascii_digit())
    })
}

fn clean_arxiv(id: &str) -> Option<String> {
    let id = id.trim().trim_end_matches('/');
    let id = id
        .strip_suffix(".pdf")
        .unwrap_or(id)
        .trim_start_matches("arXiv:");
    arxiv_shape(id).then(|| id.to_owned())
}

fn arxiv_from_doi(doi: &str) -> Option<String> {
    clean_arxiv(doi.strip_prefix("10.48550/arxiv.")?)
}

/// Path segments that follow a DOI in publisher links and are not part of it.
const DOI_SUFFIXES: [&str; 8] = [
    "full",
    "abstract",
    "pdf",
    "epdf",
    "fulltext",
    "html",
    "references",
    "figures",
];

fn doi_in_path(path: &str) -> Option<String> {
    let decoded = percent_decode(path);
    let start = decoded.find("/10.")? + 1;
    let kept: Vec<&str> = decoded[start..]
        .split('/')
        .take_while(|segment| !DOI_SUFFIXES.contains(&segment.to_ascii_lowercase().as_str()))
        .collect();
    let doi = normalise_doi(&kept.join("/"));
    (!doi.is_empty()).then_some(doi)
}

fn pmcid_in(segments: &[&str]) -> Option<String> {
    segments.iter().find_map(|segment| {
        let upper = segment.to_ascii_uppercase();
        let digits = upper.strip_prefix("PMC")?;
        (!digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())).then_some(upper)
    })
}

fn numeric(text: &str) -> Option<String> {
    let text = text.trim();
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| text.to_owned())
}

/// The paper identifiers in a URL and, for a page that was read, in its citation tags.
pub fn extract_ids(url: &str, page: Option<&PageRead>) -> PaperIds {
    let mut ids = PaperIds::default();
    if let Ok(parsed) = Url::parse(url) {
        let host = parsed
            .host_str()
            .unwrap_or("")
            .trim_start_matches("www.")
            .to_ascii_lowercase();
        let segments: Vec<&str> = parsed
            .path()
            .split('/')
            .filter(|segment| !segment.is_empty())
            .collect();
        if on_host(&host, "arxiv.org")
            && let [kind, rest @ ..] = segments.as_slice()
            && matches!(*kind, "abs" | "pdf" | "html")
        {
            ids.arxiv_id = clean_arxiv(&rest.join("/"));
        }
        ids.doi = if on_host(&host, "doi.org") {
            Some(normalise_doi(&percent_decode(
                parsed.path().trim_start_matches('/'),
            )))
            .filter(|doi| !doi.is_empty())
        } else {
            doi_in_path(parsed.path()).or_else(|| {
                parsed
                    .query_pairs()
                    .find(|(key, _)| key == "doi")
                    .map(|(_, value)| normalise_doi(&value))
                    .filter(|doi| !doi.is_empty())
            })
        };
        ids.pmcid = pmcid_in(&segments);
        ids.pmid = match (host.as_str(), segments.as_slice()) {
            ("pubmed.ncbi.nlm.nih.gov", [id, ..]) => numeric(id),
            ("ncbi.nlm.nih.gov", ["pubmed", id, ..]) => numeric(id),
            ("europepmc.org", ["article" | "abstract", "MED", id, ..]) => numeric(id),
            _ => None,
        };
    }
    if let Some(page) = page {
        let meta = &page.meta;
        ids.doi = ids.doi.or_else(|| meta.doi.clone());
        ids.arxiv_id = ids
            .arxiv_id
            .or_else(|| meta.arxiv_id.as_deref().and_then(clean_arxiv));
        ids.pmid = ids.pmid.or_else(|| meta.pmid.as_deref().and_then(numeric));
        ids.title = Some(page.title.trim().to_owned()).filter(|title| !title.is_empty());
    }
    if ids.arxiv_id.is_none() {
        ids.arxiv_id = ids.doi.as_deref().and_then(arxiv_from_doi);
    }
    ids
}

/// What a rescue starts from: the ids to look for and the characters the first read gave, which a copy must beat.
fn rescue_plan(url: &str, outcome: &ReadOutcome) -> Option<(PaperIds, usize)> {
    match outcome {
        ReadOutcome::Blocked(blocked) => match blocked.kind {
            // A refused address stays refused: a copy elsewhere must not become a way around the policy.
            BlockKind::Refused => None,
            BlockKind::Unreachable | BlockKind::HumanVerification => {
                let ids = extract_ids(url, None);
                (ids.any() || is_academic_host(url)).then_some((ids, 0))
            }
        },
        ReadOutcome::Page(page) => {
            if page.rescue.is_some() || page.page_count != 1 {
                return None;
            }
            let chars = page.text.chars().count();
            if chars >= SHORT_PAGE_CHARS {
                return None;
            }
            let ids = extract_ids(url, Some(page));
            let paywall = looks_like_paywall(&page.text);
            let by_id = ids.any() && (chars < MIN_RESCUED_CHARS || paywall);
            let by_host =
                is_academic_host(url) && paywall && page.title.chars().count() >= MIN_TITLE_CHARS;
            (by_id || by_host).then_some((ids, chars))
        }
    }
}

/// Reads a page like [`read_page`]; a paper's first page that is a paywall, an error or a challenge is replaced by an
/// open-access copy, cached under `url`. Only `keys.openalex` is read, and sent only when set.
pub async fn read_page_with_rescue<S: PageSource>(
    cache: &mut PageCache,
    source: &S,
    keys: &SourceKeys,
    url: &str,
    requested_page: Option<u64>,
    now_ms: u64,
    read_pdf: PdfReader<'_>,
) -> ReadOutcome {
    let primary = read_page(cache, source, url, requested_page, now_ms, read_pdf).await;
    if requested_page.filter(|page| *page > 0).unwrap_or(1) != 1 {
        return primary;
    }
    let Some((ids, primary_chars)) = rescue_plan(url, &primary) else {
        return primary;
    };
    let mut attempt = Attempt {
        cache,
        source,
        keys,
        original: url,
        now_ms,
        read_pdf,
        primary_chars,
        doi: ids.doi.clone(),
    };
    match attempt.run(&ids).await {
        Some(page) => {
            if let Some(rescue) = &page.rescue {
                tracing::info!(target: TARGET, host = %host_for_log(url), provider = rescue.provider, "rescued");
            }
            ReadOutcome::Page(page)
        }
        None => {
            tracing::info!(target: TARGET, host = %host_for_log(url), "no open-access copy");
            primary
        }
    }
}

struct Attempt<'a, S> {
    cache: &'a mut PageCache,
    source: &'a S,
    keys: &'a SourceKeys,
    original: &'a str,
    now_ms: u64,
    read_pdf: PdfReader<'a>,
    primary_chars: usize,
    doi: Option<String>,
}

impl<S: PageSource> Attempt<'_, S> {
    async fn run(&mut self, ids: &PaperIds) -> Option<PageRead> {
        if let Some(id) = &ids.arxiv_id
            && let Some(page) = self.arxiv(id).await
        {
            return Some(page);
        }
        if (ids.pmcid.is_some() || ids.pmid.is_some() || ids.doi.is_some())
            && let Some(page) = self.europe_pmc(ids).await
        {
            return Some(page);
        }
        self.openalex(ids).await
    }

    fn rescue(&self, provider: &'static str, rescued_url: &str) -> OaRescue {
        OaRescue {
            provider,
            original_url: self.original.to_owned(),
            rescued_url: rescued_url.to_owned(),
            doi: self.doi.clone(),
        }
    }

    fn acceptable(&self, text: &str) -> bool {
        let chars = text.chars().count();
        chars >= MIN_RESCUED_CHARS && chars > self.primary_chars && !looks_like_paywall(text)
    }

    /// Reads one candidate copy and keeps it under the original address when it holds the article.
    async fn try_candidate(&mut self, candidate: &str, provider: &'static str) -> Option<PageRead> {
        if same_address(candidate, self.original)
            || !UrlPolicy::new().is_fetchable_url(candidate, false)
        {
            return None;
        }
        let read = read_page(
            self.cache,
            self.source,
            candidate,
            Some(1),
            self.now_ms,
            self.read_pdf,
        )
        .await;
        let ReadOutcome::Page(page) = read else {
            return None;
        };
        if !self.acceptable(&page.text) {
            return None;
        }
        let rescue = self.rescue(provider, candidate);
        self.cache
            .rescue_as(candidate, self.original, rescue, self.now_ms)
    }

    /// A paper API's answer, through the same policy-checked fetch as pages. Anything but a 2xx is no answer.
    async fn api(&self, url: &str) -> Option<String> {
        if !UrlPolicy::new().is_fetchable_url(url, false) {
            return None;
        }
        match fetch_following(self.source, url).await {
            Fetched::Page(raw) if (200..300).contains(&raw.status) => {
                Some(decode_body(&raw.bytes, &raw.content_type))
            }
            _ => None,
        }
    }

    async fn api_json(&self, url: &str) -> Option<Value> {
        serde_json::from_str(&self.api(url).await?).ok()
    }

    async fn arxiv(&mut self, id: &str) -> Option<PageRead> {
        for candidate in [
            format!("https://arxiv.org/html/{id}"),
            format!("https://arxiv.org/pdf/{id}.pdf"),
        ] {
            if let Some(page) = self.try_candidate(&candidate, "arxiv").await {
                return Some(page);
            }
        }
        None
    }

    async fn europe_pmc(&mut self, ids: &PaperIds) -> Option<PageRead> {
        let query = match (&ids.pmcid, &ids.pmid, &ids.doi) {
            (Some(pmcid), _, _) => format!("PMCID:{pmcid}"),
            (None, Some(pmid), _) => format!("EXT_ID:{pmid} AND SRC:MED"),
            (None, None, Some(doi)) => format!("DOI:\"{doi}\""),
            (None, None, None) => return None,
        };
        let search = format!(
            "{EUROPE_PMC}/search?query={}&format=json&resultType=core&pageSize=1",
            draggy_js::encode_uri_component(&query)
        );
        let found = self.api_json(&search).await;
        let hit = found
            .as_ref()
            .and_then(|body| body.pointer("/resultList/result/0"));
        let pmcid = ids.pmcid.clone().or_else(|| {
            hit.and_then(|hit| hit.get("pmcid"))
                .and_then(Value::as_str)
                .and_then(|id| pmcid_in(&[id]))
        });
        if let Some(pmcid) = pmcid
            && let Some(xml) = self.api(&format!("{EUROPE_PMC}/{pmcid}/fullTextXML")).await
            && let Some((markdown, title)) = jats_markdown(&xml)
            && self.acceptable(&markdown)
        {
            let rescued_url = format!("https://europepmc.org/article/PMC/{pmcid}");
            let meta = PageMeta {
                title,
                site: Some("Europe PMC".to_owned()),
                doi: self.doi.clone(),
                ..PageMeta::default()
            };
            let rescue = self.rescue("europepmc", &rescued_url);
            return Some(self.cache.put_rescued_text(
                self.original,
                &markdown,
                meta,
                rescue,
                self.now_ms,
            ));
        }
        let open = hit
            .and_then(|hit| hit.pointer("/fullTextUrlList/fullTextUrl"))
            .and_then(Value::as_array)?
            .iter()
            .find(|entry| entry.get("availabilityCode").and_then(Value::as_str) == Some("OA"))
            .and_then(|entry| entry.get("url"))
            .and_then(Value::as_str)?
            .to_owned();
        self.try_candidate(&open, "europepmc").await
    }

    async fn openalex(&mut self, ids: &PaperIds) -> Option<PageRead> {
        let key = if self.keys.openalex.is_empty() {
            String::new()
        } else {
            format!(
                "&api_key={}",
                draggy_js::encode_uri_component(&self.keys.openalex)
            )
        };
        let work = if let Some(doi) = &ids.doi {
            let path = draggy_js::encode_uri_component(doi).replace("%2F", "/");
            self.api_json(&format!(
                "https://api.openalex.org/works/https://doi.org/{path}?select={OPENALEX_FIELDS}{key}"
            ))
            .await?
        } else {
            let title = ids
                .title
                .as_deref()
                .filter(|title| title.chars().count() >= MIN_TITLE_CHARS)?;
            let query_words = words(title);
            if query_words.len() < MIN_TITLE_WORDS {
                return None;
            }
            let found = self
                .api_json(&format!(
                    "https://api.openalex.org/works?filter=title.search:{}&per-page=5&select={OPENALEX_FIELDS}{key}",
                    draggy_js::encode_uri_component(&query_words.join(" "))
                ))
                .await?;
            let matches: Vec<&Value> = found
                .get("results")?
                .as_array()?
                .iter()
                .filter(|work| {
                    work.get("display_name")
                        .and_then(Value::as_str)
                        .is_some_and(|name| title_match(name, title) >= TITLE_MATCH)
                })
                .collect();
            // Refuse ambiguous titles where more than one work matches closely, so a generic heading cannot pull an unrelated paper.
            if matches.len() != 1 {
                return None;
            }
            matches[0].clone()
        };
        let candidates = oa_candidates(&work, self.original);
        for candidate in candidates.iter().take(OPENALEX_TRIES) {
            if let Some(page) = self.try_candidate(candidate, "openalex").await {
                return Some(page);
            }
        }
        None
    }
}

/// An address without scheme, `www.`, fragment or trailing slash, so two spellings of one page compare equal.
fn address_key(url: &str) -> String {
    match Url::parse(url) {
        Ok(mut parsed) => {
            parsed.set_fragment(None);
            let host = parsed
                .host_str()
                .unwrap_or("")
                .trim_start_matches("www.")
                .to_ascii_lowercase();
            let query = parsed
                .query()
                .map(|query| format!("?{query}"))
                .unwrap_or_default();
            format!("{host}{}{query}", parsed.path().trim_end_matches('/'))
        }
        Err(_) => url.trim().trim_end_matches('/').to_owned(),
    }
}

fn same_address(first: &str, second: &str) -> bool {
    address_key(first) == address_key(second)
}

/// The open-access copies an OpenAlex work lists, best first, with arXiv abstract pages turned into the full text.
pub fn oa_candidates(work: &Value, original: &str) -> Vec<String> {
    let text = |value: Option<&Value>| value.and_then(Value::as_str).map(str::to_owned);
    let best = work.get("best_oa_location");
    let is_oa = |location: Option<&Value>| {
        location
            .and_then(|location| location.get("is_oa"))
            .and_then(Value::as_bool)
            == Some(true)
    };
    let mut listed = vec![
        text(best.and_then(|best| best.get("pdf_url"))),
        text(work.pointer("/open_access/oa_url")),
    ];
    if is_oa(best) {
        listed.push(text(best.and_then(|best| best.get("landing_page_url"))));
    }
    for location in work
        .get("locations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if is_oa(Some(location)) {
            listed.push(text(location.get("pdf_url")));
        }
    }
    let mut candidates: Vec<String> = Vec::new();
    for url in listed.into_iter().flatten() {
        let arxiv = Url::parse(&url).ok().and_then(|parsed| {
            let host = parsed.host_str()?.trim_start_matches("www.").to_owned();
            let id = parsed.path().strip_prefix("/abs/")?;
            (host == "arxiv.org").then(|| clean_arxiv(id)).flatten()
        });
        let expanded = match arxiv {
            Some(id) => vec![
                format!("https://arxiv.org/html/{id}"),
                format!("https://arxiv.org/pdf/{id}.pdf"),
            ],
            None => vec![url],
        };
        for candidate in expanded {
            if !same_address(&candidate, original)
                && !candidates
                    .iter()
                    .any(|known| same_address(known, &candidate))
            {
                candidates.push(candidate);
            }
        }
    }
    candidates
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|character: char| !character.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_owned)
        .collect()
}

/// The Jaccard share of words two titles have in common.
pub fn title_match(first: &str, second: &str) -> f64 {
    let first: std::collections::BTreeSet<String> = words(first).into_iter().collect();
    let second: std::collections::BTreeSet<String> = words(second).into_iter().collect();
    let union = first.union(&second).count();
    if union == 0 {
        return 0.0;
    }
    first.intersection(&second).count() as f64 / union as f64
}

/// Elements of a JATS article whose text is not the article's prose.
const JATS_DROPPED: [&str; 3] = ["ref-list", "fig", "table-wrap"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Capture {
    Title,
    Heading(usize),
    Paragraph,
}

struct Jats {
    stack: Vec<String>,
    /// The depth of the stack at which a dropped element opened.
    dropped_at: Option<usize>,
    capture: Option<(usize, Capture, String)>,
    title: Option<String>,
    blocks: Vec<String>,
    paragraphs: usize,
    abstract_seen: bool,
}

impl Jats {
    fn open(&mut self, name: &str, self_closing: bool) {
        if self.dropped_at.is_some() {
            if !self_closing {
                self.stack.push(name.to_owned());
            }
            return;
        }
        let second_abstract = name == "abstract" && self.abstract_seen;
        if JATS_DROPPED.contains(&name) || second_abstract {
            if !self_closing {
                self.stack.push(name.to_owned());
                self.dropped_at = Some(self.stack.len());
            }
            return;
        }
        if self_closing {
            if let Some((_, _, buffer)) = &mut self.capture {
                buffer.push(' ');
            }
            return;
        }
        let under_sec = self.stack.last().is_some_and(|parent| parent == "sec");
        self.stack.push(name.to_owned());
        if self.capture.is_some() {
            return;
        }
        let kind = match name {
            "article-title" if self.title.is_none() => Some(Capture::Title),
            "title" if under_sec => {
                let depth = self.stack.iter().filter(|entry| *entry == "sec").count();
                Some(Capture::Heading((depth + 1).clamp(2, 6)))
            }
            "p" => Some(Capture::Paragraph),
            "abstract" => {
                self.abstract_seen = true;
                self.blocks.push("## Abstract".to_owned());
                None
            }
            _ => None,
        };
        if let Some(kind) = kind {
            self.capture = Some((self.stack.len(), kind, String::new()));
        }
    }

    fn close(&mut self, name: &str) {
        let Some(at) = self.stack.iter().rposition(|entry| entry == name) else {
            return;
        };
        self.stack.truncate(at);
        if self
            .dropped_at
            .is_some_and(|depth| self.stack.len() < depth)
        {
            self.dropped_at = None;
        }
        if self
            .capture
            .as_ref()
            .is_some_and(|(depth, _, _)| self.stack.len() < *depth)
            && let Some((_, kind, buffer)) = self.capture.take()
        {
            let text = buffer.split_whitespace().collect::<Vec<_>>().join(" ");
            if text.is_empty() {
                return;
            }
            match kind {
                Capture::Title => self.title = Some(text),
                Capture::Heading(level) => {
                    self.blocks.push(format!("{} {text}", "#".repeat(level)))
                }
                Capture::Paragraph => {
                    self.paragraphs += 1;
                    self.blocks.push(text);
                }
            }
        }
    }

    fn text(&mut self, text: &str) {
        if self.dropped_at.is_none()
            && let Some((_, _, buffer)) = &mut self.capture
        {
            buffer.push_str(&decode_entities(text));
        }
    }
}

/// A JATS article (Europe PMC's `fullTextXML`) as Markdown: title, abstract, section headings and paragraphs, with
/// references, figures and tables left out. Returns the Markdown and the title, or `None` when it has no prose.
pub fn jats_markdown(xml: &str) -> Option<(String, Option<String>)> {
    let mut jats = Jats {
        stack: Vec::new(),
        dropped_at: None,
        capture: None,
        title: None,
        blocks: Vec::new(),
        paragraphs: 0,
        abstract_seen: false,
    };
    let mut at = 0;
    while at < xml.len() {
        let Some(open) = xml[at..].find('<').map(|found| at + found) else {
            jats.text(&xml[at..]);
            break;
        };
        jats.text(&xml[at..open]);
        let rest = &xml[open..];
        if let Some(body) = rest.strip_prefix("<![CDATA[") {
            let end = body.find("]]>").unwrap_or(body.len());
            jats.text(&body[..end]);
            at = open + "<![CDATA[".len() + (end + 3).min(body.len());
            continue;
        }
        if rest.starts_with("<!--") {
            at = rest.find("-->").map_or(xml.len(), |end| open + end + 3);
            continue;
        }
        let Some(close) = rest.find('>').map(|found| open + found) else {
            break;
        };
        let inner = &xml[open + 1..close];
        at = close + 1;
        if inner.starts_with(['!', '?']) {
            continue;
        }
        if let Some(name) = inner.strip_prefix('/') {
            jats.close(name.trim());
            continue;
        }
        let self_closing = inner.ends_with('/');
        let name = inner
            .trim_end_matches('/')
            .split(|character: char| character.is_whitespace())
            .next()
            .unwrap_or("");
        if !name.is_empty() {
            jats.open(name, self_closing);
        }
    }
    if jats.paragraphs == 0 {
        return None;
    }
    let mut parts = Vec::with_capacity(jats.blocks.len() + 1);
    if let Some(title) = &jats.title {
        parts.push(format!("# {title}"));
    }
    parts.extend(jats.blocks);
    Some((parts.join("\n\n"), jats.title))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_come_from_publisher_links() {
        let ids = extract_ids("https://arxiv.org/abs/2401.01234v2", None);
        assert_eq!(ids.arxiv_id.as_deref(), Some("2401.01234v2"));
        let ids = extract_ids("https://arxiv.org/abs/hep-th/9901001", None);
        assert_eq!(ids.arxiv_id.as_deref(), Some("hep-th/9901001"));
        let ids = extract_ids("https://doi.org/10.1038/S41586-020-2649-2", None);
        assert_eq!(ids.doi.as_deref(), Some("10.1038/s41586-020-2649-2"));
        let ids = extract_ids(
            "https://onlinelibrary.wiley.com/doi/full/10.1002/anie.202012345",
            None,
        );
        assert_eq!(ids.doi.as_deref(), Some("10.1002/anie.202012345"));
        let ids = extract_ids(
            "https://academic.oup.com/nar/article/10.1093/nar/gkab123/pdf",
            None,
        );
        assert_eq!(ids.doi.as_deref(), Some("10.1093/nar/gkab123"));
        let ids = extract_ids(
            "https://www.ncbi.nlm.nih.gov/pmc/articles/PMC1234567/",
            None,
        );
        assert_eq!(ids.pmcid.as_deref(), Some("PMC1234567"));
        let ids = extract_ids("https://pubmed.ncbi.nlm.nih.gov/31234567/", None);
        assert_eq!(ids.pmid.as_deref(), Some("31234567"));
        let ids = extract_ids("https://doi.org/10.48550/arXiv.2312.00001", None);
        assert_eq!(ids.arxiv_id.as_deref(), Some("2312.00001"));
        assert!(!extract_ids("https://example.com/blog/post", None).any());
    }

    #[test]
    fn academic_hosts_and_paywalls() {
        assert!(is_academic_host(
            "https://www.sciencedirect.com/science/article/pii/S1"
        ));
        assert!(is_academic_host("https://link.springer.com/article/x"));
        assert!(!is_academic_host("https://springer.com.example.org/"));
        assert!(!is_academic_host("https://example.com/"));
        assert!(looks_like_paywall(
            "Access through your institution to read more"
        ));
        assert!(!looks_like_paywall("The article text."));
    }

    #[test]
    fn openalex_candidates_are_deduplicated_and_skip_the_original() {
        let work = serde_json::json!({
            "best_oa_location": { "is_oa": true, "pdf_url": "https://repo.example.org/paper.pdf", "landing_page_url": "https://publisher.example.com/paper" },
            "open_access": { "oa_url": "https://repo.example.org/paper.pdf" },
            "locations": [
                { "is_oa": true, "pdf_url": null, "landing_page_url": "https://arxiv.org/abs/2401.01234" },
                { "is_oa": false, "pdf_url": "https://closed.example.com/p.pdf" },
                { "is_oa": true, "pdf_url": "https://arxiv.org/abs/2401.01234" }
            ]
        });
        assert_eq!(
            oa_candidates(&work, "https://publisher.example.com/paper/"),
            [
                "https://repo.example.org/paper.pdf",
                "https://arxiv.org/html/2401.01234",
                "https://arxiv.org/pdf/2401.01234.pdf",
            ]
        );
    }

    #[test]
    fn titles_match_by_shared_words() {
        assert!(
            title_match("Attention Is All You Need", "attention is all you need.") >= TITLE_MATCH
        );
        assert!(
            title_match("Attention Is All You Need", "Attention in vision models") < TITLE_MATCH
        );
    }

    #[test]
    fn jats_keeps_prose_and_drops_references_figures_and_tables() {
        let xml = r#"<?xml version="1.0"?><!DOCTYPE article><article><front><article-meta><title-group><article-title>Sky &amp; light</article-title></title-group><abstract><p>Short <italic>summary</italic>.</p></abstract><abstract abstract-type="graphical"><p>Graphic</p></abstract></article-meta></front><body><sec><title>Introduction</title><p>Rayleigh<xref ref-type="bibr" rid="b1"/> scattering.</p><fig><caption><p>Figure text</p></caption></fig><sec><title>Detail</title><p><![CDATA[Deeper]]> text.</p></sec><table-wrap><table><tr><td>cell</td></tr></table></table-wrap></sec></body><back><ref-list><ref><article-title>Cited</article-title></ref></ref-list></back></article>"#;
        let (markdown, title) = jats_markdown(xml).expect("prose");
        assert_eq!(title.as_deref(), Some("Sky & light"));
        assert_eq!(
            markdown,
            "# Sky & light\n\n## Abstract\n\nShort summary.\n\n## Introduction\n\nRayleigh scattering.\n\n### Detail\n\nDeeper text."
        );
        assert!(jats_markdown("<article><front/></article>").is_none());
    }
}
