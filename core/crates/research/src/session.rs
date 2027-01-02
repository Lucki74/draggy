//! A live research run with its ledger. Every change is checked, appended to the store, then applied, so the
//! run in memory always equals a replay of what was stored and a crash loses at most the call in flight.

use std::collections::HashMap;

use draggy_storage::{NoteSave, RunHeaderSave, RunSave, SourceSave, hash_text};

use crate::ResearchError;
use crate::citations::{CitationVerdict, ReportCheck, verify_notes, verify_report};
use crate::events::{ResearchEvent, StoredEvent, apply_event, begin_run, replay_events};
use crate::machine::{
    AddNoteRejection, FinishDecision, NoteInput, budget_of, build_contradiction, coverage,
    evaluate_finish, evaluate_gather_nudge, find_repeat, find_source, loop_limit_for,
    render_run_state, stop_reason, to_run_view, unresolved_contradictions, validate_and_build_note,
};
use crate::normalize::{host_of, truncate_chars};
use crate::ports::{Clock, ModelAction, ResearchModel, ResearchStore, ResearchWeb};
use crate::receipts::{WireEntry, apply_receipts, drop_stale_footers};
use crate::types::{
    Contradiction, ResearchNote, ResearchPlan, ResearchRun, ResearchRunView, ResearchSource,
    RunStatus, SourceKind, SourceStatus, StopReason,
};

/// Enough of a page to check quotes against, without holding whole books in memory.
pub const PAGE_KEEP: usize = 200_000;

/// A page that was opened, as `recordRead` in `session.ts` takes it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageRead {
    pub url: String,
    pub title: Option<String>,
    pub text: Option<String>,
    pub site: Option<String>,
    pub published: Option<String>,
    pub author: Option<String>,
    pub kind: SourceKind,
    pub ok: bool,
    /// The open-access service and copy read in place of `url`, when the page was rescued.
    pub oa_provider: Option<String>,
    pub rescued_url: Option<String>,
}

/// The answer to a `finish_research` call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FinishOutcome {
    Refused(String),
    Held(String),
    /// Gathering is over: the brief to write the report from, and how many notes failed verification.
    Ready {
        brief: String,
        dropped: usize,
    },
}

pub struct ResearchSession<S: ResearchStore, C: Clock> {
    store: S,
    clock: C,
    run: ResearchRun,
    /// The awake clock when `run.open_ms` was last brought up to date.
    counted_at: i64,
    /// Page text by source id, for checking quotes.
    pages: HashMap<String, String>,
}

fn header_of(run: &ResearchRun) -> Result<RunHeaderSave, ResearchError> {
    Ok(RunHeaderSave {
        id: run.id.clone(),
        workspace_id: run.workspace_id.clone(),
        chat_id: run.chat_id.clone(),
        question: run.plan.question.clone(),
        depth: run.plan.depth.as_str().to_owned(),
        status: run.status.as_str().to_owned(),
        plan_json: serde_json::to_string(&run.plan)?,
        started_at: run.started_at,
    })
}

fn append<S: ResearchStore>(
    store: &S,
    run_id: &str,
    stored: &StoredEvent,
    snapshot: Option<(&str, &str)>,
) -> Result<i64, ResearchError> {
    let payload = stored.payload_json()?;
    let status = stored.event.status_update(stored.ts_ms);
    store.append_event(
        run_id,
        stored.ts_ms,
        stored.event.kind(),
        &payload,
        snapshot,
        status.map(|(status, ended_at)| (status.as_str(), ended_at)),
    )
}

impl<S: ResearchStore, C: Clock> ResearchSession<S, C> {
    /// Opens a run whose plan waits for approval, and writes its row and first event.
    pub fn start(
        store: S,
        clock: C,
        id: &str,
        plan: ResearchPlan,
        workspace_id: Option<String>,
        chat_id: Option<String>,
    ) -> Result<Self, ResearchError> {
        let mut stored = StoredEvent {
            seq: 0,
            ts_ms: clock.now_ms(),
            open_ms: None,
            event: ResearchEvent::RunStarted {
                run_id: id.to_owned(),
                plan,
                workspace_id,
                chat_id,
            },
        };
        let mut run = begin_run(&stored)?;
        store.upsert_run_header(&header_of(&run)?)?;
        stored.seq = append(&store, id, &stored, None)?;
        run.last_seq = stored.seq;
        Ok(Self {
            store,
            counted_at: clock.awake_ms(),
            clock,
            run,
            pages: HashMap::new(),
        })
    }

    /// Rebuilds a run from its ledger and reloads the pages its sources were read from.
    pub fn resume(store: S, clock: C, run_id: &str) -> Result<Self, ResearchError> {
        let rows = store.load_events(run_id)?;
        if rows.is_empty() {
            return Err(ResearchError::RunNotFound(run_id.to_owned()));
        }
        let events = rows
            .iter()
            .map(StoredEvent::from_row)
            .collect::<Result<Vec<_>, _>>()?;
        let run = replay_events(&events)?;
        tracing::info!(target: "research.session", run_id, events = events.len(), status = run.status.as_str(), "run resumed");
        let mut pages = HashMap::new();
        for source in &run.sources {
            if let Some(hash) = &source.snapshot_hash
                && source.status == SourceStatus::Read
            {
                match store.snapshot_text(hash)? {
                    Some(text) => {
                        pages.insert(source.id.clone(), text);
                    }
                    None => {
                        tracing::warn!(
                            target: "research.session",
                            run_id,
                            source_id = source.id.as_str(),
                            "snapshot missing on resume"
                        );
                    }
                }
            }
        }
        Ok(Self {
            store,
            counted_at: clock.awake_ms(),
            clock,
            run,
            pages,
        })
    }

    pub fn run(&self) -> &ResearchRun {
        &self.run
    }

    pub fn pages(&self) -> &HashMap<String, String> {
        &self.pages
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    /// The run's clock, in milliseconds.
    pub fn now(&self) -> i64 {
        self.clock.now_ms()
    }

    /// How long the run has been open since its plan was approved, without the time it was closed or the computer slept.
    pub fn open_ms(&self) -> i64 {
        if self.run.status.is_settled() {
            return self.run.open_ms;
        }
        self.run.open_ms + self.clock.awake_ms() - self.counted_at
    }

    /// Checks the event against a copy of the run, appends it, then keeps the copy.
    fn commit(
        &mut self,
        event: ResearchEvent,
        snapshot: Option<(&str, &str)>,
    ) -> Result<(), ResearchError> {
        let counted_at = self.clock.awake_ms();
        let mut stored = StoredEvent {
            seq: self.run.last_seq + 1,
            ts_ms: self.now(),
            open_ms: Some(self.open_ms()),
            event,
        };
        let mut next = self.run.clone();
        apply_event(&mut next, &stored)?;
        stored.seq = append(&self.store, &self.run.id, &stored, snapshot)?;
        next.last_seq = stored.seq;
        self.run = next;
        self.counted_at = counted_at;
        Ok(())
    }

    /// Starts gathering with the approved plan, or the draft when none came back. The question stays the draft's,
    /// and an edited plan with no sub-questions keeps the draft's questions so the run does not stop empty.
    pub fn approve_plan(&mut self, edited: Option<ResearchPlan>) -> Result<(), ResearchError> {
        let plan = match edited {
            Some(mut plan) => {
                plan.question.clone_from(&self.run.plan.question);
                if plan.sub_questions.is_empty() {
                    plan.sub_questions.clone_from(&self.run.plan.sub_questions);
                    plan.topics.clone_from(&self.run.plan.topics);
                }
                plan
            }
            None => self.run.plan.clone(),
        };
        self.commit(ResearchEvent::PlanApproved { plan }, None)?;
        self.store.upsert_run_header(&header_of(&self.run)?)
    }

    fn gathering(&self) -> bool {
        self.run.status == RunStatus::Gathering
    }

    /// Ends gathering: checks every quote against its page, then moves on to writing.
    fn end_gathering(&mut self, reason: StopReason) -> Result<(), ResearchError> {
        self.commit(
            ResearchEvent::StageChanged {
                status: RunStatus::Verifying,
                stop_reason: Some(reason),
            },
            None,
        )?;
        self.finish_verifying()
    }

    /// Verifies the notes not yet checked, so a run resumed mid-verification picks up where it stopped.
    fn finish_verifying(&mut self) -> Result<(), ResearchError> {
        let pending: Vec<ResearchNote> = self
            .run
            .notes
            .iter()
            .filter(|note| note.verified.is_none())
            .cloned()
            .collect();
        for (note_id, verdict) in verify_notes(&pending, &self.pages) {
            self.commit(
                ResearchEvent::NoteVerified {
                    note_id,
                    verified: verdict == CitationVerdict::Verified,
                },
                None,
            )?;
        }
        self.commit(
            ResearchEvent::StageChanged {
                status: RunStatus::Writing,
                stop_reason: None,
            },
            None,
        )
    }

    /// Counts a gathering call. True when the run says stop, which the caller reports instead of working.
    pub fn spend_call(&mut self) -> Result<bool, ResearchError> {
        match self.run.status {
            RunStatus::Gathering => {}
            RunStatus::Verifying => {
                self.finish_verifying()?;
                return Ok(true);
            }
            RunStatus::Writing => return Ok(true),
            _ => return Ok(false),
        }
        self.commit(ResearchEvent::ToolCallTicked, None)?;
        match stop_reason(&self.run, self.open_ms()) {
            Some(reason) => {
                self.end_gathering(reason)?;
                Ok(true)
            }
            None => Ok(false),
        }
    }

    /// The URLs an earlier search with the same words found, so a repeat costs nothing.
    pub fn repeated_search(&self, query: &str, kind: SourceKind) -> Option<Vec<String>> {
        find_repeat(&self.run, query, kind).map(|entry| entry.urls.clone())
    }

    pub fn record_search(
        &mut self,
        query: &str,
        kind: SourceKind,
        urls: Vec<String>,
    ) -> Result<(), ResearchError> {
        if !self.gathering() {
            return Ok(());
        }
        self.commit(
            ResearchEvent::SearchLogged {
                query: query.to_owned(),
                source_kind: kind,
                urls,
            },
            None,
        )
    }

    /// Notes a host the run reached outside a page read, such as a search engine.
    pub fn record_contact(&mut self, url: &str) -> Result<(), ResearchError> {
        let known = host_of(url).is_none_or(|host| self.run.contacted_hosts.contains(&host));
        if known {
            return Ok(());
        }
        self.commit(
            ResearchEvent::HostContacted {
                url: url.to_owned(),
            },
            None,
        )
    }

    /// A page is about to be fetched: it shows as reading until `record_read` settles it.
    pub fn record_reading(&mut self, url: &str) -> Result<(), ResearchError> {
        if !self.gathering() {
            return Ok(());
        }
        self.commit(
            ResearchEvent::SourceReading {
                url: url.to_owned(),
            },
            None,
        )
    }

    /// Records a page that was opened, with its text saved as a snapshot. Returns its source, so read_url
    /// can tell the model the id to cite; `None` once gathering is over.
    pub fn record_read(&mut self, page: PageRead) -> Result<Option<ResearchSource>, ResearchError> {
        if !self.gathering() {
            return Ok(None);
        }
        let kept = page
            .text
            .as_deref()
            .filter(|text| page.ok && !text.is_empty())
            .map(|text| truncate_chars(text, PAGE_KEEP).to_owned());
        let metadata = serde_json::json!({ "url": page.url, "title": page.title }).to_string();
        let event = ResearchEvent::SourceSettled {
            url: page.url.clone(),
            title: page.title,
            site: page.site,
            published: page.published,
            author: page.author,
            source_kind: page.kind,
            status: if page.ok {
                SourceStatus::Read
            } else {
                SourceStatus::Failed
            },
            snapshot_hash: kept.as_deref().map(hash_text),
            oa_provider: page.oa_provider,
            rescued_url: page.rescued_url,
        };
        self.commit(event, kept.as_deref().map(|text| (text, metadata.as_str())))?;
        let source = find_source(&self.run, &page.url).cloned();
        if let (Some(source), Some(text)) = (&source, kept) {
            self.pages.insert(source.id.clone(), text);
        }
        Ok(source)
    }

    /// Keeps a note when its source was read, its quote is on that page and it repeats no earlier note.
    pub fn add_note(
        &mut self,
        input: &NoteInput,
    ) -> Result<Result<ResearchNote, AddNoteRejection>, ResearchError> {
        if !self.gathering() {
            return Ok(Err(AddNoteRejection::NotGathering));
        }
        let page = find_source(&self.run, &input.source)
            .and_then(|source| self.pages.get(&source.id))
            .map(String::as_str);
        match validate_and_build_note(&self.run, input, page) {
            Ok(note) => {
                self.commit(ResearchEvent::NoteAdded { note: note.clone() }, None)?;
                Ok(Ok(note))
            }
            Err(rejection) => Ok(Err(rejection)),
        }
    }

    /// Records that two notes disagree. The text is why it could not be recorded.
    pub fn record_contradiction(
        &mut self,
        first: &str,
        second: &str,
        summary: &str,
    ) -> Result<Result<Contradiction, String>, ResearchError> {
        match build_contradiction(&self.run, first, second, summary) {
            Ok(contradiction) => {
                self.commit(
                    ResearchEvent::ContradictionRecorded {
                        contradiction: contradiction.clone(),
                    },
                    None,
                )?;
                Ok(Ok(contradiction))
            }
            Err(reason) => Ok(Err(reason)),
        }
    }

    /// Notes whose claim or quote holds any of the words, at most 20, as `search_notes` lists them.
    pub fn search_notes(&self, query: &str) -> Vec<&ResearchNote> {
        let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        self.run
            .notes
            .iter()
            .filter(|note| {
                let text = format!("{} {}", note.claim, note.quote).to_lowercase();
                words.is_empty() || words.iter().any(|word| text.contains(word.as_str()))
            })
            .take(20)
            .collect()
    }

    /// What to tell a model that answered mid-run without a tool call, or `None` when it may write.
    pub fn gather_nudge(&mut self) -> Result<Option<String>, ResearchError> {
        let Some(text) = evaluate_gather_nudge(&self.run, self.open_ms()) else {
            return Ok(None);
        };
        self.commit(ResearchEvent::GatherNudged, None)?;
        Ok(Some(format!("{text}{}", self.run_footer())))
    }

    /// `finish_research`: turned back or held while gathering can still help, otherwise gathering ends and
    /// the notes are verified (`gathering` to `verifying` to `writing`).
    pub fn request_finish(&mut self) -> Result<FinishOutcome, ResearchError> {
        if matches!(self.run.status, RunStatus::Planning) || self.run.status.is_settled() {
            return Err(ResearchError::InvalidTransition {
                from: self.run.status,
                to: RunStatus::Writing,
            });
        }
        match evaluate_finish(&self.run, self.open_ms()) {
            FinishDecision::Refuse(text) => {
                self.commit(ResearchEvent::FinishRefused, None)?;
                return Ok(FinishOutcome::Refused(text));
            }
            FinishDecision::Hold(text) => {
                self.commit(ResearchEvent::FinishHeld, None)?;
                return Ok(FinishOutcome::Held(format!("{text}{}", self.run_footer())));
            }
            FinishDecision::Proceed => {}
        }
        match self.run.status {
            RunStatus::Gathering => self.end_gathering(StopReason::Finished)?,
            RunStatus::Verifying => self.finish_verifying()?,
            _ => {}
        }
        let dropped = self
            .run
            .notes
            .iter()
            .filter(|note| note.verified != Some(true))
            .count();
        Ok(FinishOutcome::Ready {
            brief: self.writing_brief(dropped),
            dropped,
        })
    }

    fn writing_brief(&self, dropped: usize) -> String {
        let kept: Vec<&ResearchNote> = self
            .run
            .notes
            .iter()
            .filter(|note| note.verified == Some(true))
            .collect();
        let notes: Vec<String> = kept
            .iter()
            .map(|note| {
                let newer = kept
                    .iter()
                    .find(|newer| newer.supersedes.as_ref() == Some(&note.id))
                    .map(|newer| format!(" (replaced by {0}, write what {0} says)", newer.id))
                    .unwrap_or_default();
                format!(
                    "{} q{} {}: {}{newer}",
                    note.id,
                    note.sub_question,
                    note.confidence.as_str(),
                    note.claim
                )
            })
            .collect();
        let sources: Vec<String> = self
            .run
            .sources
            .iter()
            .filter(|source| kept.iter().any(|note| note.source_id == source.id))
            .map(|source| format!("{} {} {}", source.id, source.title, source.url))
            .collect();
        let or_none = |lines: Vec<String>| {
            if lines.is_empty() {
                "(none)".to_owned()
            } else {
                lines.join("\n")
            }
        };
        let mut parts = vec![
            "Write the report now. Answer the question first, then one section per sub-question. Cite every fact with its note id like [n1]; do not cite anything else. Write the report in the reply when it fits. When the user asked for a file, or it would run past about 1,500 words, write it with create_file and keep the reply to a short summary.".to_owned(),
            format!("Notes:\n{}", or_none(notes)),
            format!("Sources:\n{}", or_none(sources)),
        ];
        if dropped > 0 {
            parts.push(format!(
                "{dropped} notes were left out because their quote was not found on the page."
            ));
        }
        let disputed: Vec<String> = unresolved_contradictions(&self.run)
            .iter()
            .map(|entry| {
                format!(
                    "{} vs {}: {}",
                    entry.note_ids[0], entry.note_ids[1], entry.summary
                )
            })
            .collect();
        if !disputed.is_empty() {
            parts.push(format!(
                "Say which claim is disputed and which source you trust more:\n{}",
                disputed.join("\n")
            ));
        }
        let gaps: Vec<String> = coverage(&self.run)
            .into_iter()
            .filter(|entry| !entry.enough)
            .map(|entry| format!("{}. {}", entry.sub_question, entry.text))
            .collect();
        if !gaps.is_empty() {
            parts.push(format!(
                "Say plainly that these were not answered:\n{}",
                gaps.join("\n")
            ));
        }
        parts.join("\n\n")
    }

    /// Checks the report's citations, settles the run as done and saves it to the library.
    pub fn complete_with_report(
        &mut self,
        report: &str,
        report_ref: Option<String>,
    ) -> Result<ReportCheck, ResearchError> {
        if self.run.status == RunStatus::Verifying {
            self.finish_verifying()?;
        }
        if self.run.status != RunStatus::Writing {
            return Err(ResearchError::InvalidTransition {
                from: self.run.status,
                to: RunStatus::Done,
            });
        }
        let check = verify_report(report, &self.run.notes);
        self.commit(
            ResearchEvent::ReportVerified {
                report_ref,
                check: check.clone(),
            },
            None,
        )?;
        self.commit(
            ResearchEvent::RunSettled {
                status: RunStatus::Done,
            },
            None,
        )?;
        self.save_library()?;
        Ok(check)
    }

    /// The Stop button: tells the model to write now from its notes. False when the run is not gathering.
    pub fn stop_gathering(&mut self) -> Result<bool, ResearchError> {
        if !self.gathering() {
            return Ok(false);
        }
        self.end_gathering(StopReason::Finished)?;
        Ok(true)
    }

    /// Ends the run without a report. Notes are still checked, so the library record says which held up.
    pub fn cancel(&mut self) -> Result<bool, ResearchError> {
        if self.run.status.is_settled() {
            return Ok(false);
        }
        let planned_only = self.run.status == RunStatus::Planning;
        let pending: Vec<ResearchNote> = self
            .run
            .notes
            .iter()
            .filter(|note| note.verified.is_none())
            .cloned()
            .collect();
        for (note_id, verdict) in verify_notes(&pending, &self.pages) {
            self.commit(
                ResearchEvent::NoteVerified {
                    note_id,
                    verified: verdict == CitationVerdict::Verified,
                },
                None,
            )?;
        }
        self.commit(
            ResearchEvent::RunSettled {
                status: RunStatus::Cancelled,
            },
            None,
        )?;
        if !planned_only {
            self.save_library()?;
        }
        Ok(true)
    }

    /// Saves the settled run to the searchable library tables. Exposed so a caller can retry if saving failed after
    /// the run was already marked done or cancelled in the ledger.
    pub fn save_library(&self) -> Result<(), ResearchError> {
        let run = &self.run;
        let ended_at = run.ended_at.unwrap_or_else(|| self.now());
        let record = RunSave {
            id: run.id.clone(),
            workspace_id: run.workspace_id.clone(),
            chat_id: run.chat_id.clone(),
            question: run.plan.question.clone(),
            depth: run.plan.depth.as_str().to_owned(),
            status: run.status.as_str().to_owned(),
            plan_json: serde_json::to_string(&run.plan)?,
            sub_questions: run.plan.sub_questions.clone(),
            started_at: run.started_at,
            ended_at: Some(ended_at),
            budget_used: budget_of(run, self.open_ms()).used,
            hosts_json: serde_json::to_string(&run.contacted_hosts)?,
            report_ref: run.report_ref.clone(),
            sources: run
                .sources
                .iter()
                .map(|source| SourceSave {
                    id: source.id.clone(),
                    url: source.url.clone(),
                    canonical_url: source.canonical_url.clone(),
                    title: source.title.clone(),
                    site: source.site.clone(),
                    author: source.author.clone(),
                    published: source.published.clone(),
                    fetched_at: source.fetched_at,
                    status: source.status.as_str().to_owned(),
                    text: self.pages.get(&source.id).cloned(),
                    metadata_json: None,
                    snapshot_hash: source.snapshot_hash.clone(),
                })
                .collect(),
            notes: run
                .notes
                .iter()
                .map(|note| NoteSave {
                    id: note.id.clone(),
                    sub_question: i64::try_from(note.sub_question).unwrap_or(i64::MAX),
                    claim: note.claim.clone(),
                    quote: note.quote.clone(),
                    source_id: note.source_id.clone(),
                    confidence: note.confidence.as_str().to_owned(),
                    verified: note.verified == Some(true),
                })
                .collect(),
        };
        self.store.save_run(&record)
    }

    /// The run state as a tool-result footer.
    pub fn run_footer(&self) -> String {
        format!("\n\n{}", render_run_state(&self.run, self.open_ms()))
    }

    pub fn run_view(&self) -> ResearchRunView {
        let mut view = to_run_view(&self.run);
        let closed = view.ended_at.unwrap_or_else(|| self.now()) - view.started_at - self.open_ms();
        // Whole seconds, since the two clocks drift by a millisecond and each new view redraws the card.
        view.started_at += closed / 1000 * 1000;
        view
    }

    /// Shrinks the model's messages before a request: receipts for noted pages, then stale footers cut.
    /// Returns how many of each.
    pub fn prepare_wire<W: WireEntry>(&self, wire: &mut [W]) -> (usize, usize) {
        (apply_receipts(wire, &self.run), drop_stale_footers(wire))
    }

    pub fn loop_limit(&self, base: usize) -> usize {
        loop_limit_for(Some(&self.run), base)
    }
}

/// How an offline run ended.
#[derive(Clone, Debug, PartialEq)]
pub struct DriveOutcome {
    pub steps: usize,
    /// The report check, or `None` when the loop limit came first.
    pub report: Option<ReportCheck>,
}

fn stopped_text<S: ResearchStore, C: Clock>(session: &ResearchSession<S, C>) -> String {
    format!(
        "TOOL RESULT: Gathering is over. Call finish_research, then write the report from your notes.{}",
        session.run_footer()
    )
}

fn search_step<S: ResearchStore, C: Clock, W: ResearchWeb>(
    session: &mut ResearchSession<S, C>,
    web: &mut W,
    query: &str,
    kind: SourceKind,
) -> Result<String, ResearchError> {
    if session.spend_call()? {
        return Ok(stopped_text(session));
    }
    if let Some(urls) = session.repeated_search(query, kind) {
        return Ok(format!(
            "TOOL RESULT (search_web): You already ran this search. Its results:\n{}",
            urls.join("\n")
        ));
    }
    match web.search(query, kind) {
        Ok(hits) => {
            let lines: Vec<String> = hits
                .iter()
                .map(|hit| format!("{} {}\n  {}", hit.url, hit.title, hit.snippet))
                .collect();
            session.record_search(query, kind, hits.into_iter().map(|hit| hit.url).collect())?;
            Ok(format!(
                "TOOL RESULT (search_web):\n{}{}",
                lines.join("\n"),
                session.run_footer()
            ))
        }
        Err(error) => Ok(format!(
            "TOOL RESULT (search_web): The search failed: {error}"
        )),
    }
}

fn read_step<S: ResearchStore, C: Clock, W: ResearchWeb>(
    session: &mut ResearchSession<S, C>,
    web: &mut W,
    url: &str,
) -> Result<String, ResearchError> {
    if session.spend_call()? {
        return Ok(stopped_text(session));
    }
    session.record_reading(url)?;
    let (read, failure) = match web.read(url) {
        Ok(page) => (
            PageRead {
                url: url.to_owned(),
                title: page.title,
                text: Some(page.text),
                site: page.site,
                published: page.published,
                author: page.author,
                kind: SourceKind::Web,
                ok: true,
                oa_provider: None,
                rescued_url: None,
            },
            None,
        ),
        Err(error) => (
            PageRead {
                url: url.to_owned(),
                ..PageRead::default()
            },
            Some(error),
        ),
    };
    let text = read.text.clone().unwrap_or_default();
    let source = session.record_read(read)?;
    Ok(match (source, failure) {
        (_, Some(error)) => format!("TOOL RESULT (read_url): Could not read {url}: {error}"),
        (Some(source), None) => format!(
            "TOOL RESULT (read_url):\nSource id: {}. Title: {}\n\n{}{}",
            source.id,
            source.title,
            truncate_chars(&text, PAGE_KEEP),
            session.run_footer()
        ),
        (None, None) => stopped_text(session),
    })
}

fn note_step<S: ResearchStore, C: Clock>(
    session: &mut ResearchSession<S, C>,
    input: &NoteInput,
) -> Result<String, ResearchError> {
    Ok(match session.add_note(input)? {
        Ok(note) => {
            session.spend_call()?;
            format!(
                "TOOL RESULT (add_note): Saved as {}.{}",
                note.id,
                session.run_footer()
            )
        }
        Err(rejection) => format!("TOOL RESULT (add_note): {}", rejection.message()),
    })
}

/// Runs an approved session to its end against a scripted web and model, with no network: the offline
/// counterpart of the agent loop, for tests and replays. Stops at the session's loop limit.
pub fn drive_run<S: ResearchStore, C: Clock, W: ResearchWeb, M: ResearchModel>(
    session: &mut ResearchSession<S, C>,
    web: &mut W,
    model: &mut M,
    base_limit: usize,
) -> Result<DriveOutcome, ResearchError> {
    let limit = session.loop_limit(base_limit);
    let mut last = format!(
        "TOOL RESULT (start_research): The plan is approved. Search for each sub-question, read the best pages with read_url, and after each useful page call add_note with the exact sentence it says.{}",
        session.run_footer()
    );
    for step in 1..=limit {
        last = match model.next_action(&last).map_err(ResearchError::Model)? {
            ModelAction::Search { query, kind } => search_step(session, web, &query, kind)?,
            ModelAction::Read { url } => read_step(session, web, &url)?,
            ModelAction::AddNote(input) => note_step(session, &input)?,
            ModelAction::Finish => match session.request_finish()? {
                FinishOutcome::Refused(text) | FinishOutcome::Held(text) => {
                    format!("TOOL RESULT (finish_research): {text}")
                }
                FinishOutcome::Ready { brief, .. } => {
                    format!("TOOL RESULT (finish_research): {brief}")
                }
            },
            ModelAction::Report(report) => {
                if let Some(nudge) = session.gather_nudge()? {
                    nudge
                } else {
                    session.stop_gathering()?;
                    let check = session.complete_with_report(&report, None)?;
                    return Ok(DriveOutcome {
                        steps: step,
                        report: Some(check),
                    });
                }
            }
        };
    }
    Ok(DriveOutcome {
        steps: limit,
        report: None,
    })
}
