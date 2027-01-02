//! The arguments of a connected tool as the model is told them. `shared/fixtures/tools/mcp-arguments.json` pins them for
//! both runtimes; app/src/__tests__/fixtures/mcpArguments.test.ts runs the same cases.

use draggy_agent::json::{canonical, stringify};
use draggy_agent::tool_args::from_text;
use draggy_agent_tools::mcp_schema::{short_form, tool_arguments};
use serde_json::{Map, Value, json};

/// `wideSchema` in app/src/__tests__/fixtures/mcpArguments.ts.
fn wide_schema(count: u64, fields: u64) -> Value {
    let words = "What this is for, in a sentence of usual length.";
    let field = json!({
        "type": "object",
        "description": words,
        "properties": { "value": { "type": "string", "description": words } },
    });
    let properties: Map<String, Value> = (0..fields)
        .map(|at| (format!("f{at}"), field.clone()))
        .collect();
    let list = json!({
        "type": "array",
        "description": words,
        "items": { "type": "object", "properties": properties },
    });
    let arguments: Map<String, Value> = (0..count)
        .map(|at| (format!("a{at}"), list.clone()))
        .collect();
    json!({ "type": "object", "properties": arguments, "required": ["a0"] })
}

fn called(call: &Value, schema: &Value) -> Value {
    if call.is_null() {
        return Value::Null;
    }
    match from_text(call, &tool_arguments(schema).parameters) {
        Ok(args) => json!({ "args": args }),
        Err(error) => json!({ "error": error }),
    }
}

#[test]
fn arguments_read_as_the_shared_fixture_says() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../../shared/fixtures/tools/mcp-arguments.json"
    ))
    .expect("the fixture");
    for case in fixture["cases"].as_array().expect("cases") {
        let (input, expected) = (&case["input"], &case["expected"]);
        let wide = input["arguments"].as_u64().zip(input["fields"].as_u64());
        let schema = wide.map_or_else(
            || input["schema"].clone(),
            |(count, fields)| wide_schema(count, fields),
        );
        let told = tool_arguments(&schema);
        let (parameters, required) = (&told.parameters["properties"], &told.parameters["required"]);
        let short = short_form(&told.parameters);
        let mut shown = if wide.is_some() {
            json!({
                "count": parameters.as_object().map_or(0, Map::len),
                "first": parameters["a0"],
                "chars": stringify(parameters).len(),
                "required": required.as_array().map_or(0, Vec::len),
                "note": told.note,
                "short": short.chars().take(80).collect::<String>(),
            })
        } else {
            json!({ "parameters": parameters, "required": required, "note": told.note, "short": short })
        };
        if expected.get("call").is_some() {
            shown["call"] = called(&input["call"], &schema);
        }
        assert_eq!(canonical(&shown), canonical(expected), "{}", case["name"]);
    }
}

#[test]
fn a_whole_number_in_text_is_sent_as_one() {
    let schema = json!({ "properties": { "limit": { "type": ["integer", "null"] } } });
    let sent = called(&json!({ "limit": "3.0" }), &schema);
    assert_eq!(sent.to_string(), r#"{"args":{"limit":3}}"#);
}
