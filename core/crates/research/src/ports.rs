//! What a research session needs from outside: a clock, a store for its ledger, and, for `drive_run`, a web
//! and a model. Each is a trait so tests can script them.

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use draggy_storage::{ResearchEventRow, RunHeaderSave, RunSave};

use crate::ResearchError;
use crate::machine::NoteInput;
use crate::types::SourceKind;

pub trait Clock {
    /// The date and time.
    fn now_ms(&self) -> i64;

    /// Time from any fixed start that stands still while the computer sleeps and that nobody can set back.
    fn awake_ms(&self) -> i64;
}

/// A clock tests move by hand. Clones share one time, so a test keeps a handle to the session's clock.
#[derive(Clone, Debug, Default)]
pub struct ManualClock {
    now: Arc<AtomicI64>,
    awake: Arc<AtomicI64>,
}

impl ManualClock {
    pub fn new(now_ms: i64) -> ManualClock {
        ManualClock {
            now: Arc::new(AtomicI64::new(now_ms)),
            awake: Arc::default(),
        }
    }

    /// Moves the date alone, as setting the clock does, or a sleep.
    pub fn set(&self, now_ms: i64) {
        self.now.store(now_ms, Ordering::SeqCst);
    }

    pub fn advance(&self, by_ms: i64) {
        self.now.fetch_add(by_ms, Ordering::SeqCst);
        self.awake.fetch_add(by_ms, Ordering::SeqCst);
    }
}

impl Clock for ManualClock {
    fn now_ms(&self) -> i64 {
        self.now.load(Ordering::SeqCst)
    }

    fn awake_ms(&self) -> i64 {
        self.awake.load(Ordering::SeqCst)
    }
}

/// Where a session keeps its run row, its ledger, page snapshots and the finished library record.
pub trait ResearchStore {
    fn upsert_run_header(&self, header: &RunHeaderSave) -> Result<(), ResearchError>;

    /// Appends one event atomically with its snapshot (page text, metadata JSON) and status change.
    fn append_event(
        &self,
        run_id: &str,
        ts_ms: i64,
        kind: &str,
        payload_json: &str,
        snapshot: Option<(&str, &str)>,
        status_update: Option<(&str, Option<i64>)>,
    ) -> Result<i64, ResearchError>;

    fn load_events(&self, run_id: &str) -> Result<Vec<ResearchEventRow>, ResearchError>;

    /// The page text stored under a snapshot hash.
    fn snapshot_text(&self, hash: &str) -> Result<Option<String>, ResearchError>;

    fn save_run(&self, run: &RunSave) -> Result<(), ResearchError>;
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebHit {
    pub url: String,
    pub title: String,
    pub snippet: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WebPage {
    pub url: String,
    pub title: Option<String>,
    pub text: String,
    pub site: Option<String>,
    pub published: Option<String>,
    pub author: Option<String>,
}

/// Search and page reads. Errors are text, since a failed read becomes a failed source, not a failed run.
pub trait ResearchWeb {
    fn search(&mut self, query: &str, kind: SourceKind) -> Result<Vec<WebHit>, String>;
    fn read(&mut self, url: &str) -> Result<WebPage, String>;
}

/// One step a model takes in `drive_run`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelAction {
    Search { query: String, kind: SourceKind },
    Read { url: String },
    AddNote(NoteInput),
    Finish,
    Report(String),
}

pub trait ResearchModel {
    /// The next step, given the text the last step returned.
    fn next_action(&mut self, last_result: &str) -> Result<ModelAction, String>;
}

impl<T: ResearchStore + ?Sized> ResearchStore for &T {
    fn upsert_run_header(&self, header: &RunHeaderSave) -> Result<(), ResearchError> {
        (**self).upsert_run_header(header)
    }

    fn append_event(
        &self,
        run_id: &str,
        ts_ms: i64,
        kind: &str,
        payload_json: &str,
        snapshot: Option<(&str, &str)>,
        status_update: Option<(&str, Option<i64>)>,
    ) -> Result<i64, ResearchError> {
        (**self).append_event(run_id, ts_ms, kind, payload_json, snapshot, status_update)
    }

    fn load_events(&self, run_id: &str) -> Result<Vec<ResearchEventRow>, ResearchError> {
        (**self).load_events(run_id)
    }

    fn snapshot_text(&self, hash: &str) -> Result<Option<String>, ResearchError> {
        (**self).snapshot_text(hash)
    }

    fn save_run(&self, run: &RunSave) -> Result<(), ResearchError> {
        (**self).save_run(run)
    }
}
