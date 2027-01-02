//! draggy-research: the research run of `app/src/research` as a pure state machine with a resumable event ledger.
//! IO stays behind the traits in [`ports`], so a run can be driven, replayed and tested without a network or model.

pub mod citations;
pub mod events;
pub mod machine;
pub mod normalize;
pub mod passages;
pub mod ports;
pub mod receipts;
pub mod session;
pub mod store;
pub mod types;
pub mod web_marks;

/// Why a research call failed. Refusals the model can fix come back as text, not as these.
#[derive(Debug, thiserror::Error)]
pub enum ResearchError {
    #[error(transparent)]
    Storage(#[from] draggy_storage::StorageError),
    #[error("research JSON could not be read: {0}")]
    Json(#[from] serde_json::Error),
    #[error("a run cannot move from {from:?} to {to:?}")]
    InvalidTransition {
        from: types::RunStatus,
        to: types::RunStatus,
    },
    #[error("no research run {0}")]
    RunNotFound(String),
    #[error("the ledger of run {run_id} is damaged at seq {seq}: {reason}")]
    CorruptLedger {
        run_id: String,
        seq: i64,
        reason: String,
    },
    #[error("web: {0}")]
    Web(String),
    #[error("model: {0}")]
    Model(String),
}
