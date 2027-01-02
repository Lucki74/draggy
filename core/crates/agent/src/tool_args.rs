//! What a connected tool's server gets of a call the model wrote. The tools and the permission check both read a call this
//! way, so what was checked is what is sent. The twin is `fromText` in app/src/tools/mcpSchema.ts.

use serde_json::{Map, Value, json};

type Json = Map<String, Value>;

/// The largest whole number JavaScript keeps exact.
const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// The kind of value an argument takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    String,
    Integer,
    Number,
    Boolean,
    Array,
    Object,
}

impl Kind {
    const ALL: [Self; 6] = [
        Self::String,
        Self::Integer,
        Self::Number,
        Self::Boolean,
        Self::Array,
        Self::Object,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::String => "string",
            Self::Integer => "integer",
            Self::Number => "number",
            Self::Boolean => "boolean",
            Self::Array => "array",
            Self::Object => "object",
        }
    }

    pub fn named(name: &Value) -> Option<Self> {
        let name = name.as_str()?;
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }

    /// `None` for null.
    pub fn of(value: &Value) -> Option<Self> {
        Some(match value {
            Value::Null => return None,
            Value::Bool(_) => Self::Boolean,
            Value::Number(number) if number.as_f64().is_some_and(|n| n.fract() == 0.0) => {
                Self::Integer
            }
            Value::Number(_) => Self::Number,
            Value::String(_) => Self::String,
            Value::Array(_) => Self::Array,
            Value::Object(_) => Self::Object,
        })
    }

    fn takes(self, value: &Value) -> bool {
        match self {
            Self::Number => value.is_number(),
            Self::Integer => {
                Self::of(value) == Some(Self::Integer)
                    && value.as_f64().is_some_and(|n| n.abs() <= MAX_SAFE_INTEGER)
            }
            _ => Self::of(value) == Some(self),
        }
    }

    pub fn distinct(kinds: Vec<Self>) -> Vec<Self> {
        let mut kept = Vec::new();
        for kind in kinds {
            if !kept.contains(&kind) {
                kept.push(kind);
            }
        }
        kept
    }
}

/// Empty where a choice takes anything.
fn kinds_taken(shape: &Value) -> Vec<Kind> {
    if let Some(kind) = Kind::named(&shape["type"]) {
        return vec![kind];
    }
    let branches = shape["anyOf"].as_array().into_iter().flatten();
    let kinds: Option<Vec<Kind>> = branches
        .map(|branch| Kind::named(&branch["type"]))
        .collect();
    Kind::distinct(kinds.unwrap_or_default())
}

/// The arguments of a call with what the model wrote as text turned into the kind the tool takes, however deep: a model
/// may write a list, an object or a number that way, and a validating server refuses text there.
pub fn from_text(args: &Value, parameters: &Value) -> Result<Value, String> {
    let args = args.as_object().cloned().unwrap_or_default();
    with_fields(args, &parameters["properties"]).map(Value::Object)
}

/// The arguments as the server gets them. A call that can't be read that way is never sent.
pub fn sent_args(args: &Value, parameters: &Value) -> Value {
    from_text(args, parameters).unwrap_or_else(|_| args.clone())
}

fn with_fields(fields: Json, shapes: &Value) -> Result<Json, String> {
    fields
        .into_iter()
        .map(|(key, value)| {
            let value = match shapes.get(&key) {
                Some(shape) => with_kind(&key, value, shape)?,
                None => value,
            };
            Ok((key, value))
        })
        .collect()
}

fn with_kind(key: &str, value: Value, shape: &Value) -> Result<Value, String> {
    let meant = match value {
        Value::String(text) => meant_by(key, text, &kinds_taken(shape))?,
        other => other,
    };
    let given = |part: &str| shape.get(part).filter(|part| part.is_object());
    match meant {
        Value::Array(list) if given("items").is_some() => list
            .into_iter()
            .map(|item| with_kind(key, item, &shape["items"]))
            .collect(),
        Value::Object(fields) if given("properties").is_some() => {
            with_fields(fields, &shape["properties"]).map(Value::Object)
        }
        Value::Object(fields) if given("additionalProperties").is_some() => fields
            .into_iter()
            .map(|(name, item)| {
                let item = with_kind(&name, item, &shape["additionalProperties"])?;
                Ok((name, item))
            })
            .collect::<Result<Json, String>>()
            .map(Value::Object),
        other => Ok(other),
    }
}

fn meant_by(key: &str, text: String, allowed: &[Kind]) -> Result<Value, String> {
    if allowed.is_empty() || allowed.contains(&Kind::String) {
        return Ok(Value::String(text));
    }
    match serde_json::from_str::<Value>(&text) {
        Ok(meant) if allowed.iter().any(|kind| kind.takes(&meant)) => Ok(whole(meant)),
        _ if allowed.contains(&Kind::Array) || allowed.contains(&Kind::Object) => {
            let names: Vec<&str> = allowed.iter().map(|kind| kind.name()).collect();
            Err(format!("{key} must be JSON ({})", names.join(" or ")))
        }
        _ => Ok(Value::String(text)),
    }
}

/// "3.0" is the whole number 3, as JavaScript writes it; a strict server refuses 3.0 for an integer.
fn whole(value: Value) -> Value {
    let short = value
        .as_f64()
        .filter(|_| value.is_f64() && Kind::Integer.takes(&value));
    match short {
        #[expect(clippy::cast_possible_truncation, reason = "a whole number below 2^53")]
        Some(number) => json!(number as i64),
        None => value,
    }
}
