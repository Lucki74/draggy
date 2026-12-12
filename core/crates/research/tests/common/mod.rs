//! The research-bench corpus pages, for tests that read real pages without a network.

use std::collections::BTreeMap;

pub struct CorpusPage {
    pub url: String,
    pub title: String,
    pub body: String,
}

/// Every page in `research-bench/corpus/pages`, by URL. Each file is front matter, then the Markdown body.
pub fn corpus() -> BTreeMap<String, CorpusPage> {
    let dir = draggy_testkit::fixtures_root().join("research-bench/corpus/pages");
    let mut pages = BTreeMap::new();
    for entry in std::fs::read_dir(&dir).expect("corpus pages") {
        let path = entry.expect("entry").path();
        let file = std::fs::read_to_string(&path).expect("page");
        let rest = file.strip_prefix("---\n").expect("front matter");
        let (front, body) = rest.split_once("\n---\n").expect("front matter end");
        let field = |name: &str| {
            front
                .lines()
                .find_map(|line| line.strip_prefix(&format!("{name}: ")))
                .unwrap_or_default()
                .to_owned()
        };
        let page = CorpusPage {
            url: field("url"),
            title: field("title"),
            body: body.to_owned(),
        };
        pages.insert(page.url.clone(), page);
    }
    pages
}
