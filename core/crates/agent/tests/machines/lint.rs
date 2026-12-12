use draggy_agent::lint::{
    CHECK_TIMEOUT_SECONDS, CheckCommand, CheckOutcome, DEFAULT_RETRY_CAP, ManifestFiles,
    ProjectLintConfig, background_task_id, detect_checks, digest, failure_report,
    is_refused_result, is_successful_edit, next_step, outcome_of, parse_exit_code,
    read_lint_config, runnable_checks, strip_ansi, trim_failure,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

/// Long text without a long fixture: `{ "$text": ["head", ["x", 200000]] }` joins its pieces, repeating each pair.
/// The TypeScript driver expands the same form.
pub fn expand_text(value: &Value) -> Value {
    match value {
        Value::Array(items) => Value::Array(items.iter().map(expand_text).collect()),
        Value::Object(map) => match map.get("$text").and_then(Value::as_array) {
            Some(pieces) => Value::String(pieces.iter().map(piece_text).collect()),
            None => Value::Object(
                map.iter()
                    .map(|(key, item)| (key.clone(), expand_text(item)))
                    .collect(),
            ),
        },
        other => other.clone(),
    }
}

fn piece_text(piece: &Value) -> String {
    match piece {
        Value::String(text) => text.clone(),
        _ => {
            let times = piece[1].as_u64().unwrap_or_default() as usize;
            piece[0].as_str().unwrap_or_default().repeat(times)
        }
    }
}

fn typed<T: DeserializeOwned>(value: &Value, field: &str) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("bad {field}: {error}"))
}

fn text<'a>(input: &'a Value, field: &str) -> &'a str {
    input[field]
        .as_str()
        .unwrap_or_else(|| panic!("{field} is not text"))
}

fn optional_number(input: &Value, field: &str) -> Option<u64> {
    input[field].as_u64()
}

pub fn drive(raw: &Value) -> Value {
    let input = &expand_text(raw);
    match text(input, "op") {
        "constants" => json!({
            "DEFAULT_RETRY_CAP": DEFAULT_RETRY_CAP,
            "CHECK_TIMEOUT_SECONDS": CHECK_TIMEOUT_SECONDS,
        }),
        "digest" => json!(digest(text(input, "text"))),
        "detectChecks" => json!(detect_checks(&typed::<ManifestFiles>(
            &input["files"],
            "files"
        ))),
        "runnableChecks" => {
            let config: Option<ProjectLintConfig> = typed(&input["config"], "config");
            let detected: Vec<CheckCommand> = typed(&input["detected"], "detected");
            json!(runnable_checks(config.as_ref(), &detected))
        }
        "backgroundTaskId" => json!(background_task_id(text(input, "result"))),
        "outcomeOf" => json!(outcome_of(
            &typed(&input["check"], "check"),
            text(input, "result"),
            text(input, "body")
        )),
        "trimFailure" => json!(trim_failure(
            text(input, "output"),
            optional_number(input, "max").map(|max| max as usize)
        )),
        "failureReport" => {
            let outcomes: Vec<CheckOutcome> = typed(&input["outcomes"], "outcomes");
            json!(failure_report(&outcomes))
        }
        "nextStep" => json!(next_step(
            input["passed"].as_bool().unwrap_or_default(),
            optional_number(input, "attempt").unwrap_or_default() as u32,
            optional_number(input, "cap").map(|cap| cap as u32)
        )),
        "readLintConfig" => json!(read_lint_config(&input["value"])),
        "stripAnsi" => json!(strip_ansi(text(input, "text"))),
        "parseExitCode" => json!(parse_exit_code(text(input, "result"))),
        "isRefusedResult" => json!(is_refused_result(text(input, "result"))),
        "isSuccessfulEdit" => json!(is_successful_edit(
            text(input, "name"),
            text(input, "result")
        )),
        other => panic!("no lint case for {other}"),
    }
}
