//! Key specs for the browser pane, such as "Control+A", "Enter" or "F5", parsed as browserInput.cjs does.

use std::fmt;

/// The names a spec may use, then the DOM key, the DOM code and the Windows key code. Chrome leaves out
/// what a key does by itself, such as moving the caret or submitting a form, when the last is missing.
const NAMED_KEYS: &[(&str, &str, &str, u32)] = &[
    ("enter", "Enter", "Enter", 13),
    ("return", "Enter", "Enter", 13),
    ("tab", "Tab", "Tab", 9),
    ("escape", "Escape", "Escape", 27),
    ("esc", "Escape", "Escape", 27),
    ("backspace", "Backspace", "Backspace", 8),
    ("delete", "Delete", "Delete", 46),
    ("space", " ", "Space", 32),
    ("insert", "Insert", "Insert", 45),
    ("up", "ArrowUp", "ArrowUp", 38),
    ("arrowup", "ArrowUp", "ArrowUp", 38),
    ("down", "ArrowDown", "ArrowDown", 40),
    ("arrowdown", "ArrowDown", "ArrowDown", 40),
    ("left", "ArrowLeft", "ArrowLeft", 37),
    ("arrowleft", "ArrowLeft", "ArrowLeft", 37),
    ("right", "ArrowRight", "ArrowRight", 39),
    ("arrowright", "ArrowRight", "ArrowRight", 39),
    ("home", "Home", "Home", 36),
    ("end", "End", "End", 35),
    ("pageup", "PageUp", "PageUp", 33),
    ("pagedown", "PageDown", "PageDown", 34),
];

/// The Windows key code of F1. F2 to F12 follow it.
const F1_CODE: u32 = 112;

/// Modifier names as the CDP `Input` domain spells them.
const MODIFIERS: &[(&str, &str)] = &[
    ("control", "control"),
    ("ctrl", "control"),
    ("shift", "shift"),
    ("alt", "alt"),
    ("option", "alt"),
    ("meta", "meta"),
    ("cmd", "meta"),
    ("command", "meta"),
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyError {
    pub code: &'static str,
    pub message: String,
}

impl fmt::Display for KeyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKey {
    pub key: String,
    /// The DOM code and the Windows key code. None for a character that is not a Latin letter or a digit.
    pub code: Option<(String, u32)>,
    pub modifiers: Vec<&'static str>,
    pub char: Option<String>,
}

/// A key that can work what has the focus instead of only typing or moving.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Activation {
    Enter,
    Space,
}

impl ParsedKey {
    /// Enter or Space, with or without modifiers. None for any other key.
    pub fn activation(&self) -> Option<Activation> {
        match self.key.as_str() {
            "Enter" => Some(Activation::Enter),
            " " => Some(Activation::Space),
            _ => None,
        }
    }

    fn held(&self, name: &str) -> bool {
        self.modifiers.contains(&name)
    }

    /// True when control or meta is held, which makes a shortcut of the key instead of text.
    pub fn is_command(&self) -> bool {
        self.held("control") || self.held("meta")
    }

    /// True for the copy, cut and paste shortcuts of any system. They reach the user's own clipboard.
    pub fn uses_clipboard(&self) -> bool {
        match self.key.to_ascii_lowercase().as_str() {
            "c" | "x" | "v" => self.is_command(),
            "insert" => self.is_command() || self.held("shift"),
            "delete" => self.held("shift"),
            _ => false,
        }
    }

    /// The edit a shortcut stands for. Chrome on macOS makes these edits only when they are named.
    pub fn edit_command(&self) -> Option<&'static str> {
        if !self.is_command() || self.held("alt") {
            return None;
        }
        match (self.key.as_str(), self.held("shift")) {
            ("a", false) => Some("selectAll"),
            ("z", false) => Some("undo"),
            ("Z", true) | ("y", false) => Some("redo"),
            _ => None,
        }
    }
}

fn modifier(name: &str) -> Option<&'static str> {
    let lower = name.trim().to_lowercase();
    MODIFIERS.iter().find(|(k, _)| *k == lower).map(|(_, v)| *v)
}

/// Modifier list from a call's options; a bad name is an `invalid_input` error.
pub fn modifiers_of(names: &[&str]) -> Result<Vec<&'static str>, KeyError> {
    names
        .iter()
        .map(|name| {
            modifier(name).ok_or_else(|| KeyError {
                code: "invalid_input",
                message: format!("\"{name}\" is not a modifier key."),
            })
        })
        .collect()
}

/// The key and the modifiers held with it. A trailing `+` names the plus key.
pub fn parse_key(spec: &str) -> Result<ParsedKey, KeyError> {
    let text = spec.trim();
    if text.is_empty() {
        return Err(KeyError {
            code: "invalid_key",
            message: "No key was given.".to_owned(),
        });
    }
    let mut parts: Vec<&str> = match text.strip_suffix('+') {
        Some(head) if !head.is_empty() => {
            // The plus before the key only joins it to what is held.
            let held = head.strip_suffix('+').unwrap_or(head);
            held.split('+').chain(["+"]).collect()
        }
        _ => text.split('+').collect(),
    };
    let key_part = parts.pop().unwrap_or_default().trim();
    let mut modifiers = Vec::new();
    for name in parts.into_iter().filter(|p| !p.is_empty()) {
        let known = modifier(name).ok_or_else(|| KeyError {
            code: "invalid_key",
            message: format!("\"{name}\" is not a modifier key."),
        })?;
        modifiers.push(known);
    }
    let lower = key_part.to_lowercase();
    if let Some((_, key, code, windows)) = NAMED_KEYS.iter().find(|(k, ..)| *k == lower) {
        let char = match *key {
            " " => Some(" "),
            "Enter" => Some("\r"),
            _ => None,
        };
        return Ok(ParsedKey {
            key: (*key).to_owned(),
            code: Some(((*code).to_owned(), *windows)),
            modifiers,
            char: char.map(str::to_owned),
        });
    }
    if let Some(number) = function_key(&lower) {
        let key = lower.to_uppercase();
        return Ok(ParsedKey {
            code: Some((key.clone(), F1_CODE + number - 1)),
            key,
            modifiers,
            char: None,
        });
    }
    if key_part.chars().count() == 1 {
        let mut parsed = ParsedKey {
            key: key_part.to_owned(),
            code: character_code(key_part),
            modifiers,
            char: Some(key_part.to_owned()),
        };
        // Pages look for "a" on Control+A, and for "A" only when Shift is held too.
        if parsed.is_command() {
            parsed.key = if parsed.held("shift") {
                key_part.to_ascii_uppercase()
            } else {
                key_part.to_ascii_lowercase()
            };
        }
        return Ok(parsed);
    }
    Err(KeyError {
        code: "invalid_key",
        message: format!("\"{key_part}\" is not a key Draggy knows."),
    })
}

/// The DOM code and the Windows key code of a Latin letter or a digit.
fn character_code(character: &str) -> Option<(String, u32)> {
    let upper = character.to_ascii_uppercase();
    let byte = *upper.as_bytes().first()?;
    match byte {
        b'A'..=b'Z' => Some((format!("Key{upper}"), u32::from(byte))),
        b'0'..=b'9' => Some((format!("Digit{upper}"), u32::from(byte))),
        _ => None,
    }
}

/// The number of a function key, F1 to F12 only.
fn function_key(lower: &str) -> Option<u32> {
    lower
        .strip_prefix('f')
        .filter(|n| !n.starts_with('0') && n.len() <= 2)
        .and_then(|n| n.parse::<u32>().ok())
        .filter(|n| (1..=12).contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn named_keys_carry_the_names_and_codes_chrome_acts_on() {
        for (spec, key, code, windows) in [
            ("Enter", "Enter", "Enter", 13),
            ("Return", "Enter", "Enter", 13),
            ("ArrowUp", "ArrowUp", "ArrowUp", 38),
            ("Down", "ArrowDown", "ArrowDown", 40),
            ("left", "ArrowLeft", "ArrowLeft", 37),
            ("ArrowRight", "ArrowRight", "ArrowRight", 39),
            ("Backspace", "Backspace", "Backspace", 8),
            ("space", " ", "Space", 32),
        ] {
            let parsed = parse_key(spec).unwrap();
            assert_eq!(parsed.key, key, "{spec}");
            assert_eq!(parsed.code, Some((code.to_owned(), windows)), "{spec}");
        }
        assert_eq!(parse_key("Enter").unwrap().char.as_deref(), Some("\r"));
        assert!(parse_key("ArrowUp").unwrap().char.is_none());
    }

    #[test]
    fn space_is_a_character() {
        let key = parse_key("space").unwrap();
        assert_eq!(key.key, " ");
        assert_eq!(key.char.as_deref(), Some(" "));
    }

    #[test]
    fn only_enter_and_space_work_what_has_the_focus() {
        let activation = |spec: &str| parse_key(spec).unwrap().activation();
        for spec in ["Enter", "return", "Control+Enter", "Shift+Return"] {
            assert_eq!(activation(spec), Some(Activation::Enter), "{spec}");
        }
        for spec in ["space", "Shift+Space"] {
            assert_eq!(activation(spec), Some(Activation::Space), "{spec}");
        }
        for spec in ["Tab", "Escape", "ArrowDown", "a", "F5"] {
            assert_eq!(activation(spec), None, "{spec}");
        }
    }

    #[test]
    fn modifiers_are_collected_and_aliased() {
        let key = parse_key("Ctrl+Cmd+A").unwrap();
        assert_eq!(key.key, "a");
        assert_eq!(key.modifiers, vec!["control", "meta"]);
        assert_eq!(key.char.as_deref(), Some("A"));
    }

    #[test]
    fn letters_and_digits_carry_their_codes() {
        let code = |spec: &str| parse_key(spec).unwrap().code;
        assert_eq!(code("Control+a"), Some(("KeyA".to_owned(), 65)));
        assert_eq!(code("Meta+Z"), Some(("KeyZ".to_owned(), 90)));
        assert_eq!(code("7"), Some(("Digit7".to_owned(), 55)));
        assert_eq!(code("/"), None);
        assert_eq!(code("é"), None);
        assert_eq!(parse_key("A").unwrap().key, "A");
        assert_eq!(parse_key("Control+Shift+z").unwrap().key, "Z");
    }

    #[test]
    fn every_clipboard_shortcut_is_known() {
        let clipboard = |spec: &str| parse_key(spec).unwrap().uses_clipboard();
        for spec in [
            "Control+C",
            "Meta+c",
            "Control+x",
            "Cmd+V",
            "Control+Shift+V",
            "Meta+Alt+Shift+v",
            "Control+Insert",
            "Shift+Insert",
            "Shift+Delete",
        ] {
            assert!(clipboard(spec), "{spec}");
        }
        for spec in ["c", "Shift+V", "Alt+x", "Insert", "Delete", "Control+A"] {
            assert!(!clipboard(spec), "{spec}");
        }
    }

    #[test]
    fn edit_shortcuts_name_their_edit() {
        let edit = |spec: &str| parse_key(spec).unwrap().edit_command();
        assert_eq!(edit("Control+A"), Some("selectAll"));
        assert_eq!(edit("Meta+a"), Some("selectAll"));
        assert_eq!(edit("Control+Z"), Some("undo"));
        assert_eq!(edit("Meta+Shift+z"), Some("redo"));
        assert_eq!(edit("Control+Y"), Some("redo"));
        for spec in [
            "a",
            "Shift+A",
            "Control+Shift+A",
            "Control+Alt+Z",
            "Control+V",
        ] {
            assert_eq!(edit(spec), None, "{spec}");
        }
    }

    #[test]
    fn a_trailing_plus_after_any_character_is_read() {
        let key = parse_key("Control+").unwrap();
        assert_eq!((key.key.as_str(), key.modifiers), ("+", vec!["control"]));
        for (spec, wrong) in [("é+", "é"), ("Ctrl+é+", "é"), ("€++", "€")] {
            let error = parse_key(spec).unwrap_err();
            assert_eq!(error.message, format!("\"{wrong}\" is not a modifier key."));
        }
    }

    #[test]
    fn trailing_plus_is_the_plus_key() {
        let key = parse_key("Control++").unwrap();
        assert_eq!(key.key, "+");
        assert_eq!(key.modifiers, vec!["control"]);
    }

    #[test]
    fn function_keys_are_upper_cased() {
        let key = parse_key("f12").unwrap();
        assert_eq!(key.key, "F12");
        assert_eq!(key.code, Some(("F12".to_owned(), 123)));
        assert!(key.char.is_none());
        assert!(parse_key("F13").is_err());
        assert!(parse_key("F0").is_err());
    }

    #[test]
    fn bad_specs_are_refused() {
        assert_eq!(parse_key("  ").unwrap_err().message, "No key was given.");
        assert_eq!(
            parse_key("Hyper+A").unwrap_err().message,
            "\"Hyper\" is not a modifier key."
        );
        let unknown = parse_key("Launch").unwrap_err();
        assert_eq!(unknown.code, "invalid_key");
        assert_eq!(unknown.message, "\"Launch\" is not a key Draggy knows.");
    }

    #[test]
    fn modifier_lists_reject_unknown_names() {
        assert_eq!(
            modifiers_of(&["Shift", "option"]).unwrap(),
            vec!["shift", "alt"]
        );
        let error = modifiers_of(&["super"]).unwrap_err();
        assert_eq!(error.code, "invalid_input");
        assert_eq!(error.message, "\"super\" is not a modifier key.");
    }
}
