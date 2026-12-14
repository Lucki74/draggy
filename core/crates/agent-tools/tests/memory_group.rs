//! `save_memory` against a temp database: the actions, the refusals, the gate that hides it, and same-scope saves
//! from several turns at once.

use std::path::PathBuf;
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use draggy_agent::agent_loop::{ToolContext, ToolRuntime};
use draggy_agent::auto_memory::{Memory, MemoryChange, MemoryScope, parse_stored};
use draggy_agent::resume::SearchStep;
use draggy_agent::task_manager::CancelSignal;
use draggy_agent_tools::memory::{
    ChatSearch, MemoryGroup, MemoryStore, MemoryWrite, MemoryWritten, SaveMemory,
    StorageMemoryStore, write_memories,
};
use draggy_agent_tools::{EnglishText, TextLookup, ToolRegistry};
use draggy_storage::{SearchHit, Storage};
use serde_json::{Value, json};

#[derive(Default)]
struct Ids(usize);

impl draggy_agent::agent_loop::IdSource for Ids {
    fn next_id(&mut self) -> String {
        self.0 += 1;
        format!("id-{}", self.0)
    }
}

#[derive(Default)]
struct Turn {
    steps: Vec<SearchStep>,
    ids: Ids,
    cancel: CancelSignal,
}

impl Turn {
    fn call(&mut self, registry: &mut ToolRegistry, args: Value) -> String {
        let mut ctx = ToolContext {
            steps: &mut self.steps,
            ids: &mut self.ids,
            cancel: &self.cancel,
            plan: None,
            images: Vec::new(),
            show: None,
        };
        registry.run("save_memory", &args, &mut ctx)
    }
}

struct NoChats;

impl ChatSearch for NoChats {
    fn search(&self, _query: &str) -> Vec<SearchHit> {
        Vec::new()
    }
}

fn temp_storage() -> (tempfile::TempDir, Arc<Storage>) {
    let data = tempfile::tempdir().expect("temp dir");
    let storage = Arc::new(Storage::open(data.path()).expect("storage"));
    (data, storage)
}

fn setup(store: impl MemoryStore + 'static) -> SaveMemory {
    SaveMemory {
        store: Box::new(store),
        workspace_id: Some("ws-1".to_owned()),
        project_root: Some(PathBuf::from("/projects/demo")),
        plan_mode: false,
    }
}

fn registry_with(save: SaveMemory) -> ToolRegistry {
    ToolRegistry::new().with_group(MemoryGroup::new(Box::new(NoChats), None).with_save_memory(save))
}

fn stored(storage: &Storage, key: &str) -> Vec<Memory> {
    let raw = storage.get_value(key).expect("read");
    parse_stored(raw.as_deref()).unwrap_or_default()
}

const SAVED_USER: &str = "TOOL RESULT (save_memory): Saved to user memories. The user can see and edit them in Settings, Memory.";

#[test]
fn save_memory_adds_lists_replaces_and_removes() {
    let (_data, storage) = temp_storage();
    let mut registry = registry_with(setup(StorageMemoryStore(Arc::clone(&storage))));
    let mut turn = Turn::default();

    assert_eq!(
        turn.call(&mut registry, json!({ "scope": "user", "action": "list" })),
        "TOOL RESULT (save_memory): No user memories yet."
    );
    let added = turn.call(
        &mut registry,
        json!({ "scope": "user", "action": "add", "title": "Plays jazz guitar", "text": "Ten <years>.", "topic": "Music" }),
    );
    assert_eq!(added, SAVED_USER);
    let step = turn.steps.last().expect("a step");
    assert_eq!(step.kind, "memory");
    assert_eq!(step.is_complete, Some(true));
    assert_eq!(
        step.content.as_deref(),
        Some(
            format!(
                "{} **user**: Plays jazz guitar",
                EnglishText.text("savingMemory")
            )
            .as_str()
        )
    );

    let pages = stored(&storage, "memory.user");
    assert_eq!(pages.len(), 1);
    assert_eq!(
        (
            pages[0].id.as_str(),
            pages[0].body.as_str(),
            pages[0].topic.as_deref()
        ),
        ("m1", "Ten years.", Some("music"))
    );
    assert!(pages[0].updated > 0, "a save is dated");

    assert_eq!(
        turn.call(
            &mut registry,
            json!({ "scope": "user", "action": "replace", "id": " m1 ", "text": "Eleven years." })
        ),
        SAVED_USER
    );
    assert_eq!(
        turn.steps.last().and_then(|step| step.content.as_deref()),
        Some(format!("{} **user**: m1", EnglishText.text("savingMemory")).as_str())
    );
    assert_eq!(
        turn.call(&mut registry, json!({ "scope": "user", "action": "list" })),
        "TOOL RESULT (save_memory): All user memories, including any the prompt did not show:\n\n### [m1] Plays jazz guitar\nEleven years.\n(topic: music)"
    );

    assert_eq!(
        turn.call(
            &mut registry,
            json!({ "scope": "user", "action": "remove", "id": "m1" })
        ),
        SAVED_USER
    );
    assert!(stored(&storage, "memory.user").is_empty());
    assert_eq!(
        turn.call(
            &mut registry,
            json!({ "scope": "user", "action": "remove", "id": "m1" })
        ),
        "TOOL RESULT (save_memory): No memory with that id in this scope."
    );
}

#[test]
fn project_memories_go_under_the_workspace_key() {
    let (_data, storage) = temp_storage();
    let mut registry = registry_with(setup(StorageMemoryStore(Arc::clone(&storage))));
    let mut turn = Turn::default();
    assert_eq!(
        turn.call(&mut registry, json!({ "scope": "project", "action": "add", "title": "Uses pnpm", "text": "Not npm.", "topic": "tools" })),
        "TOOL RESULT (save_memory): Saved to project memories. The user can see and edit them in Settings, Memory."
    );
    let pages = stored(&storage, "memory.project.ws-1");
    assert_eq!(pages.len(), 1);
    assert_eq!(pages[0].topic, None, "project memories carry no topic");
    assert!(stored(&storage, "memory.user").is_empty());
}

#[test]
fn refusals_and_bad_calls_save_nothing() {
    let (_data, storage) = temp_storage();
    let mut registry = registry_with(setup(StorageMemoryStore(Arc::clone(&storage))));
    let mut turn = Turn::default();
    let fake_key = format!("{}{}", "gh", "p_abcdefghijklmnopqrstuv");
    assert_eq!(
        turn.call(
            &mut registry,
            json!({ "scope": "user", "action": "add", "title": "Key", "text": fake_key })
        ),
        "TOOL RESULT (save_memory): That looks like a secret. Memories must not hold passwords, keys or tokens."
    );
    assert_eq!(
        turn.call(&mut registry, json!({ "scope": "team", "action": "add" })),
        "TOOL RESULT (save_memory): Scope must be \"user\" or \"project\"."
    );
    assert_eq!(
        turn.call(
            &mut registry,
            json!({ "scope": "user", "action": "replace" })
        ),
        "TOOL RESULT (save_memory): Use action add with a title and text, or replace and remove with an id."
    );
    assert!(stored(&storage, "memory.user").is_empty());
}

#[test]
fn plan_mode_saves_nothing() {
    let (_data, storage) = temp_storage();
    let mut save = setup(StorageMemoryStore(Arc::clone(&storage)));
    save.plan_mode = true;
    let mut registry = registry_with(save);
    let mut turn = Turn::default();
    assert_eq!(
        turn.call(
            &mut registry,
            json!({ "scope": "user", "action": "add", "title": "A", "text": "a" })
        ),
        "TOOL RESULT (save_memory): Plan mode does not save memories. Say what to save instead."
    );
    assert!(turn.steps.is_empty());
    assert!(stored(&storage, "memory.user").is_empty());
}

#[test]
fn project_memories_need_an_open_folder() {
    let (_data, storage) = temp_storage();
    let refusal = "TOOL RESULT (save_memory): Project memories need an open folder. Save a user memory instead.";
    for (workspace_id, project_root) in [
        (Some("ws-1".to_owned()), None),
        (None, Some(PathBuf::from("/projects/demo"))),
    ] {
        let mut registry = registry_with(SaveMemory {
            store: Box::new(StorageMemoryStore(Arc::clone(&storage))),
            workspace_id,
            project_root,
            plan_mode: false,
        });
        let mut turn = Turn::default();
        assert_eq!(
            turn.call(
                &mut registry,
                json!({ "scope": "project", "action": "list" })
            ),
            refusal
        );
        assert_eq!(
            turn.call(&mut registry, json!({ "scope": "user", "action": "list" })),
            "TOOL RESULT (save_memory): No user memories yet."
        );
    }
}

#[test]
fn save_memory_is_offered_only_with_a_store() {
    let names = |registry: &ToolRegistry| -> Vec<String> {
        registry
            .specs()
            .iter()
            .map(|spec| spec.name().to_owned())
            .collect()
    };
    let without = ToolRegistry::new().with_group(MemoryGroup::new(Box::new(NoChats), None));
    assert_eq!(names(&without), ["search_chats"]);

    let (_data, storage) = temp_storage();
    let with = registry_with(setup(StorageMemoryStore(storage)));
    assert_eq!(names(&with), ["save_memory", "search_chats"]);
}

/// The database store, with a pause after each read, so unserialised saves would overwrite each other.
struct SlowStore(StorageMemoryStore);

impl MemoryStore for SlowStore {
    fn load(&self, key: &str) -> Result<Option<Vec<Memory>>, String> {
        let memories = self.0.load(key);
        thread::sleep(Duration::from_millis(20));
        memories
    }

    fn save(&self, key: &str, memories: &[Memory]) -> bool {
        self.0.save(key, memories)
    }
}

#[test]
fn concurrent_saves_to_one_scope_keep_every_page() {
    let (_data, storage) = temp_storage();
    let turns: Vec<_> = (0..6)
        .map(|index| {
            let storage = Arc::clone(&storage);
            thread::spawn(move || {
                let mut registry = registry_with(setup(SlowStore(StorageMemoryStore(storage))));
                let title = format!("Fact {index}");
                Turn::default().call(
                    &mut registry,
                    json!({ "scope": "project", "action": "add", "title": title, "text": "x" }),
                )
            })
        })
        .collect();
    for turn in turns {
        assert!(
            turn.join()
                .expect("turn")
                .starts_with("TOOL RESULT (save_memory): Saved")
        );
    }

    let pages = stored(&storage, "memory.project.ws-1");
    let mut ids: Vec<&str> = pages.iter().map(|page| page.id.as_str()).collect();
    ids.sort_unstable();
    assert_eq!(ids, ["m1", "m2", "m3", "m4", "m5", "m6"]);
}

#[test]
fn the_memory_tab_and_a_turn_writing_one_scope_keep_both_edits() {
    let (_data, storage) = temp_storage();
    let tab_storage = Arc::clone(&storage);
    let tab = thread::spawn(move || {
        let store = SlowStore(StorageMemoryStore(tab_storage));
        let change = MemoryWrite::Change(MemoryChange::Add {
            title: "From the tab".to_owned(),
            body: "x".to_owned(),
            topic: None,
        });
        write_memories(&store, "memory.user", MemoryScope::User, &change, 1)
    });
    let mut registry = registry_with(setup(SlowStore(StorageMemoryStore(Arc::clone(&storage)))));
    let said = Turn::default().call(
        &mut registry,
        json!({ "scope": "user", "action": "add", "title": "From the turn", "text": "y" }),
    );
    assert!(
        said.starts_with("TOOL RESULT (save_memory): Saved"),
        "{said}"
    );
    assert!(matches!(tab.join().expect("tab"), MemoryWritten::Saved(_)));
    let mut titles: Vec<String> = stored(&storage, "memory.user")
        .into_iter()
        .map(|page| page.title)
        .collect();
    titles.sort_unstable();
    assert_eq!(titles, ["From the tab", "From the turn"]);
}

fn page(id: &str, title: &str) -> Memory {
    Memory {
        id: id.to_owned(),
        title: title.to_owned(),
        body: title.to_owned(),
        updated: 0,
        topic: None,
        extra: serde_json::Map::new(),
    }
}

#[test]
fn a_seed_writes_only_a_scope_that_has_no_row() {
    let (_data, storage) = temp_storage();
    let store = StorageMemoryStore(Arc::clone(&storage));
    let seed = MemoryWrite::Seed(vec![page("m1", "Old note")]);
    let first = write_memories(&store, "memory.user", MemoryScope::User, &seed, 1);
    assert_eq!(first, MemoryWritten::Saved(vec![page("m1", "Old note")]));
    let remove = MemoryWrite::Change(MemoryChange::Remove {
        id: "m1".to_owned(),
    });
    write_memories(&store, "memory.user", MemoryScope::User, &remove, 2);
    // The person removed every page: the old notes must not come back.
    let again = write_memories(&store, "memory.user", MemoryScope::User, &seed, 3);
    assert_eq!(again, MemoryWritten::Unchanged(Vec::new()));
    assert!(stored(&storage, "memory.user").is_empty());
}

/// A database that cannot be read.
struct Unreadable;

impl MemoryStore for Unreadable {
    fn load(&self, _key: &str) -> Result<Option<Vec<Memory>>, String> {
        Err("database is locked".to_owned())
    }

    fn save(&self, _key: &str, _memories: &[Memory]) -> bool {
        panic!("an unreadable list was overwritten")
    }
}

#[test]
fn a_list_that_cannot_be_read_is_never_overwritten() {
    let change = MemoryWrite::Change(MemoryChange::Add {
        title: "New".to_owned(),
        body: "x".to_owned(),
        topic: None,
    });
    let written = write_memories(&Unreadable, "memory.user", MemoryScope::User, &change, 1);
    assert_eq!(written, MemoryWritten::Failed);
    let mut registry = registry_with(setup(Unreadable));
    let said = Turn::default().call(
        &mut registry,
        json!({ "scope": "user", "action": "add", "title": "New", "text": "x" }),
    );
    assert_eq!(
        said,
        "TOOL RESULT (save_memory): The memory could not be saved. Tell the user."
    );
}

#[test]
fn a_field_a_later_build_stored_survives_a_change_to_another_page() {
    let (_data, storage) = temp_storage();
    let row = json!([
        { "id": "m1", "title": "Lives in Lyon", "body": "Since 2020.", "updated": 1, "pinned": true },
    ]);
    storage
        .set_value("memory.user", &row.to_string())
        .expect("stored");
    let store = StorageMemoryStore(Arc::clone(&storage));
    let add = MemoryWrite::Change(MemoryChange::Add {
        title: "Has a cat".to_owned(),
        body: "Named Miso.".to_owned(),
        topic: None,
    });
    assert!(matches!(
        write_memories(&store, "memory.user", MemoryScope::User, &add, 2),
        MemoryWritten::Saved(_)
    ));
    let raw: Value = serde_json::from_str(
        &storage
            .get_value("memory.user")
            .expect("read")
            .expect("row"),
    )
    .expect("json");
    assert_eq!(raw[0]["pinned"], json!(true), "{raw}");
}
