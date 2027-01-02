//! The JavaScript coercions the reference relies on, so JSON values read the way they do in Node.

pub use draggy_js::text_or_empty as text;
pub use draggy_js::{
    number_to_string, to_string as to_js_string, trim, truthy, utf16_len, utf16_prefix,
};
use serde_json::{Number, Value};

/// `Number(value)` for JSON input. Anything that does not read as a number is NaN.
pub fn number_of(value: Option<&Value>) -> f64 {
    match value {
        None => f64::NAN,
        Some(Value::Null) => 0.0,
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => draggy_js::string_to_number(text),
        Some(_) => f64::NAN,
    }
}

/// The first truthy operand of a `||` chain, or the last one when none is truthy.
pub fn or<'a>(operands: &[Option<&'a Value>]) -> Option<&'a Value> {
    let mut last = None;
    for operand in operands {
        if truthy(*operand) {
            return *operand;
        }
        last = *operand;
    }
    last
}

fn number_text(number: &Number) -> String {
    match number.as_f64() {
        Some(x) => number_to_string(x),
        None => "NaN".to_owned(),
    }
}

/// `JSON.stringify(value)`: keys that are array indices come first in numeric order, and numbers read as JavaScript does.
pub fn stringify(value: &Value) -> String {
    let mut out = String::new();
    write_json(value, &mut out);
    out
}

fn write_json(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(number) => out.push_str(&number_text(number)),
        Value::String(text) => out.push_str(&quoted(text)),
        Value::Array(items) => {
            out.push('[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                write_json(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            let mut entries: Vec<(&String, &Value)> = map.iter().collect();
            entries.sort_by_key(|(key, _)| match array_index(key) {
                Some(index) => (0, index),
                None => (1, 0),
            });
            out.push('{');
            for (index, (key, item)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(',');
                }
                out.push_str(&quoted(key));
                out.push(':');
                write_json(item, out);
            }
            out.push('}');
        }
    }
}

fn quoted(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_default()
}

/// The value of a canonical array index (0 to 2^32 - 2), which JavaScript orders before every other key.
fn array_index(key: &str) -> Option<u64> {
    let canonical = !key.is_empty()
        && key.bytes().all(|byte| byte.is_ascii_digit())
        && (key == "0" || !key.starts_with('0'));
    if !canonical {
        return None;
    }
    key.parse::<u64>()
        .ok()
        .filter(|index| *index <= 4_294_967_294)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn numbers_read_as_javascript_writes_them() {
        assert_eq!(number_to_string(0.0), "0");
        assert_eq!(number_to_string(-0.0), "0");
        assert_eq!(number_to_string(100.0), "100");
        assert_eq!(number_to_string(123.456), "123.456");
        assert_eq!(number_to_string(0.000001), "0.000001");
        assert_eq!(number_to_string(1e21), "1e+21");
        assert_eq!(number_to_string(1.5e300), "1.5e+300");
        assert_eq!(number_to_string(1e-7), "1e-7");
        assert_eq!(number_to_string(-2.5e-9), "-2.5e-9");
        assert_eq!(number_to_string(f64::INFINITY), "Infinity");
    }

    #[test]
    fn stringify_puts_index_keys_first_in_numeric_order() {
        let value = json!({"b": 1, "10": 2, "2": 3, "a": {"y": 0, "1": 9}});
        assert_eq!(
            stringify(&value),
            r#"{"2":3,"10":2,"b":1,"a":{"1":9,"y":0}}"#
        );
    }

    #[test]
    fn a_key_past_the_array_index_range_keeps_its_place() {
        // 4294967295 is not an array index, so it is an ordinary key in insertion order.
        let value = json!({"x": 1, "4294967295": 2, "0": 3});
        assert_eq!(stringify(&value), r#"{"0":3,"x":1,"4294967295":2}"#);
    }

    #[test]
    fn a_key_with_a_leading_zero_is_not_an_index() {
        let value = json!({"b": 1, "01": 2, "0": 3});
        assert_eq!(stringify(&value), r#"{"0":3,"b":1,"01":2}"#);
    }

    #[test]
    fn stringify_writes_whole_floats_without_a_point() {
        assert_eq!(stringify(&json!([3.0, 0.5, 1e21])), "[3,0.5,1e+21]");
    }

    #[test]
    fn trim_drops_the_byte_order_mark_and_keeps_next_line() {
        assert_eq!(trim("\u{FEFF} a \u{FEFF}"), "a");
        assert_eq!(trim("\u{0085}a"), "\u{0085}a");
        assert_eq!(trim("\u{3000}\u{A0}a\u{2028}"), "a");
    }
}
