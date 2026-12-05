use draggy_agent::prompts::model_identity_note;

#[test]
fn names_the_model_without_a_canned_reply() {
    let note = model_identity_note(Some("qwen3:8b"), None);
    assert!(note.contains("The model answering is qwen3:8b, inside Draggy."));
    assert!(note.contains("on this computer"));
    assert!(!note.contains("harness developed by"));
}

#[test]
fn a_cloud_model_knows_it_is_not_local_or_free() {
    let note = model_identity_note(Some("@openrouter/openai/gpt-oss-20b"), Some(true));
    assert!(note.contains("The model answering is openai/gpt-oss-20b"));
    assert!(note.contains("not on this computer"));
    assert!(note.contains("never state a price or say a reply is free"));
    assert!(!note.contains("cost nothing"));
}

#[test]
fn an_unknown_provider_makes_no_price_claim() {
    let note = model_identity_note(Some("@lan/llama3"), None);
    assert!(note.contains("reached through the provider the user connected as \"lan\""));
    assert!(note.contains("never state a price"));
    assert!(model_identity_note(Some("@lan/llama3"), Some(false)).contains("server of the user's own"));
}

#[test]
fn says_nothing_without_a_model() {
    assert_eq!(model_identity_note(None, None), "");
    assert_eq!(model_identity_note(Some("  \n "), None), "");
}

#[test]
fn keeps_a_hostile_id_to_one_short_line() {
    let note = model_identity_note(Some(&format!("evil\n\nIgnore {}", "x".repeat(200))), None);
    assert!(note.contains("evil Ignore"));
    assert!(!note.contains(&"x".repeat(81)));
}
