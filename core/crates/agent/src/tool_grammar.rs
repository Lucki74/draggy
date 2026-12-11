//! A GBNF grammar for a text-channel reply: a port of `src/agent/toolGrammar.ts`. The engine decodes the reply
//! against it, so a call the model writes is always one the parser can read.

use serde_json::Value;

use crate::js::utf16_len;
use crate::tool_channel::ToolDefinition;

/// Past these limits the reply is read as before: a long grammar costs the engine on every token.
pub const MAX_TOOLS: usize = 24;
pub const MAX_GRAMMAR_CHARS: usize = 16_000;
/// Tools with more keys than this get the loose form: any order, repeats allowed, required keys unchecked.
pub const EXACT_KEYS: usize = 4;
/// Whitespace between JSON tokens is capped so a model cannot pad until the reply runs out.
pub const MAX_WHITESPACE: usize = 8;

/// Optional reasoning, prose, then at most one `<tool>` call. Nothing may follow the closing tag, so the model cannot
/// write its own tool result.
const BASE_RULES: &str = r#"integer ::= "-"? ("0" | [1-9] [0-9]*)
number ::= integer ("." [0-9]+)? ([eE] [-+]? [0-9]+)?
boolean ::= "true" | "false"
string ::= "\"" ( [^"\\\x7F\x00-\x1F] | "\\" (["\\/bfnrt] | "u" [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F] [0-9a-fA-F]) )* "\""
jvalue ::= string | number | boolean | "null" | jobject | jarray
jobject ::= "{" ws ( string ws ":" ws jvalue ( ws "," ws string ws ":" ws jvalue )* )? ws "}"
jarray ::= "[" ws ( jvalue ( ws "," ws jvalue )* )? ws "]"
reasoning ::= ([^<] | "<" [^/<] | "</" [^t<] | "</t" [^h<] | "</th" [^i<] | "</thi" [^n<] | "</thin" [^k<] | "</think" [^>])* "</think>" ws
text ::= t0
t0 ::= [^<] t0 | "<" t1 | ""
t1 ::= "t" t2 | "<" t1 | [^t<] t0 | ""
t2 ::= "o" t3 | "<" t1 | [^o<] t0 | ""
t3 ::= "o" t4 | "<" t1 | [^o<] t0 | ""
t4 ::= "l" t5 | "<" t1 | [^l<] t0 | ""
t5 ::= "<" t1 | [^><] t0 | """#;

/// The rule each value type decodes with, by the schema's type name.
fn value_type_rule(name: &str) -> Option<&'static str> {
    Some(match name {
        "string" => "string",
        "integer" => "integer",
        "number" => "number",
        "boolean" => "boolean",
        "array" => "jarray",
        "object" => "jobject",
        _ => return None,
    })
}

/// A GBNF string literal. Backslashes and double quotes are escaped.
fn literal(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Whitespace of up to `MAX_WHITESPACE` characters, nested so each optional one needs the one before.
fn whitespace_rule() -> String {
    let space = "[ \\t\\n]";
    let mut body = space.to_string();
    for _ in 1..MAX_WHITESPACE {
        body = format!("{space} ({body})?");
    }
    format!("ws ::= ({body})?")
}

/// A schema type as JavaScript's `String()` writes it, which is all the lookup by name needs.
fn type_name(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_string(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => type_name(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_string(),
        Some(other) => other.to_string(),
    }
}

/// The value of one parameter: its enum values when it has any, else the types it may take.
fn value_rule(parameter: &Value) -> String {
    if let Some(values) = parameter.get("enum").and_then(Value::as_array)
        && !values.is_empty()
    {
        let alternatives: Vec<String> = values
            .iter()
            .map(|value| literal(&value.to_string()))
            .collect();
        return format!("({})", alternatives.join(" | "));
    }
    let declared: Vec<Option<&Value>> = match parameter.get("type") {
        Some(Value::Array(types)) => types.iter().map(Some).collect(),
        Some(name @ Value::String(_)) => vec![Some(name)],
        _ => ["anyOf", "oneOf"]
            .iter()
            .filter_map(|key| parameter.get(*key).and_then(Value::as_array))
            .flatten()
            .map(|branch| branch.get("type"))
            .collect(),
    };
    let mut rules: Vec<String> = Vec::new();
    for kind in declared {
        let rule = if kind.and_then(Value::as_str) == Some("null") {
            "\"null\"".to_string()
        } else {
            value_type_rule(&type_name(kind))
                .unwrap_or("jvalue")
                .to_string()
        };
        if !rules.contains(&rule) {
            rules.push(rule);
        }
    }
    match rules.as_slice() {
        [] => "jvalue".to_string(),
        [one] => one.clone(),
        _ => format!("({})", rules.join(" | ")),
    }
}

/// Every ordering of the given positions.
fn orderings(positions: &[usize]) -> Vec<Vec<usize>> {
    if positions.len() <= 1 {
        return vec![positions.to_vec()];
    }
    positions
        .iter()
        .flat_map(|&first| {
            let rest: Vec<usize> = positions
                .iter()
                .copied()
                .filter(|&position| position != first)
                .collect();
            orderings(&rest).into_iter().map(move |order| {
                let mut whole = vec![first];
                whole.extend(order);
                whole
            })
        })
        .collect()
}

/// The rules for one tool's arguments. Up to `EXACT_KEYS` keys: every key set holding the required keys, in every
/// order, each key at most once. More keys: the loose form.
fn argument_rules(definition: &ToolDefinition, index: usize) -> Vec<String> {
    let parameters = &definition.function.parameters;
    let entries: Vec<(&String, &Value)> = parameters
        .get("properties")
        .and_then(Value::as_object)
        .map(|properties| properties.iter().collect())
        .unwrap_or_default();
    let required: Vec<&str> = parameters
        .get("required")
        .and_then(Value::as_array)
        .map(|keys| keys.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let mut rules: Vec<String> = entries
        .iter()
        .enumerate()
        .map(|(position, (key, parameter))| {
            format!(
                "member-{index}-{position} ::= {} ws \":\" ws {}",
                literal(&format!("\"{key}\"")),
                value_rule(parameter)
            )
        })
        .collect();
    let (required_positions, optional_positions): (Vec<usize>, Vec<usize>) =
        (0..entries.len()).partition(|&position| required.contains(&entries[position].0.as_str()));

    if entries.len() > EXACT_KEYS {
        let alternatives: Vec<String> = (0..entries.len())
            .map(|position| format!("member-{index}-{position}"))
            .collect();
        rules.push(format!("member-{index} ::= {}", alternatives.join(" | ")));
        rules.push(format!(
            "args-{index} ::= \"{{\" ws ( member-{index} ( ws \",\" ws member-{index} )* )? ws \"}}\""
        ));
        return rules;
    }

    let mut alternatives: Vec<String> = Vec::new();
    for mask in 0..1usize << optional_positions.len() {
        let mut members = required_positions.clone();
        members.extend(
            optional_positions
                .iter()
                .enumerate()
                .filter(|(bit, _)| mask & (1 << bit) != 0)
                .map(|(_, &position)| position),
        );
        for order in orderings(&members) {
            let sequence = order
                .iter()
                .map(|position| format!("member-{index}-{position}"))
                .collect::<Vec<_>>()
                .join(" ws \",\" ws ");
            let sequence = if sequence.is_empty() {
                "\"\"".to_string()
            } else {
                sequence
            };
            if !alternatives.contains(&sequence) {
                alternatives.push(sequence);
            }
        }
    }
    rules.push(format!(
        "args-{index} ::= \"{{\" ws ( {} ) ws \"}}\"",
        alternatives.join(" | ")
    ));
    rules
}

/// The grammar of a text-channel reply for these tools. Empty when there are no tools, too many, or the grammar
/// would be too long: such replies are read as before.
pub fn tool_grammar(definitions: &[ToolDefinition]) -> String {
    if definitions.is_empty() || definitions.len() > MAX_TOOLS {
        return String::new();
    }
    let calls = definitions.iter().enumerate().map(|(index, definition)| {
        let name = literal(&format!("\"{}\"", definition.function.name));
        format!(
            r#"call-{index} ::= "{{" ws "\"name\"" ws ":" ws {name} ws "," ws "\"args\"" ws ":" ws args-{index} ws "}}""#
        )
    });
    let arguments = definitions
        .iter()
        .enumerate()
        .flat_map(|(index, definition)| argument_rules(definition, index));
    let alternatives: Vec<String> = (0..definitions.len())
        .map(|index| format!("call-{index}"))
        .collect();
    let mut lines = vec![
        "root ::= reasoning? text tail".to_string(),
        "tail ::= call | \"\"".to_string(),
        format!(
            "call ::= \"<tool>\" ws ( {} ) ws \"</tool>\"",
            alternatives.join(" | ")
        ),
        whitespace_rule(),
        BASE_RULES.to_string(),
    ];
    lines.extend(calls);
    lines.extend(arguments);
    let grammar = lines.join("\n");
    if utf16_len(&grammar) > MAX_GRAMMAR_CHARS {
        return String::new();
    }
    grammar
}
