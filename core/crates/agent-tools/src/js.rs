//! JavaScript conversions the tools copy from the reference, so a result reads the same in both.

use serde_json::Value;

/// `String(value)`: a missing argument reads as `undefined`, as the reference prints it.
pub(crate) fn string(value: Option<&Value>) -> String {
    match value {
        None => "undefined".to_owned(),
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number_text(number.as_f64().unwrap_or(f64::NAN)),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| match item {
                Value::Null => String::new(),
                other => string(Some(other)),
            })
            .collect::<Vec<_>>()
            .join(","),
        Some(Value::Object(_)) => "[object Object]".to_owned(),
        Some(other) => other.to_string(),
    }
}

/// `String(value ?? "")`.
pub(crate) fn string_or_empty(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => String::new(),
        other => string(other),
    }
}

/// How JavaScript prints a number with no fraction or exponent beyond what it needs.
pub(crate) fn number_text(value: f64) -> String {
    if value.is_finite() && value.fract() == 0.0 && value.abs() < 1e21 {
        format!("{value:.0}")
    } else {
        value.to_string()
    }
}

/// `Number(value)`: NaN for anything that is not a number, a numeric string, a boolean or null.
pub(crate) fn number(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(f64::NAN),
        Some(Value::String(text)) => {
            let trimmed = text.trim();
            if trimmed.is_empty() {
                0.0
            } else {
                trimmed.parse::<f64>().unwrap_or(f64::NAN)
            }
        }
        Some(Value::Bool(flag)) => f64::from(u8::from(*flag)),
        Some(Value::Null) => 0.0,
        _ => f64::NAN,
    }
}

/// True for an argument that is absent, null or an empty string, as the reference tests `!== undefined && !== null && !== ""`.
pub(crate) fn is_blank(value: Option<&Value>) -> bool {
    matches!(value, None | Some(Value::Null)) || value.and_then(Value::as_str) == Some("")
}

/// `Math.round`: halves go up.
pub(crate) fn round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// `value.toFixed(digits)` for finite values below 1e21: the exact binary value rounded, ties going up.
pub(crate) fn to_fixed(value: f64, digits: usize) -> String {
    if !value.is_finite() {
        return number_text(value);
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // A double has at most 1074 fractional digits, so this expansion is exact and rounding it is not a guess.
    let exact = format!("{:.1074}", value.abs());
    let (whole, fraction) = exact.split_once('.').unwrap_or((exact.as_str(), ""));
    let mut kept: Vec<u8> = whole.bytes().map(|byte| byte - b'0').collect();
    let mut shown: Vec<u8> = fraction
        .bytes()
        .take(digits)
        .map(|byte| byte - b'0')
        .collect();
    shown.resize(digits, 0);
    let round_up = fraction
        .as_bytes()
        .get(digits)
        .is_some_and(|byte| *byte >= b'5');
    kept.extend(shown);
    if round_up {
        let mut carry = true;
        for digit in kept.iter_mut().rev() {
            if !carry {
                break;
            }
            if *digit == 9 {
                *digit = 0;
            } else {
                *digit += 1;
                carry = false;
            }
        }
        if carry {
            kept.insert(0, 1);
        }
    }
    let split = kept.len() - digits;
    let mut text = String::with_capacity(kept.len() + 2);
    text.push_str(sign);
    for (at, digit) in kept.iter().enumerate() {
        if at == split && digits > 0 {
            text.push('.');
        }
        text.push(char::from(b'0' + digit));
    }
    text
}

/// `text.slice(0, units)` counted in UTF-16 code units, never splitting a character.
pub(crate) fn take_units(text: &str, units: usize) -> String {
    let mut used = 0;
    text.chars()
        .take_while(|character| {
            used += character.len_utf16();
            used <= units
        })
        .collect()
}

/// `text.length`: UTF-16 code units.
pub(crate) fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn to_fixed_rounds_exact_ties_up_like_javascript() {
        assert_eq!(to_fixed(0.25, 1), "0.3");
        assert_eq!(to_fixed(1.005, 2), "1.00");
        assert_eq!(to_fixed(67.5, 1), "67.5");
        assert_eq!(to_fixed(3.0, 3), "3.000");
    }

    #[test]
    fn conversions_match_javascript() {
        assert_eq!(string(Some(&json!(3))), "3");
        assert_eq!(string(Some(&json!("v1"))), "v1");
        assert_eq!(string(None), "undefined");
        assert!(number(None).is_nan());
        assert_eq!(number(Some(&json!(" 4 "))), 4.0);
        assert_eq!(number(Some(&json!(""))), 0.0);
        assert!(number(Some(&json!("x"))).is_nan());
        assert_eq!(round(2.5), 3.0);
        assert_eq!(take_units("a😀b", 2), "a");
        assert_eq!(units("a😀b"), 4);
    }
}
