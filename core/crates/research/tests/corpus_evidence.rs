//! Every evidence quote of the multi-hop research-bench questions must hold up against its corpus page, both
//! as a citation check and as a note a session keeps.

mod common;

use draggy_research::citations::{
    CitationVerdict, DEFAULT_NEAR_THRESHOLD, MIN_QUOTE_WORDS, judge_citation, quote_appears,
};
use draggy_research::machine::NoteInput;
use draggy_research::normalize::{normalise_for_match, read_plan};
use draggy_research::ports::ManualClock;
use draggy_research::session::{PageRead, ResearchSession};
use draggy_research::store::MemoryResearchStore;
use serde_json::{Value, json};

fn multihop() -> Vec<Value> {
    draggy_testkit::load("research-bench", "questions.json")
        .as_array()
        .expect("questions")
        .iter()
        .filter(|question| question["kind"] == "multihop")
        .cloned()
        .collect()
}

fn words(quote: &str) -> usize {
    normalise_for_match(quote)
        .split(' ')
        .filter(|word| !word.is_empty())
        .count()
}

#[test]
fn every_evidence_quote_is_verified_on_its_page() {
    let corpus = common::corpus();
    let questions = multihop();
    assert_eq!(corpus.len(), 65);
    assert_eq!(questions.len(), 40);
    let mut checked = 0;
    for question in &questions {
        let id = question["id"].as_str().expect("id");
        for evidence in question["evidence"].as_array().expect("evidence") {
            let url = evidence["url"].as_str().expect("url");
            let quote = evidence["quote"].as_str().expect("quote");
            let page = &corpus
                .get(url)
                .unwrap_or_else(|| panic!("{id}: no page {url}"))
                .body;
            assert!(page.contains(quote), "{id}: {quote}");
            // Two-word evidence is below the floor a note's quote must clear, so it can never verify.
            let verdict = judge_citation(quote, page, DEFAULT_NEAR_THRESHOLD);
            if words(quote) >= MIN_QUOTE_WORDS {
                assert_eq!(verdict, CitationVerdict::Verified, "{id}: {quote}");
                assert!(quote_appears(quote, page), "{id}: {quote}");
                checked += 1;
            } else {
                assert_eq!(verdict, CitationVerdict::Unverified, "{id}: {quote}");
            }
        }
    }
    assert!(
        checked >= 90,
        "only {checked} quotes were long enough to check"
    );
}

#[test]
fn a_session_keeps_every_long_enough_evidence_quote_as_a_note() {
    let corpus = common::corpus();
    for question in multihop() {
        let id = question["id"].as_str().expect("id");
        let text = question["question"].as_str().expect("question");
        let plan = read_plan(&json!({ "question": text, "subQuestions": text, "depth": "deep" }))
            .expect("plan");
        let store = MemoryResearchStore::default();
        let mut session =
            ResearchSession::start(&store, ManualClock::new(1_000), id, plan, None, None)
                .expect("start");
        session.approve_plan(None).expect("approve");
        for evidence in question["evidence"].as_array().expect("evidence") {
            let url = evidence["url"].as_str().expect("url");
            let quote = evidence["quote"].as_str().expect("quote");
            let page = &corpus[url];
            let source = session
                .record_read(PageRead {
                    url: url.to_owned(),
                    title: Some(page.title.clone()),
                    text: Some(page.body.clone()),
                    ok: true,
                    ..PageRead::default()
                })
                .expect("read")
                .expect("source");
            if words(quote) < MIN_QUOTE_WORDS {
                continue;
            }
            let note = session
                .add_note(&NoteInput {
                    claim: quote.to_owned(),
                    quote: quote.to_owned(),
                    source: source.id.clone(),
                    ..NoteInput::default()
                })
                .expect("add note");
            assert!(note.is_ok(), "{id}: {quote}: {note:?}");
        }
    }
}
