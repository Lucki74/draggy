//! [`ResearchStore`] over the SQLite library, and an in-memory one for tests.

use std::collections::HashMap;
use std::ops::Deref;
use std::sync::{Arc, Mutex, PoisonError};

use draggy_storage::{ResearchEventRow, RunHeaderSave, RunSave, Storage, hash_text};

use crate::ResearchError;
use crate::ports::ResearchStore;

/// The ledger in `draggy.db`, through a borrowed or shared [`Storage`].
pub struct SqliteResearchStore<P: Deref<Target = Storage>> {
    storage: P,
}

/// The store a long-lived session holds, sharing the app's open database.
pub type OwnedSqliteResearchStore = SqliteResearchStore<Arc<Storage>>;

impl<P: Deref<Target = Storage>> SqliteResearchStore<P> {
    pub fn new(storage: P) -> Self {
        Self { storage }
    }
}

impl<P: Deref<Target = Storage>> ResearchStore for SqliteResearchStore<P> {
    fn upsert_run_header(&self, header: &RunHeaderSave) -> Result<(), ResearchError> {
        Ok(self.storage.upsert_research_run_header(header)?)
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
        Ok(self.storage.append_research_event(
            run_id,
            ts_ms,
            kind,
            payload_json,
            snapshot,
            status_update,
        )?)
    }

    fn load_events(&self, run_id: &str) -> Result<Vec<ResearchEventRow>, ResearchError> {
        Ok(self.storage.load_research_events(run_id, None)?)
    }

    fn snapshot_text(&self, hash: &str) -> Result<Option<String>, ResearchError> {
        Ok(self
            .storage
            .research_snapshot(hash)?
            .map(|(markdown, _)| markdown))
    }

    fn save_run(&self, run: &RunSave) -> Result<(), ResearchError> {
        Ok(self.storage.save_research_run(run)?)
    }
}

#[derive(Default)]
struct Memory {
    headers: HashMap<String, RunHeaderSave>,
    events: Vec<ResearchEventRow>,
    snapshots: HashMap<String, String>,
    saved: HashMap<String, RunSave>,
}

/// Keeps everything in memory, for unit tests that do not need SQLite.
#[derive(Default)]
pub struct MemoryResearchStore {
    memory: Mutex<Memory>,
}

impl MemoryResearchStore {
    fn memory(&self) -> std::sync::MutexGuard<'_, Memory> {
        self.memory.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn header(&self, run_id: &str) -> Option<RunHeaderSave> {
        self.memory().headers.get(run_id).cloned()
    }

    pub fn saved_run(&self, run_id: &str) -> Option<RunSave> {
        self.memory().saved.get(run_id).cloned()
    }
}

impl ResearchStore for MemoryResearchStore {
    fn upsert_run_header(&self, header: &RunHeaderSave) -> Result<(), ResearchError> {
        self.memory()
            .headers
            .insert(header.id.clone(), header.clone());
        Ok(())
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
        let mut memory = self.memory();
        let snapshot_hash = snapshot.map(|(text, _)| {
            let hash = hash_text(text);
            memory.snapshots.insert(hash.clone(), text.to_owned());
            hash
        });
        if let Some((status, _)) = status_update
            && let Some(header) = memory.headers.get_mut(run_id)
        {
            status.clone_into(&mut header.status);
        }
        let seq = i64::try_from(memory.events.len()).unwrap_or(i64::MAX) + 1;
        memory.events.push(ResearchEventRow {
            seq,
            run_id: run_id.to_owned(),
            ts_ms,
            kind: kind.to_owned(),
            payload_json: payload_json.to_owned(),
            snapshot_hash,
        });
        Ok(seq)
    }

    fn load_events(&self, run_id: &str) -> Result<Vec<ResearchEventRow>, ResearchError> {
        Ok(self
            .memory()
            .events
            .iter()
            .filter(|row| row.run_id == run_id)
            .cloned()
            .collect())
    }

    fn snapshot_text(&self, hash: &str) -> Result<Option<String>, ResearchError> {
        Ok(self.memory().snapshots.get(hash).cloned())
    }

    fn save_run(&self, run: &RunSave) -> Result<(), ResearchError> {
        self.memory().saved.insert(run.id.clone(), run.clone());
        Ok(())
    }
}
