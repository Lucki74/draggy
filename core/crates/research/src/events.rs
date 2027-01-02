//! The event ledger of a run. Each event records a decision already made, so replaying the ledger rebuilds
//! the run exactly, with no clock, page or model involved.

use draggy_storage::ResearchEventRow;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::ResearchError;
use crate::citations::ReportCheck;
use crate::machine::{
    SourceInput, add_source, can_transition, create_run, log_search, record_host,
};
use crate::types::{
    Contradiction, ResearchNote, ResearchPlan, ResearchRun, RunStatus, SourceKind, SourceStatus,
    StopReason,
};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum ResearchEvent {
    RunStarted {
        run_id: String,
        plan: ResearchPlan,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        workspace_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        chat_id: Option<String>,
    },
    /// The plan the user approved, which may differ from the draft. The budget clock starts here.
    PlanApproved {
        plan: ResearchPlan,
    },
    SearchLogged {
        query: String,
        source_kind: SourceKind,
        urls: Vec<String>,
    },
    HostContacted {
        url: String,
    },
    SourceReading {
        url: String,
    },
    SourceSettled {
        url: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        site: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        published: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        author: Option<String>,
        source_kind: SourceKind,
        status: SourceStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        snapshot_hash: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        oa_provider: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        rescued_url: Option<String>,
    },
    NoteAdded {
        note: ResearchNote,
    },
    ContradictionRecorded {
        contradiction: Contradiction,
    },
    NoteVerified {
        note_id: String,
        verified: bool,
    },
    ToolCallTicked,
    GatherNudged,
    FinishRefused,
    FinishHeld,
    StageChanged {
        status: RunStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        stop_reason: Option<StopReason>,
    },
    ReportVerified {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        report_ref: Option<String>,
        check: ReportCheck,
    },
    RunSettled {
        status: RunStatus,
    },
}

impl ResearchEvent {
    /// The ledger's `kind` column: the serde tag.
    pub fn kind(&self) -> &'static str {
        match self {
            Self::RunStarted { .. } => "runStarted",
            Self::PlanApproved { .. } => "planApproved",
            Self::SearchLogged { .. } => "searchLogged",
            Self::HostContacted { .. } => "hostContacted",
            Self::SourceReading { .. } => "sourceReading",
            Self::SourceSettled { .. } => "sourceSettled",
            Self::NoteAdded { .. } => "noteAdded",
            Self::ContradictionRecorded { .. } => "contradictionRecorded",
            Self::NoteVerified { .. } => "noteVerified",
            Self::ToolCallTicked => "toolCallTicked",
            Self::GatherNudged => "gatherNudged",
            Self::FinishRefused => "finishRefused",
            Self::FinishHeld => "finishHeld",
            Self::StageChanged { .. } => "stageChanged",
            Self::ReportVerified { .. } => "reportVerified",
            Self::RunSettled { .. } => "runSettled",
        }
    }

    /// The status and end time the run row takes when this event is appended, so listings stay current.
    pub fn status_update(&self, ts_ms: i64) -> Option<(RunStatus, Option<i64>)> {
        match self {
            Self::RunStarted { .. } => Some((RunStatus::Planning, None)),
            Self::PlanApproved { .. } => Some((RunStatus::Gathering, None)),
            Self::StageChanged { status, .. } => Some((*status, None)),
            Self::RunSettled { status } => Some((*status, Some(ts_ms))),
            _ => None,
        }
    }
}

/// An event with its place in the ledger and the time it was appended.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredEvent {
    pub seq: i64,
    pub ts_ms: i64,
    /// How long the run had been open. Kept in the payload; ledgers from before it was counted have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_ms: Option<i64>,
    pub event: ResearchEvent,
}

const OPEN_MS: &str = "openMs";

fn corrupt(run_id: &str, seq: i64, reason: impl Into<String>) -> ResearchError {
    ResearchError::CorruptLedger {
        run_id: run_id.to_owned(),
        seq,
        reason: reason.into(),
    }
}

impl StoredEvent {
    /// The ledger's payload column. Versions that do not know the open time skip it.
    pub fn payload_json(&self) -> Result<String, serde_json::Error> {
        let mut payload = serde_json::to_value(&self.event)?;
        if let Some(open_ms) = self.open_ms {
            payload[OPEN_MS] = open_ms.into();
        }
        Ok(payload.to_string())
    }

    /// Reads a ledger row back. A payload whose tag disagrees with the row's kind is damage, not a new event.
    pub fn from_row(row: &ResearchEventRow) -> Result<StoredEvent, ResearchError> {
        let damaged = |error: serde_json::Error| corrupt(&row.run_id, row.seq, error.to_string());
        let payload: Value = serde_json::from_str(&row.payload_json).map_err(damaged)?;
        let open_ms = payload.get(OPEN_MS).and_then(Value::as_i64);
        let event: ResearchEvent = serde_json::from_value(payload).map_err(damaged)?;
        if event.kind() != row.kind {
            return Err(corrupt(
                &row.run_id,
                row.seq,
                format!("payload {} in a {} row", event.kind(), row.kind),
            ));
        }
        Ok(StoredEvent {
            seq: row.seq,
            ts_ms: row.ts_ms,
            open_ms,
            event,
        })
    }
}

fn transition(run: &mut ResearchRun, to: RunStatus, ts_ms: i64) -> Result<(), ResearchError> {
    if !can_transition(run.status, to) {
        return Err(ResearchError::InvalidTransition {
            from: run.status,
            to,
        });
    }
    // A page opened but never resolved was left behind once gathering ends, so it reads as skipped.
    if run.status == RunStatus::Gathering {
        for source in &mut run.sources {
            if source.status == SourceStatus::Reading {
                source.status = SourceStatus::Skipped;
            }
        }
    }
    run.status = to;
    if to.is_settled() {
        run.ended_at = Some(ts_ms);
    }
    Ok(())
}

/// Applies one event after the first. Every check here is one the session made before appending it, so a
/// failure means the ledger was changed or damaged.
pub fn apply_event(run: &mut ResearchRun, stored: &StoredEvent) -> Result<(), ResearchError> {
    let seq = stored.seq;
    let gathering = |run: &ResearchRun| {
        if run.status == RunStatus::Gathering {
            Ok(())
        } else {
            Err(corrupt(
                &run.id,
                seq,
                format!("{} while {}", stored.event.kind(), run.status.as_str()),
            ))
        }
    };
    match &stored.event {
        ResearchEvent::RunStarted { .. } => {
            return Err(corrupt(&run.id, seq, "a second runStarted"));
        }
        ResearchEvent::PlanApproved { plan } => {
            transition(run, RunStatus::Gathering, stored.ts_ms)?;
            run.plan = plan.clone();
            run.started_at = stored.ts_ms;
        }
        ResearchEvent::SearchLogged {
            query,
            source_kind,
            urls,
        } => {
            gathering(run)?;
            log_search(run, query, *source_kind, urls.clone());
        }
        ResearchEvent::HostContacted { url } => record_host(run, url),
        ResearchEvent::SourceReading { url } => {
            gathering(run)?;
            record_host(run, url);
            add_source(
                run,
                SourceInput {
                    url: url.clone(),
                    status: Some(SourceStatus::Reading),
                    ..SourceInput::default()
                },
            );
        }
        ResearchEvent::SourceSettled {
            url,
            title,
            site,
            published,
            author,
            source_kind,
            status,
            snapshot_hash,
            oa_provider,
            rescued_url,
        } => {
            gathering(run)?;
            record_host(run, url);
            add_source(
                run,
                SourceInput {
                    url: url.clone(),
                    title: title.clone(),
                    site: site.clone(),
                    published: published.clone(),
                    author: author.clone(),
                    kind: Some(*source_kind),
                    status: Some(*status),
                    fetched_at: Some(stored.ts_ms),
                    snapshot_hash: snapshot_hash.clone(),
                    oa_provider: oa_provider.clone(),
                    rescued_url: rescued_url.clone(),
                },
            );
        }
        ResearchEvent::NoteAdded { note } => {
            gathering(run)?;
            let expected = format!("n{}", run.notes.len() + 1);
            if note.id != expected {
                return Err(corrupt(
                    &run.id,
                    seq,
                    format!("note {} where {expected} was next", note.id),
                ));
            }
            run.notes.push(note.clone());
        }
        ResearchEvent::ContradictionRecorded { contradiction } => {
            let [first, second] = &contradiction.note_ids;
            for (id, other) in [(first, second), (second, first)] {
                let note = run
                    .notes
                    .iter_mut()
                    .find(|note| note.id == *id)
                    .ok_or_else(|| {
                        corrupt(&run.id, seq, format!("contradiction names no note {id}"))
                    })?;
                if !note.contradicts.contains(other) {
                    note.contradicts.push(other.clone());
                }
            }
            run.contradictions.push(contradiction.clone());
        }
        ResearchEvent::NoteVerified { note_id, verified } => {
            let run_id = run.id.clone();
            let note = run
                .notes
                .iter_mut()
                .find(|note| note.id == *note_id)
                .ok_or_else(|| corrupt(&run_id, seq, format!("no note {note_id} to verify")))?;
            note.verified = Some(*verified);
        }
        ResearchEvent::ToolCallTicked => {
            gathering(run)?;
            run.tool_calls += 1;
        }
        ResearchEvent::GatherNudged => run.gather_nudges += 1,
        ResearchEvent::FinishRefused => run.finish_refused = true,
        ResearchEvent::FinishHeld => run.finish_held += 1,
        ResearchEvent::StageChanged {
            status,
            stop_reason,
        } => {
            transition(run, *status, stored.ts_ms)?;
            if run.stop_reason.is_none() {
                run.stop_reason = *stop_reason;
            }
        }
        ResearchEvent::ReportVerified { report_ref, .. } => {
            if run.status != RunStatus::Writing {
                return Err(corrupt(&run.id, seq, "a report before writing"));
            }
            run.report_ref.clone_from(report_ref);
        }
        ResearchEvent::RunSettled { status } => {
            if !status.is_settled() {
                return Err(corrupt(&run.id, seq, "runSettled with a live status"));
            }
            transition(run, *status, stored.ts_ms)?;
            if *status == RunStatus::Cancelled && run.stop_reason.is_none() {
                run.stop_reason = Some(StopReason::Cancelled);
            }
        }
    }
    run.open_ms = match stored.event {
        ResearchEvent::PlanApproved { .. } => 0,
        _ => stored
            .open_ms
            .unwrap_or_else(|| run.open_ms.max(stored.ts_ms - run.started_at)),
    };
    run.last_seq = seq;
    Ok(())
}

/// The run a `runStarted` event opens.
pub fn begin_run(stored: &StoredEvent) -> Result<ResearchRun, ResearchError> {
    let ResearchEvent::RunStarted {
        run_id,
        plan,
        workspace_id,
        chat_id,
    } = &stored.event
    else {
        return Err(corrupt(
            "",
            stored.seq,
            "the ledger does not open with runStarted",
        ));
    };
    let mut run = create_run(
        run_id,
        plan.clone(),
        stored.ts_ms,
        workspace_id.clone(),
        chat_id.clone(),
    );
    run.last_seq = stored.seq;
    Ok(run)
}

/// Rebuilds a run from its whole ledger, oldest event first.
pub fn replay_events(events: &[StoredEvent]) -> Result<ResearchRun, ResearchError> {
    let (first, rest) = events
        .split_first()
        .ok_or_else(|| corrupt("", 0, "the ledger is empty"))?;
    let mut run = begin_run(first)?;
    for stored in rest {
        if stored.seq <= run.last_seq {
            return Err(corrupt(&run.id, stored.seq, "events out of order"));
        }
        apply_event(&mut run, stored)?;
    }
    Ok(run)
}
