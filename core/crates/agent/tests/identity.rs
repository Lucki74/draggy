use draggy_agent::prompts::{local_model_name, model_identity_note};

#[test]
fn names_the_model_without_a_canned_reply() {
    let note = model_identity_note(Some("qwen3:8b"), None);
    assert!(note.contains("You are qwen3:8b, running on llama.cpp inside Draggy."));
    assert!(note.contains("on this computer"));
    assert!(!note.contains("harness developed by"));
}

#[test]
fn a_local_file_gives_its_model_name() {
    let note = model_identity_note(Some("Qwen4-35B-A3B-UD-Q4_K_XL.gguf"), None);
    assert!(note.contains("say so plainly: Qwen4-35B-A3B, running on llama.cpp."));
    assert_eq!(
        local_model_name("models/Qwen4-35B-A3B-Q4_K_M-00001-of-00003.gguf"),
        "Qwen4-35B-A3B"
    );
    assert_eq!(
        local_model_name("Llama-3.1-8B-Instruct.IQ3_XS.gguf"),
        "Llama-3.1-8B-Instruct"
    );
    assert_eq!(local_model_name("gemma-3-4b-it-BF16.gguf"), "gemma-3-4b-it");
}

#[test]
fn a_cloud_model_knows_it_is_not_local_or_free() {
    let note = model_identity_note(Some("@openrouter/deepseek/deepseek-v4.1-flash"), Some(true));
    assert!(note.contains("say so plainly: deepseek-v4.1-flash, running on openrouter."));
    assert!(note.contains("not this computer"));
    assert!(note.contains("never state a price or say a reply is free"));
    assert!(!note.contains("cost nothing"));
}

#[test]
fn an_unknown_provider_makes_no_price_claim() {
    let note = model_identity_note(Some("@lan/llama3"), None);
    assert!(note.contains("You are llama3, running on lan inside Draggy."));
    assert!(note.contains("never state a price"));
    assert!(
        model_identity_note(Some("@lan/llama3"), Some(false)).contains("server of the user's own")
    );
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
