use serde_json::{Value, json};

use super::*;

const FIXTURE: &str = include_str!("../../../../shared/fixtures/recipes/recipes.json");

#[test]
fn recipes_follow_the_shared_fixture() {
    let fixture: Value = serde_json::from_str(FIXTURE).unwrap();
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let text = case["input"]["text"].as_str().unwrap();
        let expected = &case["expected"];
        let parsed = parse(text);
        assert_eq!(
            parsed.is_ok(),
            expected["ok"].as_bool().unwrap(),
            "{name}: {parsed:?}"
        );
        let Ok(recipe) = parsed else { continue };
        let values = case["input"]["values"].as_object().unwrap();
        let rendered = recipe.render(values);
        if expected["renderError"].as_bool() == Some(true) {
            assert!(rendered.is_err(), "{name}");
            continue;
        }
        assert_eq!(
            rendered.unwrap(),
            expected["prompt"].as_str().unwrap(),
            "{name}"
        );
        if let Some(mode) = expected["permissionMode"].as_str() {
            assert_eq!(
                serde_json::to_value(recipe.permission_mode).unwrap(),
                mode,
                "{name}"
            );
        }
        if let Some(tier) = expected["modelTier"].as_str() {
            assert_eq!(
                serde_json::to_value(recipe.model_tier).unwrap(),
                tier,
                "{name}"
            );
        }
        // What Draggy writes, it reads back the same.
        assert_eq!(parse(&recipe.to_text()).unwrap(), recipe, "{name}");
    }
}

#[test]
fn a_server_keeps_only_its_public_fields() {
    let config = json!({
        "name": "GitHub",
        "package": "@modelcontextprotocol/server-github",
        "args": [],
        "env": { "GITHUB_TOKEN": "ghp_abcdefghijklmnopqrstuvwxyz0123456789", "GITHUB_HOST": "github.com" },
        "headers": { "Authorization": "Bearer abc" },
        "cwd": "C:/Users/someone",
    });
    let server = Server::from_config("github", &config).unwrap();
    assert_eq!(server.env, ["GITHUB_HOST", "GITHUB_TOKEN"]);
    let text = serde_json::to_string(&server).unwrap();
    assert!(!text.contains("ghp_"));
    assert!(!text.contains("Bearer"));
    assert!(!text.contains("Users"));
}

#[test]
fn a_server_with_a_key_in_its_args_is_not_exported() {
    let config = json!({ "command": "srv", "args": ["--token=abcdef123456"] });
    assert!(Server::from_config("s", &config).is_err());
    let config = json!({ "command": "srv", "args": ["--token", "${TOKEN}"] });
    assert!(Server::from_config("s", &config).is_ok());
}

#[test]
fn plain_text_is_not_taken_for_a_key() {
    for text in [
        "Review the pull request and list risky changes.",
        "Run npm test -- --reporter=dot then fix what fails.",
        "Use the Eyjafjallajokull sample data and the Asian markets report.",
        "Read src/components/settings/KnowledgeStackPanel.tsx first.",
        "--port 8080",
    ] {
        assert!(!looks_secret(text), "{text}");
    }
    for text in [
        "AKIAIOSFODNN7EXAMPLE",
        "ghp_0123456789abcdefghij",
        "password=hunter2",
        "--password hunter2",
        "-----BEGIN OPENSSH PRIVATE KEY-----",
        "eyJhbGciOiJIUzI1NiJ9.eyJzdWIiOiIxIn0.abcdefgh",
        "aB3dE5gH7jK9mN1pQ3sT5vW7yZ9bC1dF3",
    ] {
        assert!(looks_secret(text), "{text}");
    }
}

#[test]
fn render_leaves_text_that_is_not_a_placeholder() {
    let recipe = parse(
        r#"{"draggyRecipe":1,"name":"X","prompt":"Keep {{ name }} and {{not a name}} and {{"}"#,
    )
    .map(|mut recipe| {
        recipe.parameters.push(Parameter {
            name: "name".into(),
            description: String::new(),
            default: None,
        });
        recipe
    });
    // `{{ name }}` needs a parameter, so the bare prompt is refused first.
    assert!(recipe.is_err());
    let recipe = parse(
        r#"{"draggyRecipe":1,"name":"X","prompt":"Keep {{ name }} and {{not a name}} and {{","parameters":[{"name":"name"}]}"#,
    )
    .unwrap();
    let values = json!({ "name": "this" });
    assert_eq!(
        recipe.render(values.as_object().unwrap()).unwrap(),
        "Keep this and {{not a name}} and {{"
    );
}

#[test]
fn oversized_files_are_refused() {
    let big = format!(
        r#"{{"draggyRecipe":1,"name":"X","prompt":"{}"}}"#,
        "a ".repeat(MAX_BYTES)
    );
    assert!(parse(&big).is_err());
}
