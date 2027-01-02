//! Reads the JSON schema of an MCP tool's arguments into one that every provider takes, that no server can make
//! endless, and that a small model can afford. The twin is app/src/tools/mcpSchema.ts,
//! whose reading of a call is in `draggy_agent::tool_args`;
//! `shared/fixtures/tools/mcp-arguments.json` pins both.

use draggy_agent::json::stringify;
use draggy_agent::tool_args::Kind;
use draggy_js::{trim, utf16_len};
use serde_json::{Map, Value, json};

type Json = Map<String, Value>;

/// What one tool may take in the model's context, as JSON. A small local model reads all of it on every turn.
const MAX_CHARS: usize = 6_000;
/// Each try to fit into it: the levels of fields below an argument, then the characters of a field's description and
/// of an argument's. The names and kinds of fields help the model more than the words about them, so those go first.
const TRIES: [(usize, usize, usize); 7] = [
    (4, 1_000, 1_000),
    (4, 200, 1_000),
    (2, 60, 500),
    (2, 0, 300),
    (1, 0, 300),
    (0, 0, 300),
    (0, 0, 80),
];
/// A schema that names itself in several places doubles with every level. Long lists count as more than one.
const MAX_NODES: usize = 1_000;
const LONG_LIST: usize = 50;
/// Wrappers around one schema: a reference to a reference, a choice of one.
const MAX_WRAPPERS: usize = 16;
const MAX_CHOICE_CHARS: usize = 600;
const MAX_FORMAT_CHARS: usize = 40;
/// What one tool may take in a prompt that lists the tools as text.
const MAX_SHORT_CHARS: usize = 700;
const MAX_SHORT_CHOICES: usize = 8;
const FIELDS_LEFT_OUT: &str = "Its fields are left out here.";
const REPEATS: &str = "Its form repeats the one around it.";
const MAY_BE_NULL: &str = "May be null.";
const DETAILS_LEFT_OUT: &str =
    "The words about the fields of its arguments, and the deepest fields, are left out here.";
const ARGUMENTS_LEFT_OUT: &str = "Its arguments are too many to list here.";

/// The arguments of a connected tool as the model is told them.
#[derive(Debug)]
pub struct ToolArguments {
    /// An object schema, with `properties` and `required`.
    pub parameters: Value,
    /// What the tool's description adds when something was left out for all of them. Where even the names are too many
    /// none is listed, and the permission check then reads every argument of a call.
    pub note: &'static str,
}

pub fn tool_arguments(schema: &Value) -> ToolArguments {
    let empty = Json::new();
    let root = schema.as_object().unwrap_or(&empty);
    let mut seen = Vec::new();
    let node = Node::read(Some(schema), root, &mut seen);
    for (depth, words, own_words) in TRIES {
        let brief = depth > 0 && words == 0;
        let mut shaper = Shaper {
            root,
            words,
            said_once: brief,
            nodes: 0,
        };
        let Ok(properties) = shaper.arguments(&node, depth, own_words, &seen) else {
            continue;
        };
        let properties = Value::Object(properties);
        if utf16_len(&stringify(&properties)) > MAX_CHARS {
            continue;
        }
        return ToolArguments {
            parameters: json!({ "type": "object", "properties": properties, "required": node.required() }),
            note: if brief { DETAILS_LEFT_OUT } else { "" },
        };
    }
    ToolArguments {
        parameters: json!({ "type": "object", "properties": {}, "required": [] }),
        note: ARGUMENTS_LEFT_OUT,
    }
}

/// One schema seen through what is wrapped around it. The outer words win, as a field's own description does over the
/// one of the type it refers to.
struct Node<'a> {
    layers: Vec<&'a Json>,
    choices: Vec<&'a Value>,
    nullable: bool,
    repeats: bool,
    /// Set for the part of a schema for several kinds that is about one of them.
    only: Option<Kind>,
}

fn is_null_type(schema: &Value) -> bool {
    schema["type"] == "null"
}

/// What a reference such as `#/$defs/Item` names. Anything outside the schema is not looked up.
fn pointed<'a>(root: &'a Json, name: &str) -> Option<&'a Value> {
    let mut parts = name
        .strip_prefix("#/")?
        .split('/')
        .map(|part| part.replace("~1", "/").replace("~0", "~"));
    let first = root.get(&parts.next()?)?;
    parts.try_fold(first, |at, key| at.as_object()?.get(&key))
}

impl<'a> Node<'a> {
    /// `seen` holds the references on the way here and gets the ones followed now.
    fn read(schema: Option<&'a Value>, root: &'a Json, seen: &mut Vec<&'a str>) -> Self {
        let mut node = Self {
            layers: Vec::new(),
            choices: Vec::new(),
            nullable: false,
            repeats: false,
            only: None,
        };
        let mut next = schema.and_then(Value::as_object);
        while let Some(at) = next.filter(|_| node.layers.len() < MAX_WRAPPERS) {
            node.layers.push(at);
            if let Some(name) = at.get("$ref").and_then(Value::as_str) {
                node.repeats |= seen.contains(&name);
                seen.push(name);
                next = pointed(root, name).and_then(Value::as_object);
                continue;
            }
            if let Some([one]) = at.get("allOf").and_then(Value::as_array).map(Vec::as_slice) {
                next = one.as_object();
                continue;
            }
            let given = |key: &str| at.get(key).filter(|value| !value.is_null());
            let all: &[Value] = given("anyOf")
                .or_else(|| given("oneOf"))
                .and_then(Value::as_array)
                .map_or(&[], Vec::as_slice);
            node.nullable |= all.iter().any(is_null_type);
            let choices: Vec<&Value> = all
                .iter()
                .filter(|choice| choice.is_object() && !is_null_type(choice))
                .collect();
            next = match choices[..] {
                [one] => one.as_object(),
                _ => {
                    node.choices = choices;
                    None
                }
            };
        }
        node.nullable |= node
            .get("type")
            .and_then(Value::as_array)
            .is_some_and(|kinds| kinds.iter().any(|kind| kind == "null"));
        node
    }

    fn only(&self, kind: Kind) -> Self {
        Self {
            layers: self.layers.clone(),
            choices: Vec::new(),
            nullable: false,
            repeats: false,
            only: Some(kind),
        }
    }

    fn get(&self, key: &str) -> Option<&'a Value> {
        let about = match self.only {
            None => true,
            Some(Kind::Object) => ["properties", "required", "additionalProperties"].contains(&key),
            Some(Kind::Array) => key == "items",
            Some(_) => false,
        };
        self.layers
            .iter()
            .filter(|_| about)
            .find_map(|layer| layer.get(key).filter(|value| !value.is_null()))
    }

    fn fields(&self) -> Option<&'a Json> {
        self.get("properties")
            .and_then(Value::as_object)
            .filter(|fields| !fields.is_empty())
    }

    fn required(&self) -> Vec<&'a str> {
        let Some(fields) = self.fields() else {
            return Vec::new();
        };
        let mut known = std::collections::HashSet::new();
        self.get("required")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter(|key| fields.contains_key(*key) && known.insert(*key))
            .collect()
    }

    /// The values it may take, without null.
    fn values(&self) -> Vec<&'a Value> {
        match self.get("enum") {
            Some(Value::Array(values)) => values.iter().filter(|value| !value.is_null()).collect(),
            Some(_) => Vec::new(),
            None => self.get("const").into_iter().collect(),
        }
    }

    fn kinds(&self) -> Vec<Kind> {
        if let Some(kind) = self.only {
            return vec![kind];
        }
        let named = match self.get("type") {
            Some(Value::Array(kinds)) => {
                Kind::distinct(kinds.iter().filter_map(Kind::named).collect())
            }
            Some(kind) => Kind::named(kind).into_iter().collect(),
            None => Vec::new(),
        };
        if !named.is_empty() {
            return named;
        }
        if self.fields().is_some()
            || self
                .get("additionalProperties")
                .is_some_and(Value::is_object)
        {
            return vec![Kind::Object];
        }
        if self.get("items").is_some_and(Value::is_object) {
            return vec![Kind::Array];
        }
        let mut kinds = self.values().into_iter().filter_map(Kind::of);
        match kinds.next() {
            Some(first) if kinds.all(|kind| kind == first) => vec![first],
            _ => Vec::new(),
        }
    }

    /// Whether the choices say more than the schema around them, which often only wants one field of several.
    fn takes_choices(&self, kinds: &[Kind]) -> bool {
        self.choices.len() > 1 && self.fields().is_none() && matches!(kinds, [] | [Kind::Object])
    }
}

struct TooLarge;

struct Shaper<'a> {
    root: &'a Json,
    /// The characters of a field's description.
    words: usize,
    /// Whether the tool's description says that fields are left out, and not each field.
    said_once: bool,
    nodes: usize,
}

impl<'a> Shaper<'a> {
    fn arguments(
        &mut self,
        node: &Node<'a>,
        depth: usize,
        words: usize,
        seen: &[&'a str],
    ) -> Result<Json, TooLarge> {
        let mut arguments = Json::new();
        for (key, field) in node.fields().into_iter().flatten() {
            let mut shape = self.shape(Some(field), depth, seen, "", words)?;
            if !shape.contains_key("type") && !shape.contains_key("anyOf") {
                shape.insert("type".to_owned(), json!("string"));
            }
            shape
                .entry("description")
                .or_insert_with(|| json!("No description."));
            arguments.insert(key.clone(), Value::Object(shape));
        }
        Ok(arguments)
    }

    fn leave_out(&self, node: &Node<'a>, notes: &mut Vec<String>) {
        if node.repeats {
            notes.push(REPEATS.to_owned());
        } else if !self.said_once {
            notes.push(FIELDS_LEFT_OUT.to_owned());
        }
    }

    fn shape(
        &mut self,
        schema: Option<&'a Value>,
        depth: usize,
        before: &[&'a str],
        note: &str,
        words: usize,
    ) -> Result<Json, TooLarge> {
        let mut seen = before.to_vec();
        let node = Node::read(schema, self.root, &mut seen);
        self.shape_of(&node, depth, &seen, note, words)
    }

    fn shape_of(
        &mut self,
        node: &Node<'a>,
        depth: usize,
        seen: &[&'a str],
        note: &str,
        words: usize,
    ) -> Result<Json, TooLarge> {
        let length = |key: &str| node.get(key).and_then(Value::as_array).map_or(0, Vec::len);
        self.nodes += 1 + (length("enum") + length("required")) / LONG_LIST;
        if self.nodes > MAX_NODES {
            return Err(TooLarge);
        }
        let kinds = node.kinds();
        let left = if node.repeats { 0 } else { depth };
        let mut out = Json::new();
        let mut notes = Vec::new();

        if node.takes_choices(&kinds) || kinds.len() > 1 {
            self.branches(node, &kinds, left, seen, &mut out, &mut notes)?;
        } else if let [kind] = kinds[..] {
            out.insert("type".to_owned(), json!(kind.name()));
            if kind == Kind::Object {
                self.fields(node, left, seen, &mut out, &mut notes)?;
            }
            if kind == Kind::Array {
                let items = node.get("items");
                // A list takes no level of its own, except one in a list, which could go on for ever.
                let nested = bare(&Node::read(items, self.root, &mut seen.to_vec()))
                    .get("type")
                    .is_some_and(|kind| kind == "array");
                let items = if nested && left == 0 {
                    json!({ "type": "array", "items": {} })
                } else {
                    let below = if nested { left - 1 } else { left };
                    Value::Object(self.shape(items, below, seen, "", self.words)?)
                };
                out.insert("items".to_owned(), items);
            }
            for key in ["format", "minimum", "maximum"] {
                let Some(value) = node.get(key) else { continue };
                let kept = if key == "format" {
                    kind == Kind::String
                        && value
                            .as_str()
                            .is_some_and(|format| utf16_len(format) <= MAX_FORMAT_CHARS)
                } else {
                    value.is_number()
                };
                if kept {
                    out.insert(key.to_owned(), value.clone());
                }
            }
        }
        let kind = if let [kind] = kinds[..] {
            Some(kind)
        } else {
            None
        };
        choose(&node.values(), kind, &mut out, &mut notes);

        let described = node
            .get("description")
            .and_then(Value::as_str)
            .filter(|_| words > 0)
            .map(|text| clip(trim(text), words))
            .unwrap_or_default();
        let text: Vec<&str> = std::iter::once(described.as_str())
            .chain(notes.iter().map(String::as_str))
            .chain([note])
            .filter(|part| !part.is_empty())
            .collect();
        if !text.is_empty() {
            out.insert("description".to_owned(), json!(text.join(" ")));
        }
        Ok(out)
    }

    /// One shape for each choice, or for each kind of a schema that takes several.
    fn branches(
        &mut self,
        node: &Node<'a>,
        kinds: &[Kind],
        left: usize,
        seen: &[&'a str],
        out: &mut Json,
        notes: &mut Vec<String>,
    ) -> Result<(), TooLarge> {
        let branches: Vec<(Node<'a>, Vec<&'a str>)> = if node.takes_choices(kinds) {
            node.choices
                .iter()
                .map(|choice| {
                    let mut seen = seen.to_vec();
                    (Node::read(Some(choice), self.root, &mut seen), seen)
                })
                .collect()
        } else {
            kinds
                .iter()
                .map(|kind| (node.only(*kind), seen.to_vec()))
                .collect()
        };
        let mut shapes = Vec::new();
        for (branch, seen) in &branches {
            shapes.push(Value::Object(if left > 0 {
                self.shape_of(branch, left - 1, seen, "", self.words)?
            } else {
                bare(branch)
            }));
        }
        out.insert("anyOf".to_owned(), Value::Array(shapes));
        if left == 0 && branches.iter().any(|(branch, _)| branch.fields().is_some()) {
            self.leave_out(node, notes);
        }
        Ok(())
    }

    fn fields(
        &mut self,
        node: &Node<'a>,
        depth: usize,
        seen: &[&'a str],
        out: &mut Json,
        notes: &mut Vec<String>,
    ) -> Result<(), TooLarge> {
        let Some(fields) = node.fields() else {
            let values = node
                .get("additionalProperties")
                .filter(|values| values.as_object().is_some_and(|values| !values.is_empty()));
            if depth > 0 && values.is_some() {
                let shape = self.shape(values, depth - 1, seen, "", self.words)?;
                out.insert("additionalProperties".to_owned(), Value::Object(shape));
            }
            return Ok(());
        };
        if depth == 0 {
            self.leave_out(node, notes);
            return Ok(());
        }
        let required = node.required();
        let mut properties = Json::new();
        for (key, field) in fields {
            let nullable = required.contains(&key.as_str())
                && Node::read(Some(field), self.root, &mut seen.to_vec()).nullable;
            let note = if nullable { MAY_BE_NULL } else { "" };
            let shape = self.shape(Some(field), depth - 1, seen, note, self.words)?;
            properties.insert(key.clone(), Value::Object(shape));
        }
        out.insert("properties".to_owned(), Value::Object(properties));
        if !required.is_empty() {
            out.insert("required".to_owned(), json!(required));
        }
        Ok(())
    }
}

/// Its kind alone.
fn bare(node: &Node<'_>) -> Json {
    let mut shape = Json::new();
    if let [kind] = node.kinds()[..] {
        shape.insert("type".to_owned(), json!(kind.name()));
        if kind == Kind::Array {
            shape.insert("items".to_owned(), json!({}));
        }
    }
    shape
}

/// The values it may take: as a list, or the first ones in words when the list is long or mixes kinds.
fn choose(values: &[&Value], kind: Option<Kind>, out: &mut Json, notes: &mut Vec<String>) {
    if values.is_empty() {
        return;
    }
    let mut chars = 0;
    let kept: Vec<&Value> = values
        .iter()
        .copied()
        .filter(|value| {
            chars += utf16_len(&stringify(value));
            chars <= MAX_CHOICE_CHARS
        })
        .collect();
    let fits = |value: &&Value| {
        Kind::of(value) == kind || (kind == Some(Kind::Number) && value.is_number())
    };
    if kept.len() == values.len()
        && !matches!(kind, Some(Kind::Object | Kind::Array))
        && values.iter().all(fits)
    {
        out.insert("enum".to_owned(), json!(values));
        return;
    }
    let more = values.len() - kept.len();
    if kept.is_empty() {
        notes.push(format!("One of {more} values too long to list here."));
        return;
    }
    let words: Vec<String> = kept
        .iter()
        .map(|value| {
            value
                .as_str()
                .map_or_else(|| stringify(value), str::to_owned)
        })
        .collect();
    let rest = if more > 0 {
        format!(", and {more} more")
    } else {
        String::new()
    };
    notes.push(format!("One of: {}{rest}.", words.join(", ")));
}

fn clip(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((at, _)) => format!("{}…", &text[..at]),
        None => text.to_owned(),
    }
}

/// The arguments in one line, for a prompt that lists the tools as text: `{"repo": string, "labels": [string]
/// (optional)}`. Names and values are quoted as JSON, so none of them can begin a line of its own.
pub fn short_form(parameters: &Value) -> String {
    let empty = Json::new();
    let properties = parameters["properties"].as_object().unwrap_or(&empty);
    let required = &parameters["required"];
    for depth in [3, 2, 1, 0] {
        let text = short_fields(properties.iter(), required, depth);
        if utf16_len(&text) <= MAX_SHORT_CHARS {
            return text;
        }
    }
    let is_needed = |(key, _): &(&String, &Value)| needs(required, key);
    if properties.iter().any(|entry| is_needed(&entry)) {
        let needed = short_fields(properties.iter().filter(is_needed), required, 0);
        if utf16_len(&needed) <= MAX_SHORT_CHARS {
            return format!("{}, ...}}", needed.strip_suffix('}').unwrap_or(&needed));
        }
    }
    "{...}".to_owned()
}

fn needs(required: &Value, key: &str) -> bool {
    required
        .as_array()
        .is_some_and(|names| names.iter().any(|name| name == key))
}

fn short_fields<'v>(
    fields: impl Iterator<Item = (&'v String, &'v Value)>,
    required: &Value,
    depth: usize,
) -> String {
    let fields: Vec<String> = fields
        .map(|(key, shape)| {
            let name = json!(key);
            let end = if needs(required, key) {
                ""
            } else {
                " (optional)"
            };
            format!("{name}: {}{end}", short(shape, depth))
        })
        .collect();
    format!("{{{}}}", fields.join(", "))
}

fn short(shape: &Value, depth: usize) -> String {
    if let Some(values) = shape["enum"].as_array() {
        let mut words: Vec<String> = values
            .iter()
            .take(MAX_SHORT_CHOICES)
            .map(stringify)
            .collect();
        if values.len() > MAX_SHORT_CHOICES {
            words.push("...".to_owned());
        }
        return words.join(" | ");
    }
    if let Some(branches) = shape["anyOf"].as_array() {
        let branches: Vec<String> = branches.iter().map(|branch| short(branch, depth)).collect();
        return branches.join(" | ");
    }
    let kind = shape["type"].as_str().unwrap_or("any");
    let items = &shape["items"];
    if depth > 0 && kind == "object" {
        if let Some(fields) = shape["properties"].as_object() {
            return short_fields(fields.iter(), &shape["required"], depth - 1);
        }
        if shape["additionalProperties"].is_object() {
            let values = short(&shape["additionalProperties"], depth - 1);
            return format!("{{\"...\": {values}}}");
        }
    }
    if kind == "array" && (items["type"].is_string() || items["anyOf"].is_array()) {
        return format!("[{}]", short(items, depth));
    }
    kind.to_owned()
}
