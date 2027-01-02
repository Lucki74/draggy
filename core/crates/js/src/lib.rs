//! The JavaScript string and value rules the other crates copy from the TypeScript reference, kept in one place.

use serde_json::Value;

pub mod paths;
pub mod words;

/// JavaScript's `\s` set: white space and line terminators. Unlike `char::is_whitespace` it has U+FEFF, not U+0085.
pub fn is_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0B}' | '\u{0C}' | '\r' | ' ' | '\u{A0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200A}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202F}'
                | '\u{205F}'
                | '\u{3000}'
                | '\u{FEFF}'
    )
}

/// `String.prototype.trim`.
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// `String.prototype.trimStart`.
pub fn trim_start(text: &str) -> &str {
    text.trim_start_matches(is_space)
}

/// `String.prototype.trimEnd`.
pub fn trim_end(text: &str) -> &str {
    text.trim_end_matches(is_space)
}

/// The length JavaScript reports for a string: UTF-16 code units.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// `text.slice(0, units)` counted in UTF-16 code units.
/// JavaScript keeps the lone half of a split pair; Rust text cannot, so it becomes U+FFFD.
pub fn utf16_prefix(text: &str, units: usize) -> String {
    let mut used = 0;
    for (index, c) in text.char_indices() {
        if used + c.len_utf16() > units {
            let mut kept = text[..index].to_owned();
            if used < units {
                kept.push('\u{FFFD}');
            }
            return kept;
        }
        used += c.len_utf16();
    }
    text.to_owned()
}

/// `Boolean(value)`: missing, null, false, zero and the empty string are falsy.
pub fn truthy<'a>(value: impl Into<Option<&'a Value>>) -> bool {
    match value.into() {
        None | Some(Value::Null) => false,
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(number)) => number.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(_) | Value::Object(_)) => true,
    }
}

/// `String(value)`: an array joins its items with commas, and an object is `[object Object]`.
pub fn to_string(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        // Every JavaScript number is a double, so integers past 2^53 round before they print.
        Value::Number(number) => number_to_string(number.as_f64().unwrap_or(f64::NAN)),
        Value::String(text) => text.clone(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => to_string(other),
            })
            .collect::<Vec<_>>()
            .join(","),
        Value::Object(_) => "[object Object]".to_owned(),
    }
}

/// `String(value || "")`: a falsy value is the empty text.
pub fn text_or_empty<'a>(value: impl Into<Option<&'a Value>>) -> String {
    value
        .into()
        .filter(|value| truthy(*value))
        .map(to_string)
        .unwrap_or_default()
}

/// `String(x)` for a double: the shortest digits that read back, in exponent form past 1e21 or below 1e-6.
pub fn number_to_string(x: f64) -> String {
    if x.is_nan() {
        return "NaN".to_owned();
    }
    if x == 0.0 {
        return "0".to_owned();
    }
    let sign = if x < 0.0 { "-" } else { "" };
    if x.is_infinite() {
        return format!("{sign}Infinity");
    }
    // Halfway between two shortest forms JavaScript takes the even one, as rounding to that width does.
    let shortest = format!("{:e}", x.abs());
    let width = shortest
        .bytes()
        .take_while(|byte| *byte != b'e')
        .filter(u8::is_ascii_digit)
        .count();
    let rounded = format!("{:.*e}", width.saturating_sub(1), x.abs());
    let scientific = if rounded.parse::<f64>() == Ok(x.abs()) {
        rounded
    } else {
        shortest
    };
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(char::is_ascii_digit).collect();
    let count = i32::try_from(digits.len()).unwrap_or(i32::MAX);
    let point = exponent + 1;
    let at = usize::try_from(point.unsigned_abs()).unwrap_or(0);

    let body = if count <= point && point <= 21 {
        format!("{digits}{}", "0".repeat(at - digits.len()))
    } else if 0 < point && point <= 21 {
        let (whole, fraction) = digits.split_at(at);
        format!("{whole}.{fraction}")
    } else if -6 < point && point <= 0 {
        format!("0.{}{digits}", "0".repeat(at))
    } else {
        let power = point - 1;
        let power_sign = if power < 0 { '-' } else { '+' };
        let (lead, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        format!("{lead}{fraction}e{power_sign}{}", power.abs())
    };
    format!("{sign}{body}")
}

/// `Number(text)`: blank is zero, 0x, 0o and 0b integers read, and `Infinity` is the only word that does.
pub fn string_to_number(text: &str) -> f64 {
    let text = trim(text);
    if text.is_empty() {
        return 0.0;
    }
    let radix = match text.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        return radix_value(&text[2..], radix);
    }
    let (sign, unsigned) = match text.as_bytes().first() {
        Some(b'-') => (-1.0, &text[1..]),
        Some(b'+') => (1.0, &text[1..]),
        _ => (1.0, text),
    };
    if unsigned == "Infinity" {
        sign * f64::INFINITY
    } else if is_decimal_literal(unsigned) {
        unsigned.parse::<f64>().map_or(f64::NAN, |x| sign * x)
    } else {
        f64::NAN
    }
}

fn radix_value(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() {
        return f64::NAN;
    }
    digits
        .chars()
        .try_fold(0.0, |value, digit| {
            digit
                .to_digit(radix)
                .map(|digit| value * f64::from(radix) + f64::from(digit))
        })
        .unwrap_or(f64::NAN)
}

/// Digits with an optional point, then an optional exponent.
fn is_decimal_literal(text: &str) -> bool {
    let (mantissa, exponent) = match text.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (text, None),
    };
    let (whole, fraction) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |part: &str| part.bytes().all(|byte| byte.is_ascii_digit());
    let exponent_reads = exponent.is_none_or(|exponent| {
        let exponent = exponent.strip_prefix(['+', '-']).unwrap_or(exponent);
        !exponent.is_empty() && digits(exponent)
    });
    !(whole.is_empty() && fraction.is_empty())
        && digits(whole)
        && digits(fraction)
        && exponent_reads
}

/// `encodeURIComponent`: letters, digits and `-_.!~*'()` stay, and every other byte is percent encoded.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn trim_follows_ecmascript_not_rust() {
        assert_eq!(trim("\u{FEFF}\u{3000}a\u{2028}\u{FEFF}"), "a");
        assert_eq!(trim("\u{85}a\u{85}"), "\u{85}a\u{85}");
    }

    #[test]
    fn lengths_and_cuts_count_utf16_units() {
        assert_eq!(utf16_len("a\u{1F642}"), 3);
        assert_eq!(utf16_prefix("a\u{1F642}b", 3), "a\u{1F642}");
        assert_eq!(utf16_prefix("a\u{1F642}b", 2), "a\u{FFFD}");
    }

    #[test]
    fn values_read_as_javascript_reads_them() {
        assert!(!truthy(None));
        assert!(!truthy(&json!(0)));
        assert!(truthy(&json!([])));
        assert_eq!(
            to_string(&json!([1, null, "a", {}])),
            "1,,a,[object Object]"
        );
    }

    #[test]
    fn numbers_print_as_javascript_writes_them() {
        let rows = [
            (-0.0, "0"),
            (100.0, "100"),
            (123.456, "123.456"),
            (1e20, "100000000000000000000"),
            (1e21, "1e+21"),
            (1.5e300, "1.5e+300"),
            (0.000001, "0.000001"),
            (1e-7, "1e-7"),
            (-2.5e-9, "-2.5e-9"),
            (12_345_678_901_234_567_890.0, "12345678901234567000"),
            (9_007_199_254_740_993.0, "9007199254740992"),
            // Halfway between two shortest forms, the even digit wins.
            (-(1_247_398_011_445_376.0 + 0.25), "-1247398011445376.2"),
            (f64::NEG_INFINITY, "-Infinity"),
        ];
        for (value, text) in rows {
            assert_eq!(number_to_string(value), text);
        }
    }

    /// Each row is `Number(text)` as Node gives it.
    #[test]
    fn text_reads_as_javascript_reads_it() {
        let rows = [
            ("", 0.0),
            (" 7 ", 7.0),
            ("0x1A", 26.0),
            ("0o17", 15.0),
            ("0B101", 5.0),
            ("1e3", 1000.0),
            ("1.", 1.0),
            (".5", 0.5),
            ("+7", 7.0),
            ("-2.5e-3", -0.0025),
            ("-Infinity", f64::NEG_INFINITY),
            ("+Infinity", f64::INFINITY),
        ];
        for (text, expected) in rows {
            assert_eq!(string_to_number(text), expected, "Number({text:?})");
        }
        for text in [
            "inf", "infinity", "NaN", "0x", "0x+1", "-0x1A", "0x1g", "1e", "+-1", "1_000", "12px",
            ".",
        ] {
            assert!(string_to_number(text).is_nan(), "{text} should read as NaN");
        }
    }

    #[test]
    fn components_are_percent_encoded() {
        assert_eq!(encode_uri_component("a b/é'"), "a%20b%2F%C3%A9'");
    }
}
