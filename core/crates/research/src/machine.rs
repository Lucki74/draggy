//! The research run as pure state: the stop rule, coverage, the note checks and the prompt they feed,
//! ported from `run.ts` and `runView.ts`. Nothing here reads a clock, a page or a database.

use serde_json::Value;

use crate::citations::{
    CitationVerdict, DEFAULT_NEAR_THRESHOLD, is_duplicate_note, judge_citation,
};
use crate::normalize::{canonical_url, clip_ellipsis, host_of, normalise_query, topic_of};
use crate::types::{
    Budget, Contradiction, NoteConfidence, QueryEntry, ResearchNote, ResearchPlan, ResearchRun,
    ResearchRunView, ResearchSource, ResolvedCitation, RunStatus, RunViewNote, RunViewQuestion,
    RunViewSource, SourceKind, SourceStatus, StopReason, SubQuestionCoverage,
};

/// The share of the budget after which the model is told to start writing.
pub const WRAP_AT: f64 = 0.8;
/// Searches in a row that add no note before the run stops looking.
pub const DRY_SEARCHES: u32 = 3;
/// The share of the budget before which a dry streak only nudges.
pub const DRY_AFTER: f64 = 0.5;
/// Times a model that answers mid-run is sent back to gather, so one that will not still gets to write.
pub const MAX_GATHER_NUDGES: u32 = 3;
/// Times a finish is held for empty sub-questions.
pub const MAX_FINISH_HOLDS: u32 = 3;

/// The moves a run may make. Every live stage may be cancelled; nothing leaves a settled one.
pub fn can_transition(from: RunStatus, to: RunStatus) -> bool {
    use RunStatus::{Cancelled, Done, Gathering, Planning, Verifying, Writing};
    matches!(
        (from, to),
        (Planning, Gathering)
            | (Gathering, Verifying)
            | (Verifying, Writing)
            | (Writing, Done)
            | (Planning | Gathering | Verifying | Writing, Cancelled)
    )
}

/// A run waiting for its plan to be approved. Gathering starts, and the clock with it, at approval.
pub fn create_run(
    id: &str,
    plan: ResearchPlan,
    now: i64,
    workspace_id: Option<String>,
    chat_id: Option<String>,
) -> ResearchRun {
    ResearchRun {
        id: id.to_owned(),
        workspace_id,
        chat_id,
        plan,
        status: RunStatus::Planning,
        started_at: now,
        ended_at: None,
        open_ms: 0,
        tool_calls: 0,
        sources: Vec::new(),
        notes: Vec::new(),
        queries: Vec::new(),
        contacted_hosts: Vec::new(),
        dry_streak: 0,
        notes_at_last_search: 0,
        reads_at_last_search: 0,
        stop_reason: None,
        contradictions: Vec::new(),
        gather_nudges: 0,
        finish_refused: false,
        finish_held: 0,
        last_seq: 0,
        report_ref: None,
    }
}

pub fn record_host(run: &mut ResearchRun, url: &str) {
    if let Some(host) = host_of(url)
        && !run.contacted_hosts.contains(&host)
    {
        run.contacted_hosts.push(host);
    }
}

/// What is known about a page when it is opened or settled.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SourceInput {
    pub url: String,
    pub title: Option<String>,
    pub site: Option<String>,
    pub published: Option<String>,
    pub author: Option<String>,
    pub kind: Option<SourceKind>,
    pub status: Option<SourceStatus>,
    pub fetched_at: Option<i64>,
    pub snapshot_hash: Option<String>,
    pub oa_provider: Option<String>,
    pub rescued_url: Option<String>,
}

/// Only a page that was read gets a citable id, so a blocked or failed read leaves no gap in s1, s2, s3.
fn next_read_id(run: &ResearchRun) -> String {
    let read = run
        .sources
        .iter()
        .filter(|source| source.id.starts_with('s'))
        .count();
    format!("s{}", read + 1)
}

fn non_empty(value: Option<&String>) -> Option<&String> {
    value.filter(|text| !text.is_empty())
}

/// Adds a page or updates the one at the same canonical URL. A page that becomes read moves from `pN` to `sM`.
pub fn add_source(run: &mut ResearchRun, input: SourceInput) -> ResearchSource {
    let key = canonical_url(&input.url);
    if let Some(index) = run
        .sources
        .iter()
        .position(|source| source.canonical_url == key)
    {
        let read_id = next_read_id(run);
        let existing = &mut run.sources[index];
        if let Some(status) = input.status {
            existing.status = status;
        }
        if existing.status == SourceStatus::Read && !existing.id.starts_with('s') {
            existing.id = read_id;
        }
        if let Some(title) = non_empty(input.title.as_ref())
            && (existing.title.is_empty() || existing.title == existing.url)
        {
            title.trim().clone_into(&mut existing.title);
        }
        if let Some(site) = non_empty(input.site.as_ref())
            && existing.site.is_none()
        {
            existing.site = Some(site.clone());
        }
        if let Some(published) = non_empty(input.published.as_ref())
            && existing.published.is_none()
        {
            existing.published = Some(published.clone());
        }
        if let Some(author) = non_empty(input.author.as_ref())
            && existing.author.is_none()
        {
            existing.author = Some(author.clone());
        }
        if input.fetched_at.is_some() {
            existing.fetched_at = input.fetched_at;
        }
        if input.snapshot_hash.is_some() {
            existing.snapshot_hash = input.snapshot_hash;
        }
        if input.oa_provider.is_some() {
            existing.oa_provider = input.oa_provider;
            existing.rescued_url = input.rescued_url;
        }
        return existing.clone();
    }
    let status = input.status.unwrap_or(SourceStatus::Reading);
    let title = non_empty(input.title.as_ref())
        .map(|title| title.trim().to_owned())
        .filter(|title| !title.is_empty())
        .unwrap_or_else(|| input.url.clone());
    let source = ResearchSource {
        id: if status == SourceStatus::Read {
            next_read_id(run)
        } else {
            format!("p{}", run.sources.len() + 1)
        },
        url: input.url,
        canonical_url: key,
        title,
        site: non_empty(input.site.as_ref()).cloned(),
        author: non_empty(input.author.as_ref()).cloned(),
        published: non_empty(input.published.as_ref()).cloned(),
        kind: input.kind.unwrap_or_default(),
        status,
        fetched_at: input.fetched_at,
        snapshot_hash: input.snapshot_hash,
        oa_provider: input.oa_provider,
        rescued_url: input.rescued_url,
    };
    run.sources.push(source.clone());
    source
}

/// A source by id, or by any URL that reaches the same page.
pub fn find_source<'a>(run: &'a ResearchRun, reference: &str) -> Option<&'a ResearchSource> {
    let trimmed = reference.trim();
    run.sources
        .iter()
        .find(|source| source.id == trimmed)
        .or_else(|| {
            let key = canonical_url(trimmed);
            run.sources
                .iter()
                .find(|source| source.canonical_url == key)
        })
}

fn opened(run: &ResearchRun) -> usize {
    run.sources
        .iter()
        .filter(|source| !matches!(source.status, SourceStatus::Reading | SourceStatus::Skipped))
        .count()
}

/// Moves the dry streak: pages opened since the last search with no new note count as dry; no pages leaves it.
pub fn log_search(
    run: &mut ResearchRun,
    query: &str,
    kind: SourceKind,
    urls: Vec<String>,
) -> QueryEntry {
    if run.notes.len() > run.notes_at_last_search {
        run.dry_streak = 0;
    } else if opened(run) > run.reads_at_last_search {
        run.dry_streak += 1;
    }
    run.notes_at_last_search = run.notes.len();
    run.reads_at_last_search = opened(run);
    let entry = QueryEntry {
        query: query.trim().to_owned(),
        key: normalise_query(query),
        kind,
        urls,
    };
    run.queries.push(entry.clone());
    entry
}

/// A repeat returns the earlier entry, so the tool can answer it without spending a search.
pub fn find_repeat<'a>(
    run: &'a ResearchRun,
    query: &str,
    kind: SourceKind,
) -> Option<&'a QueryEntry> {
    let key = normalise_query(query);
    if key.is_empty() {
        return None;
    }
    run.queries
        .iter()
        .find(|entry| entry.key == key && entry.kind == kind)
}

/// An `add_note` call as the model sent it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteInput {
    pub sub_question: Option<String>,
    pub claim: String,
    pub quote: String,
    pub source: String,
    pub confidence: Option<String>,
    pub supersedes: Option<String>,
}

fn arg_text(args: &Value, name: &str) -> Option<String> {
    match args.get(name)? {
        Value::Null => None,
        Value::String(text) => Some(text.clone()),
        other => Some(other.to_string()),
    }
}

impl NoteInput {
    /// Reads the `add_note` tool arguments, taking numbers and strings alike as JavaScript's `String()` does.
    pub fn from_args(args: &Value) -> NoteInput {
        NoteInput {
            sub_question: arg_text(args, "sub_question"),
            claim: arg_text(args, "claim").unwrap_or_default(),
            quote: arg_text(args, "quote").unwrap_or_default(),
            source: arg_text(args, "source_id").unwrap_or_default(),
            confidence: arg_text(args, "confidence"),
            supersedes: arg_text(args, "supersedes").filter(|id| !id.trim().is_empty()),
        }
    }
}

/// Why a note was not kept. Each message tells the model how to fix the call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AddNoteRejection {
    NotGathering,
    NoClaim,
    NoQuote,
    UnknownSource,
    SourceNotRead(String),
    UnknownSupersedes(String),
    Duplicate(String),
    QuoteNotFound { source_id: String, near: bool },
}

impl AddNoteRejection {
    pub fn message(&self) -> String {
        match self {
            Self::NotGathering => {
                "Gathering is over, so no more notes are kept. Write the report from the notes you have.".into()
            }
            Self::NoClaim => "The note had no claim. Write what you learned in one sentence.".into(),
            Self::NoQuote => {
                "The note had no quote. Copy the exact sentence from the page that supports it.".into()
            }
            Self::UnknownSource => {
                "That source is not one you have read. Use the source id read_url gave, such as s1."
                    .into()
            }
            Self::SourceNotRead(id) => {
                format!("Source {id} was not read successfully, so it cannot support a note.")
            }
            Self::UnknownSupersedes(id) => format!(
                "Not saved. There is no note {id} to replace. Leave supersedes out or use an existing note id."
            ),
            Self::Duplicate(id) => format!(
                "Not saved. This repeats {id}. Note a different fact, or search for an open sub-question."
            ),
            Self::QuoteNotFound { source_id, near } => {
                let hint = if *near {
                    "It is close but not word for word."
                } else {
                    "It does not appear on that page."
                };
                format!(
                    "Not saved. The quote was not found on {source_id}. {hint} Copy one sentence exactly as the page has it, with at least three words, or read the page again."
                )
            }
        }
    }
}

/// JavaScript's `parseInt`: leading spaces, an optional sign, then as many digits as there are.
fn parse_int(text: &str) -> Option<i64> {
    let trimmed = crate::normalize::js_trim(text);
    let (sign, rest) = match trimmed.strip_prefix('-') {
        Some(rest) => (-1, rest),
        None => (1, trimmed.strip_prefix('+').unwrap_or(trimmed)),
    };
    let digits = rest.len()
        - rest
            .trim_start_matches(|character: char| character.is_ascii_digit())
            .len();
    rest[..digits].parse::<i64>().ok().map(|value| sign * value)
}

/// Builds the note an `add_note` call asks for, or says why it cannot be kept. A note must point at a page
/// the model read, its quote must be on that page, and it must not repeat an earlier note.
pub fn validate_and_build_note(
    run: &ResearchRun,
    input: &NoteInput,
    page: Option<&str>,
) -> Result<ResearchNote, AddNoteRejection> {
    let claim = input.claim.trim();
    let quote = input.quote.trim();
    if claim.is_empty() {
        return Err(AddNoteRejection::NoClaim);
    }
    if quote.is_empty() {
        return Err(AddNoteRejection::NoQuote);
    }
    let source = find_source(run, &input.source).ok_or(AddNoteRejection::UnknownSource)?;
    if source.status != SourceStatus::Read {
        return Err(AddNoteRejection::SourceNotRead(source.id.clone()));
    }
    if let Some(older) = &input.supersedes
        && !run.notes.iter().any(|note| note.id == older.trim())
    {
        return Err(AddNoteRejection::UnknownSupersedes(older.trim().to_owned()));
    }
    let count = run.plan.sub_questions.len();
    let sub_question = parse_int(input.sub_question.as_deref().unwrap_or("1"))
        .and_then(|index| usize::try_from(index).ok())
        .filter(|index| (1..=count).contains(index))
        .unwrap_or(1);
    let note = ResearchNote {
        id: format!("n{}", run.notes.len() + 1),
        sub_question,
        claim: claim.to_owned(),
        quote: quote.to_owned(),
        source_id: source.id.clone(),
        confidence: input
            .confidence
            .as_deref()
            .and_then(NoteConfidence::parse)
            .unwrap_or_default(),
        verified: None,
        contradicts: Vec::new(),
        supersedes: input.supersedes.as_ref().map(|id| id.trim().to_owned()),
    };
    if let Some(earlier) = is_duplicate_note(&run.notes, &note) {
        return Err(AddNoteRejection::Duplicate(earlier.id.clone()));
    }
    // Checked here, not only at finish: a paraphrased quote used to be dropped there, too late to fix.
    let verdict = page.map_or(CitationVerdict::Unverified, |page| {
        judge_citation(&note.quote, page, DEFAULT_NEAR_THRESHOLD)
    });
    if verdict != CitationVerdict::Verified {
        return Err(AddNoteRejection::QuoteNotFound {
            source_id: note.source_id,
            near: verdict == CitationVerdict::Near,
        });
    }
    Ok(note)
}

/// Checks a contradiction between two existing notes and builds it, or says why it cannot be recorded.
pub fn build_contradiction(
    run: &ResearchRun,
    first: &str,
    second: &str,
    summary: &str,
) -> Result<Contradiction, String> {
    let first = first.trim();
    let second = second.trim();
    for id in [first, second] {
        if !run.notes.iter().any(|note| note.id == id) {
            return Err(format!(
                "There is no note {id}. Name two notes by id, such as n1 and n2."
            ));
        }
    }
    if first == second {
        return Err("A note cannot contradict itself. Name two different notes.".into());
    }
    Ok(Contradiction {
        id: format!("c{}", run.contradictions.len() + 1),
        note_ids: [first.to_owned(), second.to_owned()],
        summary: summary.trim().to_owned(),
    })
}

pub fn budget_of(run: &ResearchRun, open_ms: i64) -> Budget {
    let spec = run.plan.depth.spec();
    let used = (open_ms as f64 / spec.wall_ms as f64)
        .max(f64::from(run.tool_calls) / f64::from(spec.tool_calls));
    Budget {
        elapsed_ms: open_ms,
        wall_ms: spec.wall_ms,
        calls_used: run.tool_calls,
        call_limit: spec.tool_calls,
        used,
        wrap: used >= WRAP_AT,
        over: used >= 1.0,
    }
}

/// Notes that count towards a sub-question: disputed and failed-verification notes do not.
fn supporting_notes(run: &ResearchRun, sub_question: usize) -> usize {
    run.notes
        .iter()
        .filter(|note| {
            note.sub_question == sub_question
                && note.confidence != NoteConfidence::Disputed
                && note.verified != Some(false)
        })
        .count()
}

pub fn coverage(run: &ResearchRun) -> Vec<SubQuestionCoverage> {
    let need = run.plan.depth.spec().notes_per_question;
    run.plan
        .sub_questions
        .iter()
        .enumerate()
        .map(|(index, text)| {
            let notes = supporting_notes(run, index + 1);
            let topic = run
                .plan
                .topics
                .get(index)
                .filter(|topic| !topic.is_empty())
                .cloned()
                .unwrap_or_else(|| topic_of(text));
            SubQuestionCoverage {
                sub_question: index + 1,
                text: text.clone(),
                topic,
                notes,
                enough: notes >= need,
            }
        })
        .collect()
}

/// Sub-questions without a single supporting note.
pub fn empty_questions(run: &ResearchRun) -> Vec<SubQuestionCoverage> {
    coverage(run)
        .into_iter()
        .filter(|entry| entry.notes == 0)
        .collect()
}

/// Pages read in full that no note cites yet.
pub fn unnoted_reads(run: &ResearchRun) -> Vec<&ResearchSource> {
    run.sources
        .iter()
        .filter(|source| {
            source.status == SourceStatus::Read
                && !run.notes.iter().any(|note| note.source_id == source.id)
        })
        .collect()
}

/// Contradictions no later note settled by superseding one of its two notes.
pub fn unresolved_contradictions(run: &ResearchRun) -> Vec<&Contradiction> {
    run.contradictions
        .iter()
        .filter(|contradiction| {
            !run.notes.iter().any(|note| {
                note.supersedes
                    .as_ref()
                    .is_some_and(|older| contradiction.note_ids.contains(older))
            })
        })
        .collect()
}

fn read_count(run: &ResearchRun) -> usize {
    run.sources
        .iter()
        .filter(|source| source.status == SourceStatus::Read)
        .count()
}

pub fn stop_reason(run: &ResearchRun, open_ms: i64) -> Option<StopReason> {
    if run.stop_reason.is_some() {
        return run.stop_reason;
    }
    let budget = budget_of(run, open_ms);
    let spec = run.plan.depth.spec();
    if budget.over {
        Some(StopReason::Budget)
    } else if run.queries.len() >= spec.max_queries {
        Some(StopReason::QueryCap)
    } else if read_count(run) >= spec.max_sources {
        Some(StopReason::SourceCap)
    } else if run.dry_streak >= DRY_SEARCHES && budget.used >= DRY_AFTER {
        Some(StopReason::Dry)
    } else if coverage(run).iter().all(|entry| entry.enough) {
        Some(StopReason::Covered)
    } else {
        None
    }
}

/// What to tell a model that answered mid-run without a tool call, or `None` when it may write.
pub fn evaluate_gather_nudge(run: &ResearchRun, open_ms: i64) -> Option<String> {
    let ask = run.status == RunStatus::Gathering
        && run.gather_nudges < MAX_GATHER_NUDGES
        && !budget_of(run, open_ms).wrap
        && !empty_questions(run).is_empty();
    ask.then(|| {
        "The research is still gathering and some sub-questions have no notes. Do not write the report yet. Call a tool now: add_note for a page you read, search_web or read_url for an open sub-question. Call finish_research only when every sub-question has notes or time runs out.".to_owned()
    })
}

/// The answer to a `finish_research` call before anything is settled.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinishDecision {
    /// Searches alone give a report with nothing to cite, so the first early finish is turned back once.
    Refuse(String),
    /// Time left and a sub-question with nothing: sent back to fill it, a few times at most.
    Hold(String),
    Proceed,
}

pub fn evaluate_finish(run: &ResearchRun, open_ms: i64) -> FinishDecision {
    let mut found: Vec<&str> = Vec::new();
    for url in run.queries.iter().flat_map(|entry| &entry.urls) {
        if !found.contains(&url.as_str()) {
            found.push(url);
        }
    }
    let gathering = run.status == RunStatus::Gathering;
    if gathering && run.notes.is_empty() && !found.is_empty() && !run.finish_refused {
        return FinishDecision::Refuse(
            [
                "Not finished. No notes are kept, so the report would have no sources.".to_owned(),
                format!(
                    "Read the best search results with read_url, for example:\n{}",
                    found[..found.len().min(3)].join("\n")
                ),
                "After each useful page call add_note with the exact sentence it says, then call finish_research again.".to_owned(),
            ]
            .join("\n\n"),
        );
    }
    let empty = empty_questions(run);
    if gathering
        && !found.is_empty()
        && !empty.is_empty()
        && !budget_of(run, open_ms).wrap
        && run.finish_held < MAX_FINISH_HOLDS
    {
        let unnoted: Vec<String> = unnoted_reads(run)
            .iter()
            .map(|source| format!("{} {}", source.id, source.url))
            .collect();
        let mut parts = vec![
            "Not finished. Time remains and these sub-questions have no notes:".to_owned(),
            empty
                .iter()
                .map(|entry| format!("{}. {}", entry.sub_question, entry.text))
                .collect::<Vec<_>>()
                .join("\n"),
        ];
        if !unnoted.is_empty() {
            parts.push(format!(
                "Pages you read without a note:\n{}\nCall add_note for the ones that answer a sub-question.",
                unnoted.join("\n")
            ));
        }
        parts.push("Search and read for the empty sub-questions, call add_note after each useful page, then call finish_research again.".to_owned());
        return FinishDecision::Hold(parts.join("\n\n"));
    }
    FinishDecision::Proceed
}

fn minutes(ms: i64) -> String {
    let tenths = (ms as f64 / 6000.0).round() / 10.0;
    format!("{} min", tenths.max(0.0))
}

fn stop_text(reason: StopReason) -> &'static str {
    match reason {
        StopReason::Budget => "The research budget is spent.",
        StopReason::Dry => "The last searches found nothing new.",
        StopReason::Covered => "Every sub-question has enough supported notes.",
        StopReason::SourceCap => "The source limit for this depth is reached.",
        StopReason::QueryCap => "The search limit for this depth is reached.",
        StopReason::Finished => "You ended the research.",
        StopReason::Cancelled => "The research was cancelled.",
    }
}

/// The compact run state the model sees each step: plan coverage, notes, queries and budget, never page text.
pub fn render_run_state(run: &ResearchRun, open_ms: i64) -> String {
    let budget = budget_of(run, open_ms);
    let mut lines = vec![
        format!("RESEARCH: {}", run.plan.question),
        format!("Depth {}.", run.plan.depth.as_str()),
        format!(
            "Budget: {} of {}, {} of {} tool calls.",
            minutes(budget.elapsed_ms),
            minutes(budget.wall_ms),
            budget.calls_used,
            budget.call_limit
        ),
        "Sub-questions:".to_owned(),
    ];
    let covered = coverage(run);
    for entry in &covered {
        lines.push(format!(
            "{}. [{}] {} ({} notes)",
            entry.sub_question,
            if entry.enough { "x" } else { " " },
            entry.text,
            entry.notes
        ));
    }
    if !run.notes.is_empty() {
        lines.push("Notes:".to_owned());
        for note in &run.notes[run.notes.len().saturating_sub(40)..] {
            lines.push(format!(
                "{} q{} {} {}: {}",
                note.id,
                note.sub_question,
                note.source_id,
                note.confidence.as_str(),
                clip_ellipsis(&note.claim, 160)
            ));
        }
    }
    let open_contradictions = unresolved_contradictions(run);
    if !open_contradictions.is_empty() {
        let listed: Vec<String> = open_contradictions
            .iter()
            .map(|entry| {
                format!(
                    "{} {} vs {}: {}",
                    entry.id,
                    entry.note_ids[0],
                    entry.note_ids[1],
                    clip_ellipsis(&entry.summary, 120)
                )
            })
            .collect();
        lines.push(format!(
            "Contradictions: {}. Prefer the newer or more authoritative page, and say in the report which claim is disputed.",
            listed.join("; ")
        ));
    }
    if !run.queries.is_empty() {
        let searched: Vec<String> = run.queries[run.queries.len().saturating_sub(15)..]
            .iter()
            .map(|entry| format!("\"{}\"", clip_ellipsis(&entry.query, 60)))
            .collect();
        lines.push(format!("Searched: {}", searched.join(", ")));
    }
    if let Some(reason) = stop_reason(run, open_ms) {
        lines.push(format!(
            "{} Stop searching and write the report now from your notes, citing note ids like [n1].",
            stop_text(reason)
        ));
    } else if budget.wrap {
        lines.push("Most of the budget is used. Fill only the sub-questions without notes, then write the report.".to_owned());
    } else {
        let unnoted = unnoted_reads(run);
        if !unnoted.is_empty() {
            let ids: Vec<&str> = unnoted[unnoted.len().saturating_sub(6)..]
                .iter()
                .map(|source| source.id.as_str())
                .collect();
            lines.push(format!(
                "Read but not noted: {}. For each that answers a sub-question, call add_note now with the exact sentence; a fact without a note cannot be cited.",
                ids.join(", ")
            ));
        }
        if run.dry_streak >= DRY_SEARCHES {
            lines.push("The last searches added no notes. Try other words or another source kind, and note what you read.".to_owned());
        }
        let empty: Vec<&SubQuestionCoverage> =
            covered.iter().filter(|entry| entry.notes == 0).collect();
        let open: Vec<&SubQuestionCoverage> = if empty.is_empty() {
            covered.iter().filter(|entry| !entry.enough).collect()
        } else {
            empty
        };
        if let Some(first) = open.first() {
            lines.push(format!(
                "Next: find support for sub-question {}. Keep gathering until every sub-question has notes; time remains.",
                first.sub_question
            ));
        }
    }
    lines.join("\n")
}

/// The loop cap for a turn that carries a run: its call budget plus room to plan and write.
pub fn loop_limit_for(run: Option<&ResearchRun>, base: usize) -> usize {
    match run {
        Some(run) => base.max(run.plan.depth.spec().tool_calls as usize + 20),
        None => base,
    }
}

pub fn to_run_view(run: &ResearchRun) -> ResearchRunView {
    ResearchRunView {
        id: run.id.clone(),
        depth: run.plan.depth,
        started_at: run.started_at,
        ended_at: run.ended_at.filter(|ended| *ended != 0),
        wall_ms: run.plan.depth.spec().wall_ms,
        gathering: run.status == RunStatus::Gathering,
        questions: coverage(run)
            .into_iter()
            .map(|entry| RunViewQuestion {
                text: entry.text,
                topic: Some(entry.topic),
                notes: entry.notes,
            })
            .collect(),
        sources: run
            .sources
            .iter()
            .map(|source| RunViewSource {
                id: source.id.clone(),
                url: source.url.clone(),
                title: source.title.clone(),
                site: source.site.clone(),
                published: source.published.clone(),
                status: source.status,
                oa_provider: source.oa_provider.clone(),
                rescued_url: source.rescued_url.clone(),
            })
            .collect(),
        notes: run
            .notes
            .iter()
            .map(|note| RunViewNote {
                id: note.id.clone(),
                source_id: note.source_id.clone(),
                quote: note.quote.clone(),
                verified: note.verified,
                sub_question: Some(note.sub_question),
            })
            .collect(),
        hosts: run.contacted_hosts.clone(),
        contradictions: run.contradictions.clone(),
    }
}

/// Sources that have at least one note, in the order they were read: the report's source list.
pub fn cited_sources(view: &ResearchRunView) -> Vec<&RunViewSource> {
    view.sources
        .iter()
        .filter(|source| view.notes.iter().any(|note| note.source_id == source.id))
        .collect()
}

/// `n3` is a note id; a bare `2` is the second source in the report's list. Unknown refs give `None`.
pub fn resolve_citation(view: &ResearchRunView, reference: &str) -> Option<ResolvedCitation> {
    let cited = cited_sources(view);
    let is_note_ref = reference.strip_prefix('n').is_some_and(|digits| {
        !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit())
    });
    let note = if is_note_ref {
        view.notes.iter().find(|entry| entry.id == reference)
    } else {
        let place = crate::normalize::js_trim(reference)
            .parse::<f64>()
            .ok()
            .filter(|number| number.fract() == 0.0 && *number >= 1.0)?;
        let source = cited.get(place as usize - 1)?;
        view.notes.iter().find(|entry| entry.source_id == source.id)
    }?;
    let position = cited.iter().position(|entry| entry.id == note.source_id)?;
    Some(ResolvedCitation {
        n: position + 1,
        source: cited[position].clone(),
        quote: note.quote.clone(),
        verified: note.verified == Some(true),
    })
}
