//! A run whose chat is deleted while it still works writes nothing back.

use std::cell::Cell;
use std::sync::Arc;

use draggy_research::ResearchError;
use draggy_research::ports::{ManualClock, ResearchStore};
use draggy_research::session::ResearchSession;
use draggy_research::store::SqliteResearchStore;
use draggy_research::types::{Depth, ResearchPlan, SourceKind};
use draggy_storage::{ResearchEventRow, RunHeaderSave, RunSave, Storage};

type Delete = fn(&Storage);

const DELETES: [Delete; 2] = [
    |storage| storage.delete_chat("chat-1").expect("deletes"),
    |storage| storage.clear_chats().expect("clears"),
];

fn plan() -> ResearchPlan {
    ResearchPlan {
        question: "Why is the sky blue?".into(),
        sub_questions: vec!["Scattering".into()],
        topics: vec!["Scattering".into()],
        depth: Depth::Quick,
        sources: vec![SourceKind::Web],
    }
}

fn save_chat(storage: &Storage, id: &str) {
    let chat = serde_json::from_value(serde_json::json!({
        "id": id, "title": id, "updatedAt": 1,
        "messages": [{"id": "m", "role": "user", "content": "Why is the sky blue?"}],
    }))
    .expect("a chat");
    storage.save_chat(&chat).expect("saves");
}

fn runs(storage: &Storage) -> usize {
    storage.list_research_runs(None, 10).expect("lists").len()
}

/// Deletes the chat right before the run's `at`th whole save or header, after the event ahead of it was kept.
struct DeletedBetween {
    inner: SqliteResearchStore<Arc<Storage>>,
    storage: Arc<Storage>,
    delete: Delete,
    at: Cell<usize>,
}

impl DeletedBetween {
    fn step(&self) {
        let left = self.at.get();
        if left == 1 {
            (self.delete)(&self.storage);
        }
        self.at.set(left.saturating_sub(1));
    }
}

impl ResearchStore for DeletedBetween {
    fn upsert_run_header(&self, header: &RunHeaderSave) -> Result<(), ResearchError> {
        self.step();
        self.inner.upsert_run_header(header)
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
        self.inner
            .append_event(run_id, ts_ms, kind, payload_json, snapshot, status_update)
    }

    fn load_events(&self, run_id: &str) -> Result<Vec<ResearchEventRow>, ResearchError> {
        self.inner.load_events(run_id)
    }

    fn snapshot_text(&self, hash: &str) -> Result<Option<String>, ResearchError> {
        self.inner.snapshot_text(hash)
    }

    fn save_run(&self, run: &RunSave) -> Result<(), ResearchError> {
        self.step();
        self.inner.save_run(run)
    }
}

#[test]
fn a_run_goes_with_its_chat_whichever_write_the_delete_meets() {
    // The header at the start, the header after the approval, the library save at the end.
    for delete in DELETES {
        for at in 1..=3 {
            let dir = tempfile::tempdir().expect("temp dir");
            let storage = Arc::new(Storage::open(dir.path()).expect("open"));
            save_chat(&storage, "chat-1");
            let store = DeletedBetween {
                inner: SqliteResearchStore::new(Arc::clone(&storage)),
                storage: Arc::clone(&storage),
                delete,
                at: Cell::new(at),
            };
            let clock = ManualClock::new(1_000);
            if let Ok(mut session) =
                ResearchSession::start(store, clock, "run-1", plan(), None, Some("chat-1".into()))
            {
                let _ = session.approve_plan(None);
                let _ = session.cancel();
            }
            assert_eq!(runs(&storage), 0, "write {at}");
        }
    }
}

#[test]
fn a_run_cannot_go_on_once_its_chat_is_deleted() {
    for delete in DELETES {
        let dir = tempfile::tempdir().expect("temp dir");
        let storage = Storage::open(dir.path()).expect("open");
        save_chat(&storage, "chat-1");
        let mut session = ResearchSession::start(
            SqliteResearchStore::new(&storage),
            ManualClock::new(1_000),
            "run-1",
            plan(),
            None,
            Some("chat-1".into()),
        )
        .expect("starts");
        session.approve_plan(None).expect("approves");
        delete(&storage);
        assert!(session.spend_call().is_err());
        assert!(session.cancel().is_err());
        assert_eq!(runs(&storage), 0);
    }
}
