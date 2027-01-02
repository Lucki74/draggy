//! The report citation parser and verifier: which `[n1]` markers count, and what a report must cite to pass.

use draggy_research::citations::{parse_report_citations, verify_report};
use draggy_research::types::{NoteConfidence, ResearchNote};

fn note(id: &str, verified: bool, confidence: NoteConfidence) -> ResearchNote {
    ResearchNote {
        id: id.into(),
        sub_question: 1,
        claim: format!("claim {id}"),
        quote: format!("quote {id}"),
        source_id: "s1".into(),
        confidence,
        verified: Some(verified),
        contradicts: Vec::new(),
        supersedes: None,
    }
}

fn notes() -> Vec<ResearchNote> {
    vec![
        note("n1", true, NoteConfidence::Confirmed),
        note("n2", true, NoteConfidence::SingleSource),
        note("n3", false, NoteConfidence::SingleSource),
        note("n4", true, NoteConfidence::Disputed),
    ]
}

fn refs(report: &str) -> Vec<Vec<String>> {
    parse_report_citations(report)
        .into_iter()
        .map(|sentence| sentence.refs)
        .collect()
}

#[test]
fn reads_single_grouped_and_chained_markers() {
    assert_eq!(
        refs(
            "Alpha is first [n1]. Beta follows it [n1, n2]. Gamma ends [n1; n2]. Delta too [n1][n2]."
        ),
        [
            vec!["n1"],
            vec!["n1", "n2"],
            vec!["n1", "n2"],
            vec!["n1", "n2"]
        ]
    );
}

#[test]
fn a_marker_after_the_full_stop_belongs_to_the_sentence_before() {
    let sentences =
        parse_report_citations("The sky is blue because of scattering. [n1] Next part here.");
    assert_eq!(sentences.len(), 2);
    assert_eq!(sentences[0].text, "The sky is blue because of scattering.");
    assert_eq!(sentences[0].refs, ["n1"]);
    assert!(sentences[1].refs.is_empty());
}

#[test]
fn skips_code_blocks_inline_code_and_links() {
    let report = "Intro sentence with a fact [n1].\n\n```\nlet x = [n99];\n```\n\n~~~text\n[s1]\n~~~\n\nUse `items[n98]` and [the docs](https://x.example/[n97]) here [n2].";
    let all: Vec<String> = refs(report).into_iter().flatten().collect();
    assert_eq!(all, ["n1", "n2"]);
    let check = verify_report(report, &notes());
    assert!(check.dangling.is_empty(), "{check:?}");
    assert!(check.malformed.is_empty(), "{check:?}");
}

#[test]
fn brackets_that_are_not_citations_stay_prose() {
    assert_eq!(
        refs("See [above] and [1] or [n1 x] for this claim."),
        [Vec::<String>::new()]
    );
}

#[test]
fn flags_dangling_malformed_unverified_and_disputed_refs() {
    let report = "The first claim stands on a note [n1]. A second claim cites a source id [s1]. \
                  A third claim names no real note [n99]. A fourth claim cites a failed quote [n3]. \
                  A fifth claim rests on a disputed note [n4].";
    let check = verify_report(report, &notes());
    assert_eq!(check.citations, 5);
    assert_eq!(check.supported, 2);
    assert_eq!(check.malformed, ["s1"]);
    assert_eq!(check.dangling, ["n99"]);
    assert_eq!(check.unverified, ["n3"]);
    assert_eq!(check.disputed, ["n4"]);
    assert!((check.citation_precision - 0.4).abs() < 1e-9);
    assert!(!check.passed);
}

#[test]
fn uncited_factual_sentences_lower_recall_but_headings_and_sources_do_not_count() {
    let report = "# Report on the sky\n\nThe sky looks blue during the day [n1]. \
                  Sunsets look red because light travels further. Why?\n\n\
                  - Short item\n- Violet light is absorbed high in the atmosphere [n2].\n\n\
                  ## Sources\n\nThis long trailing line lists every source we read without citing them.";
    let check = verify_report(report, &notes());
    assert_eq!(
        check.uncited,
        ["Sunsets look red because light travels further."]
    );
    assert!((check.citation_recall - 2.0 / 3.0).abs() < 1e-9);
    assert!((check.citation_precision - 1.0).abs() < 1e-9);
    assert!(!check.passed);
}

#[test]
fn a_fully_cited_report_passes() {
    let report = "## Answer\n\nThe current stable release is version 3.4 [n1]. \
                  Every release since 3.0.0 is under MPL-2.0 [n2].\n\n## References\n\n1. Quillmark home";
    let check = verify_report(report, &notes());
    assert_eq!(check.citations, 2);
    assert!((check.citation_recall - 1.0).abs() < 1e-9);
    assert!(check.passed, "{check:?}");
}

#[test]
fn a_report_with_no_citations_fails() {
    let check = verify_report("Hi.", &notes());
    assert_eq!(check.citations, 0);
    assert!(!check.passed);
}

#[test]
fn prose_brackets_and_nested_code_fences_are_not_citations() {
    let report = "HTTP caching follows [RFC7231] and version 3.4 is current [n1].\n\
                  ````markdown\n\
                  ```python\n\
                  cite = \"[n99]\"\n\
                  ```\n\
                  ````\n\
                  Every release since 3.0.0 is under MPL-2.0 [n2].";
    let check = verify_report(report, &notes());
    assert!(check.malformed.is_empty(), "{check:?}");
    assert!(check.dangling.is_empty(), "{check:?}");
    assert_eq!(check.citations, 2);
    assert!(check.passed, "{check:?}");
}

#[test]
fn sentences_of_scripts_without_spaces_need_a_source_too() {
    let report = "海平面平均每年上升三点七毫米。[n1]北极海冰面积在过去十年里持续减少。为什么会这样？\n\n若い世代の割合は減り続けている [n2]。";
    let check = verify_report(report, &notes());
    assert_eq!(check.supported, 2, "{check:?}");
    assert_eq!(check.uncited, ["北极海冰面积在过去十年里持续减少。"]);
    assert!(!check.passed);
}
