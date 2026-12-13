//! Where a command runs and what typing into a task sends, from `app/src/tools/commands.ts` and `tasks.ts`.

use serde_json::Value;

use crate::permissions::PermissionMode;
use crate::prompts::CommandSandbox;

pub const RUN_COMMAND: &str = "run_command";
pub const REQUEST_OUTSIDE_SANDBOX: &str = "request_outside_sandbox";
pub const TASK_INPUT: &str = "task_input";

/// `sandboxOptions` in commands.ts: whether a command of a turn that started at `place` runs on this computer.
/// `outside` is a call that asked to leave the sandbox and was allowed to.
pub fn runs_on_host(mode: PermissionMode, place: Option<CommandSandbox>, outside: bool) -> bool {
    outside
        || matches!(place, Some(CommandSandbox::Host | CommandSandbox::Mac))
        || (place.is_none() && mode == PermissionMode::Auto)
}

const KEYS: [(&str, &str); 13] = [
    ("enter", "\r"),
    ("tab", "\t"),
    ("esc", "\u{1b}"),
    ("escape", "\u{1b}"),
    ("ctrl+c", "\u{3}"),
    ("ctrl+d", "\u{4}"),
    ("ctrl+z", "\u{1a}"),
    ("up", "\u{1b}[A"),
    ("down", "\u{1b}[B"),
    ("right", "\u{1b}[C"),
    ("left", "\u{1b}[D"),
    ("space", " "),
    ("backspace", "\u{7f}"),
];

fn key(name: &str) -> Option<&'static str> {
    let name = name.trim().to_lowercase();
    KEYS.iter()
        .find(|(known, _)| *known == name)
        .map(|(_, bytes)| *bytes)
}

fn typed(args: &Value) -> &str {
    args.get("text").and_then(Value::as_str).unwrap_or_default()
}

/// `inputFor` in tasks.ts: the text, then Enter unless told otherwise, or one named key. `None` when there is nothing
/// to type or the key is unknown.
pub fn input_for(args: &Value) -> Option<String> {
    let named = args.get("key").and_then(Value::as_str);
    let pressed = named.and_then(key);
    let typed = typed(args);
    if named.is_some() && pressed.is_none() {
        return None;
    }
    match pressed {
        Some(pressed) if typed.is_empty() => Some(pressed.to_owned()),
        None if typed.is_empty() => None,
        _ => {
            let enter = if args.get("enter") == Some(&Value::Bool(false)) {
                ""
            } else {
                "\r"
            };
            Some(format!("{typed}{enter}"))
        }
    }
}

/// `isHarmlessInput` in tasks.ts: y, n, yes or no sent with Enter, or a known key. Anything else typed into a task is
/// a command in all but name.
pub fn is_harmless_input(args: &Value) -> bool {
    let typed = typed(args).trim().to_lowercase();
    if !typed.is_empty() {
        return matches!(typed.as_str(), "y" | "n" | "yes" | "no")
            && args.get("enter") != Some(&Value::Bool(false));
    }
    args.get("key")
        .and_then(Value::as_str)
        .is_some_and(|name| key(name).is_some())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn input_is_the_text_with_enter_or_one_key() {
        assert_eq!(input_for(&json!({"text": "y"})).as_deref(), Some("y\r"));
        assert_eq!(
            input_for(&json!({"text": "ls", "enter": false})).as_deref(),
            Some("ls")
        );
        assert_eq!(
            input_for(&json!({"key": " Ctrl+C "})).as_deref(),
            Some("\u{3}")
        );
        assert_eq!(
            input_for(&json!({"text": "q", "key": "enter"})).as_deref(),
            Some("q\r")
        );
        assert_eq!(input_for(&json!({"key": "f13"})), None);
        assert_eq!(input_for(&json!({})), None);
    }

    #[test]
    fn only_yes_no_and_keys_are_harmless() {
        assert!(is_harmless_input(&json!({"text": " Yes "})));
        assert!(is_harmless_input(&json!({"key": "esc"})));
        assert!(!is_harmless_input(&json!({"text": "y", "enter": false})));
        assert!(!is_harmless_input(&json!({"text": "rm -rf ."})));
        assert!(!is_harmless_input(&json!({"key": "f13"})));
    }
}
