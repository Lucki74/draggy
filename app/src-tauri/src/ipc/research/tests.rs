use super::*;

/// The research DDL Electron-era builds wrote into library.db.
const LEGACY_SCHEMA: &str = "
      CREATE TABLE research_runs (id TEXT PRIMARY KEY, workspace_id TEXT, chat_id TEXT, question TEXT NOT NULL,
        depth TEXT NOT NULL, status TEXT NOT NULL, plan_json TEXT NOT NULL, started_at INTEGER NOT NULL,
        ended_at INTEGER, budget_used REAL NOT NULL DEFAULT 0, hosts_json TEXT NOT NULL DEFAULT '[]', report_ref TEXT);
      CREATE TABLE research_snapshots (hash TEXT PRIMARY KEY, markdown TEXT NOT NULL,
        metadata_json TEXT NOT NULL DEFAULT '{}');
      CREATE TABLE research_sources (id TEXT NOT NULL, run_id TEXT NOT NULL, url TEXT NOT NULL,
        canonical_url TEXT NOT NULL, title TEXT NOT NULL DEFAULT '', site TEXT, author TEXT, published TEXT,
        fetched_at INTEGER, status TEXT NOT NULL, snapshot_hash TEXT, PRIMARY KEY (run_id, id));
      CREATE TABLE research_notes (id TEXT NOT NULL, run_id TEXT NOT NULL, sub_question INTEGER NOT NULL,
        claim TEXT NOT NULL, quote TEXT NOT NULL, source_id TEXT NOT NULL, confidence TEXT NOT NULL,
        verified INTEGER NOT NULL DEFAULT 0, PRIMARY KEY (run_id, id));
    ";

fn legacy_library(dir: &Path) -> Vec<u8> {
    let path = dir.join("library.db");
    let conn = Connection::open(&path).expect("open library");
    conn.execute_batch(LEGACY_SCHEMA).expect("schema");
    conn.execute_batch(
            "INSERT INTO research_runs VALUES ('e1', 'default', 'chat-9', 'Why is the sky blue', 'deep', 'done',
               '{\"question\":\"Why is the sky blue\",\"subQuestions\":[\"Rayleigh scattering\"],\"depth\":\"deep\"}',
               5, 9, 0.25, '[\"example.org\"]', NULL);
             INSERT INTO research_snapshots VALUES ('h1', 'Rayleigh scattering makes the sky blue.', '{}');
             INSERT INTO research_sources VALUES ('s1', 'e1', 'https://example.org/sky', 'https://example.org/sky',
               'Sky', NULL, NULL, NULL, 7, 'read', 'h1');
             INSERT INTO research_notes VALUES ('n1', 'e1', 1, 'Scattering', 'Rayleigh scattering makes the sky blue.',
               's1', 'confirmed', 1);",
        )
        .expect("rows");
    drop(conn);
    std::fs::read(path).expect("bytes")
}

#[test]
fn library_runs_are_copied_once_and_library_db_is_left_untouched() {
    let dir = tempfile::tempdir().expect("temp dir");
    let before = legacy_library(dir.path());
    let storage = Storage::open(dir.path()).expect("open");

    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
    let run = storage
        .get_research_run("e1")
        .expect("get")
        .expect("copied");
    assert_eq!(run.summary.chat_id.as_deref(), Some("chat-9"));
    assert_eq!(run.summary.source_count, 1);
    assert_eq!(run.notes.len(), 1);
    assert!(run.notes[0].verified);
    let hash = run.sources[0].snapshot_hash.clone().expect("snapshot");
    assert_eq!(
        storage
            .research_snapshot(&hash)
            .expect("snapshot")
            .map(|(text, _)| text),
        Some("Rayleigh scattering makes the sky blue.".to_owned())
    );
    let hits = storage
        .search_research("rayleigh", None, 5)
        .expect("search");
    assert!(hits.iter().any(|hit| hit.kind == "source"), "{hits:?}");
    assert_eq!(
        saved_json(&run)["plan"]["subQuestions"][0],
        "Rayleigh scattering"
    );

    storage.remove_research_run("e1").expect("remove");
    assert_eq!(
        ensure_migrated(&storage, dir.path()),
        Ok(0),
        "the copy runs once"
    );
    assert!(storage.get_research_run("e1").expect("get").is_none());
    assert_eq!(
        std::fs::read(dir.path().join("library.db")).expect("bytes"),
        before
    );
}

#[test]
fn a_copy_stopped_halfway_finishes_without_overwriting_newer_runs() {
    let dir = tempfile::tempdir().expect("temp dir");
    legacy_library(dir.path());
    let storage = Storage::open(dir.path()).expect("open");
    let newer = RunSave {
        id: "e1".into(),
        question: "Newer".into(),
        depth: "quick".into(),
        status: "done".into(),
        plan_json: "{}".into(),
        hosts_json: "[]".into(),
        ..RunSave::default()
    };
    storage.save_research_run(&newer).expect("save");
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(0));
    let kept = storage.get_research_run("e1").expect("get").expect("run");
    assert_eq!(kept.summary.question, "Newer");
}

#[test]
fn no_library_db_only_marks_the_copy_done() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Storage::open(dir.path()).expect("open");
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(0));
    assert!(storage.get_value(LIBRARY_COPIED_KEY).expect("kv").is_some());
    assert!(!dir.path().join("library.db").exists());
}

#[test]
fn a_rebuild_that_keeps_the_runs_does_not_bring_back_a_deleted_one() {
    let dir = tempfile::tempdir().expect("temp dir");
    legacy_library(dir.path());
    let storage = Storage::open(dir.path()).expect("open");
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
    storage.remove_research_run("e1").expect("remove");
    drop(storage);

    let storage = crate::storage::rebuilt(dir.path(), None);
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(0));
    assert!(storage.get_research_run("e1").expect("get").is_none());
}

#[test]
fn a_rebuild_that_loses_the_runs_copies_them_from_library_db_again() {
    let dir = tempfile::tempdir().expect("temp dir");
    legacy_library(dir.path());
    let storage = Storage::open(dir.path()).expect("open");
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
    drop(storage);

    let storage = crate::storage::rebuilt(dir.path(), Some("research_runs"));
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
    assert!(storage.get_research_run("e1").expect("get").is_some());
}

#[test]
fn a_rebuild_that_loses_the_runs_brings_back_only_what_was_not_deleted() {
    let dir = tempfile::tempdir().expect("temp dir");
    legacy_library(dir.path());
    Connection::open(dir.path().join("library.db"))
        .and_then(|conn| {
            conn.execute_batch(
                "INSERT INTO research_runs SELECT 'e2', workspace_id, 'chat-10', question, depth, status, plan_json,
                   started_at, ended_at, budget_used, hosts_json, report_ref FROM research_runs",
            )
        })
        .expect("a second run");
    let storage = Storage::open(dir.path()).expect("open");
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(2));
    storage.remove_research_run("e1").expect("remove");
    let dropped = storage.drop_deleted_library_research(dir.path());
    assert_eq!(dropped.expect("sweep"), 1);
    drop(storage);

    let storage = crate::storage::rebuilt(dir.path(), Some("research_runs"));
    assert_eq!(ensure_migrated(&storage, dir.path()), Ok(1));
    assert!(storage.get_research_run("e1").expect("get").is_none());
    assert!(storage.get_research_run("e2").expect("get").is_some());
}

#[test]
fn a_renderer_record_round_trips_through_the_library() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Storage::open(dir.path()).expect("open");
    let record = json!({
        "id": "r1", "workspaceId": "default", "status": "done",
        "startedAt": 1000, "budgetUsed": 0.5, "contactedHosts": ["example.org"],
        "plan": { "question": "why is the sky blue", "depth": "quick", "subQuestions": ["rayleigh"] },
        "sources": [{
            "id": "s1", "url": "https://example.org/sky", "key": "https://example.org/sky",
            "title": "Sky", "status": "read", "text": "Rayleigh scattering explains it.",
            "metadata": { "lang": "en" }
        }],
        "notes": [{ "id": "n1", "subQuestion": 1, "claim": "scatter", "quote": "Rayleigh",
            "sourceId": "s1", "confidence": "confirmed", "verified": true }]
    });
    storage
        .save_research_run(&record_from_json(&record))
        .expect("save");
    let got = saved_json(&storage.get_research_run("r1").expect("get").expect("run"));
    assert_eq!(got["sourceCount"], 1);
    assert_eq!(got["plan"]["depth"], "quick");
    assert_eq!(got["contactedHosts"], json!(["example.org"]));
    assert_eq!(got["sources"][0]["canonicalUrl"], "https://example.org/sky");
    assert!(got["sources"][0].get("text").is_none());
    assert_eq!(got["notes"][0]["verified"], true);
    let hits = storage
        .search_research("rayleigh", None, 5)
        .expect("search");
    assert_eq!(hit_json(&hits[0])["runId"], "r1");
}

fn call(sessions: &Sessions, storage: &Arc<Storage>, op: Op, args: Value) -> Value {
    let args = args.as_array().cloned().unwrap_or_default();
    session_call(sessions, storage, op, &args)
        .unwrap_or_else(|error| panic!("{op:?}: {error}"))
        .0
}

const PAGE: &str = "The harbour bridge opened in 1932 after eight years of work. It carries eight lanes of traffic.";

#[test]
fn a_session_lives_through_its_channels_and_resumes_after_the_app_quits() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    let sessions = Sessions::default();
    let plan = json!({ "question": "When did the harbour bridge open?",
            "subQuestions": "Opening | When did it open?\nLanes | How many lanes?", "depth": "standard" });
    let started = call(
        &sessions,
        &storage,
        Op::Start,
        json!([{ "id": "run-1", "plan": plan, "chatId": "c1" }]),
    );
    assert_eq!(started["status"], "planning");
    let approved = call(&sessions, &storage, Op::Approve, json!(["run-1"]));
    assert_eq!(approved["status"], "gathering");
    assert_eq!(
        call(&sessions, &storage, Op::Spend, json!(["run-1"]))["stop"],
        false
    );
    call(
        &sessions,
        &storage,
        Op::RecordSearch,
        json!([
            "run-1",
            "harbour bridge",
            "web",
            ["https://example.org/bridge"]
        ]),
    );
    let repeat = call(
        &sessions,
        &storage,
        Op::RepeatSearch,
        json!(["run-1", "Harbour Bridge!", "web"]),
    );
    assert_eq!(repeat["urls"], json!(["https://example.org/bridge"]));
    call(
        &sessions,
        &storage,
        Op::RecordReading,
        json!(["run-1", "https://example.org/bridge"]),
    );
    let read = call(
        &sessions,
        &storage,
        Op::RecordRead,
        json!(["run-1", {
            "url": "https://example.org/bridge", "title": "Bridge", "text": PAGE, "ok": true,
            "oaProvider": "europepmc", "rescuedUrl": "https://europepmc.org/article/PMC/PMC1"
        }]),
    );
    assert_eq!(read["source"]["id"], "s1");
    assert_eq!(read["source"]["oaProvider"], "europepmc");
    assert!(
        read["run"]["hosts"]
            .as_array()
            .expect("hosts")
            .contains(&json!("europepmc.org"))
    );
    let note = call(
        &sessions,
        &storage,
        Op::AddNote,
        json!(["run-1", {
            "sub_question": 1, "claim": "It opened in 1932.",
            "quote": "The harbour bridge opened in 1932 after eight years of work.", "source_id": "s1" }]),
    );
    assert_eq!(note["note"]["id"], "n1");
    let rejected = call(
        &sessions,
        &storage,
        Op::AddNote,
        json!(["run-1", {
            "claim": "x", "quote": "Not on the page at all.", "source_id": "s1" }]),
    );
    assert!(
        rejected["rejected"]
            .as_str()
            .expect("why")
            .contains("not found")
    );

    // The app quits: the handles go, nothing is settled, and the run is offered for resuming.
    sessions.detach_all();
    let resumable = storage
        .list_resumable_research_runs(None, 10)
        .expect("list");
    assert_eq!(resumable[0].id, "run-1");
    let resumed = call(&sessions, &storage, Op::Resume, json!(["run-1"]));
    assert_eq!(resumed["status"], "gathering");
    assert_eq!(
        resumed["run"]["sources"][0]["rescuedUrl"],
        "https://europepmc.org/article/PMC/PMC1"
    );
    let second = call(
        &sessions,
        &storage,
        Op::AddNote,
        json!(["run-1", {
            "sub_question": 2, "claim": "Eight lanes.", "quote": "It carries eight lanes of traffic.", "source_id": "s1" }]),
    );
    assert_eq!(
        second["note"]["id"], "n2",
        "the page came back with the resume"
    );
    let contradiction = call(
        &sessions,
        &storage,
        Op::Contradiction,
        json!(["run-1", "n1", "n2", "Dates"]),
    );
    assert_eq!(contradiction["contradiction"]["id"], "c1");
    assert_eq!(contradiction["run"]["contradictions"][0]["id"], "c1");
    let found = call(
        &sessions,
        &storage,
        Op::SearchNotes,
        json!(["run-1", "lanes"]),
    );
    assert_eq!(found["notes"][0]["id"], "n2");
    let wire = call(
        &sessions,
        &storage,
        Op::PrepareWire,
        json!(["run-1", [
            { "role": "tool", "content": "TOOL RESULT (read_url):\nSource id: s1. Title: Bridge\n\nlong page text" }]]),
    );
    assert!(
        wire["wire"][0]["content"]
            .as_str()
            .expect("content")
            .contains("n1")
    );
    assert_eq!(
        call(&sessions, &storage, Op::Stop, json!(["run-1"]))["stopped"],
        true
    );
    let finished = call(&sessions, &storage, Op::Finish, json!(["run-1"]));
    assert_eq!(finished["outcome"], "ready");
    let done = call(
        &sessions,
        &storage,
        Op::Complete,
        json!(["run-1", "Opened in 1932 [n1], eight lanes [n2]."]),
    );
    assert_eq!(done["status"], "done");
    assert!(
        sessions.map().is_empty(),
        "a settled run lets go of its handle"
    );
    let saved = storage
        .get_research_run("run-1")
        .expect("get")
        .expect("run");
    assert_eq!(saved.summary.status, "done");
    assert!(
        storage
            .list_resumable_research_runs(None, 10)
            .expect("list")
            .is_empty()
    );
}

#[test]
fn cancelling_settles_the_run_and_an_unknown_run_is_an_error() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    let sessions = Sessions::default();
    let plan = json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" });
    call(
        &sessions,
        &storage,
        Op::Start,
        json!([{ "id": "run-2", "plan": plan }]),
    );
    call(&sessions, &storage, Op::Approve, json!(["run-2"]));
    assert_eq!(
        call(&sessions, &storage, Op::Cancel, json!(["run-2"]))["cancelled"],
        true
    );
    let runs = storage.list_research_runs(None, 10).expect("list");
    assert_eq!(runs[0].status, "cancelled");
    assert!(session_call(&sessions, &storage, Op::Spend, &[json!("nope")]).is_err());
    assert!(
        session_call(&sessions, &storage, Op::Start, &[json!({ "plan": {} })]).is_err(),
        "a plan without a question starts nothing"
    );
}

#[test]
fn every_session_channel_is_registered() {
    let channels = Registry::build().channels();
    for (channel, _) in SESSION_CHANNELS {
        assert!(channels.contains(&channel), "{channel}");
    }
    assert!(channels.contains(&"research:resumable"));
    assert!(channels.contains(&"research:session:ready"));
}

#[test]
fn ready_answers_for_the_store_a_run_would_use_and_writes_no_run() {
    let ready = |db: &crate::storage::Db| {
        db.handle()
            .is_some_and(|storage| store_ready(&storage).is_ok())
    };
    let dir = tempfile::tempdir().expect("temp dir");
    let db = crate::storage::Db::open(dir.path(), &crate::storage::test_diag(dir.path()));
    assert!(ready(&db));
    let storage = db.handle().expect("open");
    assert!(
        storage
            .list_research_runs(None, 10)
            .expect("list")
            .is_empty()
    );
    db.close();
    assert!(!ready(&db), "a closed store takes no run");

    let file = dir.path().join("not-a-folder");
    std::fs::write(&file, b"").expect("file");
    let unopened = crate::storage::Db::open(&file, &crate::storage::test_diag(dir.path()));
    assert!(!ready(&unopened), "a store that never opened takes no run");
}

/// A run a turn started and approved, in a slot the turn holds, as the research group keeps it.
fn turn_run(storage: &Arc<Storage>, id: &str) -> LiveSlot {
    let plan = read_plan(&json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" }))
        .expect("plan");
    let mut session = ResearchSession::start(
        SqliteResearchStore::new(Arc::clone(storage)),
        SystemClock,
        id,
        plan,
        None,
        Some("chat-1".to_owned()),
    )
    .expect("started");
    session.approve_plan(None).expect("approved");
    Arc::new(Mutex::new(Some(session)))
}

fn status(slot: &LiveSlot) -> Option<draggy_research::types::RunStatus> {
    slot.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_ref()
        .map(|session| session.run().status)
}

#[test]
fn a_window_that_names_no_project_is_offered_every_interrupted_run() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    drop(turn_run(&storage, "run-left"));
    // After a restart nothing is live; the banner and the library call with no project, which arrives as null.
    let sessions = Sessions::default();
    for args in [vec![Value::Null], Vec::new()] {
        let workspace = workspace_arg(&args);
        let offered = resumable_runs(&sessions, &storage, workspace.as_deref()).expect("resumable");
        assert_eq!(offered.len(), 1, "{args:?}");
        assert_eq!(offered[0]["id"], "run-left");
        let listed = storage
            .list_research_runs(workspace.as_deref(), LIST_LIMIT)
            .expect("list");
        assert_eq!(listed.len(), 1, "{args:?}");
    }
    assert_eq!(workspace_arg(&[json!("ws-1")]).as_deref(), Some("ws-1"));
}

#[test]
fn the_cards_stop_acts_on_the_run_a_turn_holds() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    let sessions = Sessions::default();
    let slot = turn_run(&storage, "run-core");
    sessions.adopt("run-core", &slot);
    assert_eq!(
        call(&sessions, &storage, Op::Stop, json!(["run-core"]))["stopped"],
        json!(true)
    );
    // One session: the turn's own copy changed, and the channels did not rebuild a second from the ledger.
    assert_eq!(
        status(&slot),
        Some(draggy_research::types::RunStatus::Writing)
    );
    let found = sessions.get_or_resume(&storage, "run-core").expect("live");
    assert!(Arc::ptr_eq(&found, &slot));
}

#[test]
fn a_turns_live_run_is_not_offered_for_resuming_until_the_turn_lets_it_go() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    let sessions = Sessions::default();
    let slot = turn_run(&storage, "run-core");
    sessions.adopt("run-core", &slot);
    let listed = || {
        resumable_runs(&sessions, &storage, None)
            .expect("resumable")
            .len()
    };
    assert_eq!(listed(), 0);
    *slot.lock().unwrap_or_else(PoisonError::into_inner) = None;
    assert_eq!(listed(), 1);
}

#[test]
fn a_resumed_turn_carries_on_only_a_run_that_can_go_on() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    let sessions = Sessions::default();
    // The app quit during these runs: only their ledgers are left.
    drop(turn_run(&storage, "run-open"));
    let settled = turn_run(&storage, "run-done");
    settled
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .as_mut()
        .expect("run")
        .cancel()
        .expect("cancelled");
    drop(settled);
    let plan = json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" });
    call(
        &sessions,
        &storage,
        Op::Start,
        json!([{ "id": "run-planning", "plan": plan }]),
    );
    sessions.detach_all();

    let (slot, prompt) = resumed(&sessions, &storage, "run-open").expect("carried on");
    assert!(prompt.contains("Search and read"), "{prompt}");
    assert!(Arc::ptr_eq(
        &sessions.get_or_resume(&storage, "run-open").expect("live"),
        &slot
    ));
    for run_id in ["run-done", "run-planning", "run-unknown"] {
        assert!(resumed(&sessions, &storage, run_id).is_none(), "{run_id}");
        assert!(!sessions.contains(run_id), "{run_id}");
    }
}

#[test]
fn duplicate_start_is_refused_and_resumable_skips_live_runs() {
    let dir = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(dir.path()).expect("open"));
    let sessions = Sessions::default();
    let plan = json!({ "question": "Q?", "subQuestions": "A | a?", "depth": "quick" });
    call(
        &sessions,
        &storage,
        Op::Start,
        json!([{ "id": "run-dup", "plan": plan }]),
    );
    assert!(
        session_call(
            &sessions,
            &storage,
            Op::Start,
            &[json!({ "id": "run-dup", "plan": plan })]
        )
        .is_err(),
        "a live run id cannot be overwritten"
    );
    assert!(
        resumable_runs(&sessions, &storage, None)
            .expect("resumable")
            .is_empty(),
        "a live run is not offered for resuming"
    );
    sessions.detach_all();
    assert_eq!(
        resumable_runs(&sessions, &storage, None)
            .expect("resumable")
            .len(),
        1,
        "once detached the run is offered for resuming"
    );
    assert!(
        session_call(
            &sessions,
            &storage,
            Op::Start,
            &[json!({ "id": "run-dup", "plan": plan })]
        )
        .is_err(),
        "an existing detached run id cannot be overwritten"
    );
}

#[test]
fn legacy_reads_tolerate_a_library_without_research_tables() {
    let conn = Connection::open_in_memory().expect("open");
    assert!(legacy_runs(&conn).expect("runs").is_empty());
}
