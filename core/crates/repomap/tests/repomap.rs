use std::fs;
use std::path::Path;

use draggy_repomap::{Embedder, Focus, RepoIndex};

fn write(root: &Path, path: &str, text: &str) {
    let full = root.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "src/session.rs",
        "pub struct Session;\n\npub fn open_session() -> Session {\n    Session\n}\n",
    );
    write(
        root,
        "src/billing.rs",
        "pub fn charge_card(cents: u32) -> bool {\n    cents > 0\n}\n",
    );
    write(
        root,
        "src/main.rs",
        "fn main() {\n    let s = open_session();\n    let t = open_session();\n    charge_card(3);\n}\n",
    );
    write(
        root,
        "web/app.ts",
        "export function renderInvoice(total: number) { return formatMoney(total); }\n",
    );
    write(
        root,
        "web/money.ts",
        "export function formatMoney(value: number) { return value.toFixed(2); }\n",
    );
    write(root, "node_modules/dep/index.js", "function hidden() {}\n");
    write(root, "docs/notes.md", "The refund window is thirty days.\n");
    dir
}

#[test]
fn the_map_ranks_used_definitions_and_skips_dependencies() {
    let dir = project();
    let index = RepoIndex::in_memory(dir.path()).unwrap();
    let map = index.map(&Focus::default(), 1024).unwrap();
    assert!(map.contains("src/session.rs:"), "{map}");
    assert!(map.contains("pub fn open_session() -> Session {"), "{map}");
    assert!(map.contains("web/money.ts:"), "{map}");
    assert!(!map.contains("hidden"), "{map}");
    // open_session is used twice, charge_card once: the session file comes first.
    assert!(
        map.find("src/session.rs").unwrap() < map.find("src/billing.rs").unwrap(),
        "{map}"
    );
}

#[test]
fn focus_moves_a_file_up_and_the_budget_holds() {
    let dir = project();
    let index = RepoIndex::in_memory(dir.path()).unwrap();
    let focus = Focus {
        files: vec!["web/app.ts".into()],
        text: "where is formatMoney".into(),
    };
    let map = index.map(&focus, 1024).unwrap();
    assert!(map.starts_with("web/money.ts:"), "{map}");
    let small = index.map(&Focus::default(), 64).unwrap();
    assert!(small.len() <= 64 * 4, "{}", small.len());
    assert!(!small.is_empty());
}

#[test]
fn an_edit_reindexes_only_that_file() {
    let dir = project();
    let index = RepoIndex::in_memory(dir.path()).unwrap();
    let first = index.refresh().unwrap();
    assert_eq!(first.indexed, first.files);
    std::thread::sleep(std::time::Duration::from_millis(20));
    write(
        dir.path(),
        "src/billing.rs",
        "pub fn refund_card(cents: u32) -> bool {\n    cents > 0\n}\n",
    );
    let second = index.refresh().unwrap();
    assert_eq!(second.indexed, 1);
    assert!(index.find("charge_card", 10).unwrap().is_empty());
    assert_eq!(index.find("refund", 10).unwrap()[0].path, "src/billing.rs");

    // The watcher path: a marked file is read again without a walk, a deleted one is dropped.
    write(dir.path(), "src/extra.rs", "pub fn added_later() {}\n");
    fs::remove_file(dir.path().join("web/money.ts")).unwrap();
    index.mark_dirty([
        dir.path().join("src/extra.rs"),
        dir.path().join("web/money.ts"),
    ]);
    index.ensure_fresh().unwrap();
    assert_eq!(index.find("added_later", 5).unwrap().len(), 1);
    assert!(index.find("formatMoney", 5).unwrap().is_empty());
}

#[test]
fn find_matches_part_of_a_name() {
    let dir = project();
    let index = RepoIndex::in_memory(dir.path()).unwrap();
    index.ensure_fresh().unwrap();
    let found = index.find("session", 10).unwrap();
    assert!(
        found
            .iter()
            .any(|symbol| symbol.name == "open_session" && symbol.line == 3),
        "{found:?}"
    );
    assert!(index.find("100%_", 10).unwrap().is_empty());
}

#[test]
fn search_finds_names_by_their_words_and_plain_text() {
    let dir = project();
    let index = RepoIndex::in_memory(dir.path()).unwrap();
    let hits = index.search("format money", 5, None).unwrap();
    assert_eq!(hits[0].path, "web/money.ts", "{hits:?}");
    assert_eq!(hits[0].kind, "function");
    let hits = index.search("refund window", 5, None).unwrap();
    assert_eq!(hits[0].path, "docs/notes.md", "{hits:?}");
    assert_eq!(hits[0].line, 1);
    assert!(index.search("!!", 5, None).unwrap().is_empty());
}

struct Billing;

impl Embedder for Billing {
    fn embed(&self, texts: &[String]) -> Option<Vec<Vec<f32>>> {
        Some(
            texts
                .iter()
                .map(|text| {
                    vec![
                        if text.contains("billing") || text.contains("pay") {
                            1.0
                        } else {
                            0.0
                        },
                        0.1,
                    ]
                })
                .collect(),
        )
    }
}

#[test]
fn an_embedder_reorders_the_candidates() {
    let dir = project();
    let index = RepoIndex::in_memory(dir.path()).unwrap();
    let plain = index.search("pay card session", 5, None).unwrap();
    let meaning = index.search("pay card session", 5, Some(&Billing)).unwrap();
    assert!(!plain.is_empty());
    assert_eq!(meaning[0].path, "src/billing.rs", "{meaning:?}");
}

#[test]
fn the_index_survives_a_restart() {
    let dir = project();
    let db = dir.path().join(".cache/map.db");
    RepoIndex::open(dir.path(), &db).unwrap().refresh().unwrap();
    let again = RepoIndex::open(dir.path(), &db).unwrap();
    assert_eq!(again.refresh().unwrap().indexed, 0);
    assert!(again.counts().unwrap().1 >= 5);
}

#[test]
fn a_project_that_holds_draggys_data_folder_does_not_index_it() {
    let dir = project();
    write(dir.path(), "data/notes.md", "The vault code is seven.\n");
    write(
        dir.path(),
        "database/notes.md",
        "The harbour code is nine.\n",
    );
    let cache = dir.path().join("data").join("repomap");
    fs::create_dir_all(&cache).unwrap();
    let index = draggy_repomap::shared(dir.path(), &cache).unwrap();
    let found = |query: &str| {
        let hits = index.search(query, 10, None).unwrap();
        hits.iter().map(|hit| hit.path.clone()).collect::<Vec<_>>()
    };
    assert!(!found("vault").iter().any(|path| path.starts_with("data/")));
    assert!(found("harbour").contains(&"database/notes.md".to_owned()));
}
