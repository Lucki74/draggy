//! The wire shapes of a research run, camelCase like `app/src/research/run.ts` and `runView.ts`.

use serde::{Deserialize, Serialize};

#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Depth {
    Quick,
    #[default]
    Standard,
    Deep,
}

impl Depth {
    pub const ALL: [Depth; 3] = [Depth::Quick, Depth::Standard, Depth::Deep];

    pub fn as_str(self) -> &'static str {
        match self {
            Depth::Quick => "quick",
            Depth::Standard => "standard",
            Depth::Deep => "deep",
        }
    }

    pub fn parse(text: &str) -> Option<Depth> {
        Depth::ALL.into_iter().find(|depth| depth.as_str() == text)
    }

    pub fn spec(self) -> DepthSpec {
        match self {
            Depth::Quick => DepthSpec {
                wall_ms: 2 * 60_000,
                tool_calls: 20,
                min_questions: 2,
                max_questions: 3,
                target_sources: 6,
                notes_per_question: 1,
                max_sources: 12,
                max_queries: 10,
            },
            Depth::Standard => DepthSpec {
                wall_ms: 10 * 60_000,
                tool_calls: 80,
                min_questions: 4,
                max_questions: 6,
                target_sources: 20,
                notes_per_question: 2,
                max_sources: 40,
                max_queries: 40,
            },
            Depth::Deep => DepthSpec {
                wall_ms: 30 * 60_000,
                tool_calls: 200,
                min_questions: 6,
                max_questions: 8,
                target_sources: 25,
                notes_per_question: 2,
                max_sources: 50,
                max_queries: 100,
            },
        }
    }

    /// Brings a depth down to the highest the user allows. An unknown limit allows everything.
    pub fn clamp(self, max: Option<&str>) -> Depth {
        match max.and_then(Depth::parse) {
            Some(limit) if self > limit => limit,
            _ => self,
        }
    }
}

/// The limits of one depth. All but `max_queries`, a Rust-only hard stop, match `DEPTHS` in `run.ts`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DepthSpec {
    pub wall_ms: i64,
    pub tool_calls: u32,
    pub min_questions: usize,
    pub max_questions: usize,
    pub target_sources: usize,
    pub notes_per_question: usize,
    pub max_sources: usize,
    pub max_queries: usize,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceKind {
    #[default]
    Web,
    Papers,
    Wiki,
    Code,
}

impl SourceKind {
    pub const ALL: [SourceKind; 4] = [
        SourceKind::Web,
        SourceKind::Papers,
        SourceKind::Wiki,
        SourceKind::Code,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            SourceKind::Web => "web",
            SourceKind::Papers => "papers",
            SourceKind::Wiki => "wiki",
            SourceKind::Code => "code",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceStatus {
    Reading,
    Read,
    Skipped,
    Blocked,
    Failed,
}

impl SourceStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SourceStatus::Reading => "reading",
            SourceStatus::Read => "read",
            SourceStatus::Skipped => "skipped",
            SourceStatus::Blocked => "blocked",
            SourceStatus::Failed => "failed",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoteConfidence {
    Confirmed,
    #[default]
    SingleSource,
    Disputed,
}

impl NoteConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            NoteConfidence::Confirmed => "confirmed",
            NoteConfidence::SingleSource => "single_source",
            NoteConfidence::Disputed => "disputed",
        }
    }

    pub fn parse(text: &str) -> Option<NoteConfidence> {
        [
            NoteConfidence::Confirmed,
            NoteConfidence::SingleSource,
            NoteConfidence::Disputed,
        ]
        .into_iter()
        .find(|confidence| confidence.as_str() == text)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RunStatus {
    Planning,
    Gathering,
    Verifying,
    Writing,
    Done,
    Cancelled,
}

impl RunStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            RunStatus::Planning => "planning",
            RunStatus::Gathering => "gathering",
            RunStatus::Verifying => "verifying",
            RunStatus::Writing => "writing",
            RunStatus::Done => "done",
            RunStatus::Cancelled => "cancelled",
        }
    }

    pub fn is_settled(self) -> bool {
        matches!(self, RunStatus::Done | RunStatus::Cancelled)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    Budget,
    Dry,
    Covered,
    SourceCap,
    QueryCap,
    Finished,
    Cancelled,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchPlan {
    pub question: String,
    pub sub_questions: Vec<String>,
    /// A one or two word label per sub-question, for the coverage row.
    #[serde(default)]
    pub topics: Vec<String>,
    pub depth: Depth,
    pub sources: Vec<SourceKind>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchSource {
    /// `s1`, `s2` once read; `p1`, `p2` while a page is only being opened or failed.
    pub id: String,
    pub url: String,
    /// The TypeScript `key`: the URL without tracking parameters, fragment or trailing slash.
    pub canonical_url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    #[serde(default)]
    pub kind: SourceKind,
    pub status: SourceStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_hash: Option<String>,
    /// The open-access service whose copy was read in place of `url`, when the page was rescued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oa_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rescued_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchNote {
    pub id: String,
    pub sub_question: usize,
    pub claim: String,
    pub quote: String,
    pub source_id: String,
    pub confidence: NoteConfidence,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    /// Notes this one was recorded as contradicting.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contradicts: Vec<String>,
    /// An older note this one replaces, which settles any contradiction the older note was in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub supersedes: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Contradiction {
    pub id: String,
    pub note_ids: [String; 2],
    pub summary: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueryEntry {
    pub query: String,
    pub key: String,
    pub kind: SourceKind,
    pub urls: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub elapsed_ms: i64,
    pub wall_ms: i64,
    pub calls_used: u32,
    pub call_limit: u32,
    /// The larger of the time share and the call share used, 0 to 1 and beyond.
    pub used: f64,
    pub wrap: bool,
    pub over: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubQuestionCoverage {
    pub sub_question: usize,
    pub text: String,
    pub topic: String,
    pub notes: usize,
    pub enough: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRun {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chat_id: Option<String>,
    pub plan: ResearchPlan,
    pub status: RunStatus,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// How long the run had been open since approval at its last event. Only this counts against the budget.
    #[serde(default)]
    pub open_ms: i64,
    pub tool_calls: u32,
    pub sources: Vec<ResearchSource>,
    pub notes: Vec<ResearchNote>,
    pub queries: Vec<QueryEntry>,
    pub contacted_hosts: Vec<String>,
    pub dry_streak: u32,
    pub notes_at_last_search: usize,
    pub reads_at_last_search: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stop_reason: Option<StopReason>,
    #[serde(default)]
    pub contradictions: Vec<Contradiction>,
    /// Times a model that answered mid-run was sent back to gather.
    #[serde(default)]
    pub gather_nudges: u32,
    /// Whether the one early finish with no notes was already turned back.
    #[serde(default)]
    pub finish_refused: bool,
    /// Times a finish was held for empty sub-questions.
    #[serde(default)]
    pub finish_held: u32,
    /// The ledger seq this state was built up to.
    #[serde(default)]
    pub last_seq: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_ref: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunViewSource {
    pub id: String,
    pub url: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub site: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub published: Option<String>,
    pub status: SourceStatus,
    /// The open-access service whose copy was read in place of `url`, when the page was rescued.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oa_provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rescued_url: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunViewNote {
    pub id: String,
    pub source_id: String,
    pub quote: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verified: Option<bool>,
    /// 1-based; absent in chats saved before notes carried it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_question: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunViewQuestion {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub notes: usize,
}

/// The part of a run the screen draws, as `toRunView` in `runView.ts` builds it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResearchRunView {
    pub id: String,
    pub depth: Depth,
    /// Moved forward by the time the run was closed or the computer slept, so the time since then is time spent.
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    pub wall_ms: i64,
    /// True while the model may still search; false once Stop was pressed or the report is being written.
    pub gathering: bool,
    pub questions: Vec<RunViewQuestion>,
    pub sources: Vec<RunViewSource>,
    pub notes: Vec<RunViewNote>,
    pub hosts: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub contradictions: Vec<Contradiction>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResolvedCitation {
    /// The number shown on the chip: the source's place in the list of sources that have notes.
    pub n: usize,
    pub source: RunViewSource,
    pub quote: String,
    pub verified: bool,
}
