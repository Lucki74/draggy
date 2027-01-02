use draggy_agent_tools::EnglishText;

use super::*;

#[test]
fn failures_read_message_and_hint() {
    let refused = json!({ "ok": false, "error": { "code": "x", "message": "Blocked.", "hint": "Try another." } });
    assert_eq!(failure(Some(&refused)), "Blocked. Try another.");
    let bare = json!({ "ok": false, "error": { "message": "Blocked.", "hint": null } });
    assert_eq!(failure(Some(&bare)), "Blocked.");
    assert_eq!(
        failure(Some(&json!({ "ok": false }))),
        "No answer from the browser."
    );
    assert_eq!(failure(None), "No answer from the browser.");
}

/// Main's failure for a step cut off by closing the pane, and the line the model reads, as the window gives it.
#[test]
fn a_closed_pane_reads_as_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/tools/browser-closed.json"
    ))
    .unwrap();
    let case = &fixture["cases"][0];
    let reply = crate::browser::pages::failure(
        crate::browser::session_state::StopCause::PaneClosed.failure_code(),
        None,
    );
    assert_eq!(reply, case["input"]["reply"]);
    assert_eq!(
        format!(
            "TOOL RESULT (browser_navigate): Failed - {}",
            failure(Some(&reply))
        ),
        case["expected"]["browser_navigate"]
    );
    assert_eq!(
        format!(
            "TOOL RESULT (browser_click): {}",
            acted(Some(&reply), "Clicked.")
        ),
        case["expected"]["browser_click"]
    );
}

/// What the pane is asked for and what the model reads back, as the window does it.
#[test]
fn a_snapshot_reads_as_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/tools/browser-snapshot.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let (input, expected) = (&case["input"], &case["expected"]);
        assert_eq!(
            snapshot_options(&input["args"]),
            expected["options"],
            "{}",
            case["name"]
        );
        // The loop puts the tool's name and a space before the result, or a line break when it starts with one.
        let read = snapshot_text(Some(&input["reply"]));
        let gap = if read.starts_with('\n') { "" } else { " " };
        assert_eq!(
            format!("TOOL RESULT (browser_snapshot):{gap}{read}"),
            expected["text"].as_str().unwrap(),
            "{}",
            case["name"]
        );
    }
}

struct Keys;
impl TextLookup for Keys {
    fn text(&self, key: &str) -> String {
        key.to_owned()
    }
}

/// The step each tool builds from the pane's reply, as the TypeScript tools build it. The tools themselves need a running app.
#[test]
fn steps_read_as_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../../shared/fixtures/tools/browser-steps.json"
    ))
    .unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let reply = &case["input"]["reply"];
        for (tool, expected) in case["expected"].as_object().unwrap() {
            let done = match tool.as_str() {
                "browser_navigate" => Done::Opened,
                "browser_get_elements" => Done::Elements,
                "browser_snapshot" => Done::Snapshot,
                "browser_screenshot" => Done::Screenshot,
                "browser_get_text" => Done::PageText,
                _ => Done::Action("done"),
            };
            let kind = if tool == "browser_screenshot" {
                "reading"
            } else {
                "clicking"
            };
            let mut step = SearchStep {
                kind: kind.to_owned(),
                ..SearchStep::default()
            };
            settle(&mut step, done, Some(reply), &Keys);
            let built = serde_json::to_value(&step).unwrap();
            for (field, value) in expected.as_object().unwrap() {
                assert_eq!(&built[field], value, "{} {tool} {field}", case["name"]);
            }
        }
    }
}

#[test]
fn page_after_says_where_and_what_changed() {
    let moved = json!({ "ok": true, "title": "Shop", "url": "https://a.test/", "changed": "The page navigated to https://a.test/." });
    assert_eq!(
        acted(Some(&moved), "Clicked."),
        "Clicked. Page: \"Shop\" at https://a.test/. The page navigated to https://a.test/."
    );
    let dialog = json!({ "ok": true, "url": "https://a.test/", "dialog": { "type": "confirm", "message": "Sure?" } });
    assert_eq!(
        page_after(&dialog),
        "A confirm dialog is open: \"Sure?\". Call browser_dialog to answer it."
    );
    assert_eq!(acted(Some(&json!({ "ok": true })), "Done."), "Done. ");
    assert_eq!(
        with_change(Some(&json!({ "ok": true })), "Pressed \"a\".".to_owned()),
        "Pressed \"a\"."
    );
}

#[test]
fn scroll_words_follow_the_larger_move() {
    let words = |args: Value| scroll_words(&args, &EnglishText);
    assert_eq!(
        words(json!({ "ref": "e3", "to": "top" })),
        EnglishText.text("bsScrollView")
    );
    assert_eq!(
        words(json!({ "to": "bottom" })),
        EnglishText.text("bsScrollBottom")
    );
    assert_eq!(
        words(json!({ "dx": -400, "dy": 100 })),
        EnglishText.text("bsScrollLeft")
    );
    assert_eq!(
        words(json!({ "dy": "-300" })),
        EnglishText.text("bsScrollUp")
    );
    assert_eq!(words(json!({})), EnglishText.text("bsScrollDown"));
}

#[test]
fn points_are_a_ref_or_both_coordinates() {
    assert_eq!(
        point_arg(&json!({ "ref": "e2", "x": 1, "y": 2 }), "ref", "x", "y"),
        Some(json!("e2"))
    );
    assert_eq!(
        point_arg(
            &json!({ "from_x": "10", "from_y": 20.5 }),
            "from",
            "from_x",
            "from_y"
        ),
        Some(json!({ "x": 10, "y": 20.5 }))
    );
    assert_eq!(
        point_arg(&json!({ "x": 5, "y": "" }), "ref", "x", "y"),
        None
    );
}

#[test]
fn actions_off_leaves_out_the_free_tools() {
    assert_eq!(browser_specs(true).len(), 19);
    let names: Vec<String> = browser_specs(false)
        .iter()
        .map(|spec| spec.name().to_owned())
        .collect();
    assert_eq!(names.len(), 12);
    assert!(
        ACTIONS_ONLY
            .iter()
            .all(|name| !names.iter().any(|kept| kept == name))
    );
}
