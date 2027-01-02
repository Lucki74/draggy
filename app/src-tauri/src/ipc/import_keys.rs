//! Finds keys and passwords in what Claude Code and Codex keep about an MCP server, so that an import leaves them out.

use draggy_diagnostics::{is_secret_key, scrub_secrets};
use tauri::Url;

/// Flags with a value that is itself a name with a value.
const PAIR_FLAGS: [&str; 5] = ["--header", "--headers", "-H", "--env", "-e"];

/// Words in the name of an argument that only look like a key.
const HARMLESS_WORDS: [&str; 6] = [
    "author",
    "authors",
    "keyword",
    "keywords",
    "keyboard",
    "tokenizer",
];

/// What the name of a flag ends with when its value is an address.
const ADDRESS_NAMES: [&str; 9] = [
    "url",
    "uri",
    "dsn",
    "connection",
    "connection-string",
    "database",
    "db",
    "endpoint",
    "host",
];

/// Whether a variable, header or address field with this name holds a key.
pub fn is_key_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "KEY",
        "TOKEN",
        "SECRET",
        "PASSWORD",
        "AUTH",
        "BEARER",
        "CREDENTIAL",
    ]
    .iter()
    .any(|word| upper.contains(word))
        || is_secret_key(name)
}

fn starts_like_key(value: &str) -> bool {
    [
        "sk-",
        "ghp_",
        "gho_",
        "github_pat_",
        "xoxb-",
        "xoxp-",
        "AKIA",
        "Bearer ",
        "bearer ",
    ]
    .iter()
    .any(|prefix| value.starts_with(prefix))
}

/// `name=value` with a key as its value, as in the query of an address.
fn is_key_field(field: &str) -> bool {
    let Some((name, value)) = field.split_once('=') else {
        return false;
    };
    let is_name = |c: char| c.is_ascii_alphanumeric() || "-_.%".contains(c);
    let as_query = format!("?{field}");
    !value.is_empty()
        && name.chars().all(is_name)
        && (is_key_name(name) || scrub_secrets(&as_query) != as_query)
}

/// Whether what follows the `://` of an address has a password in front of the host.
fn has_password(rest: &str) -> bool {
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    match host.rsplit_once('@') {
        Some((user, _)) => user
            .split_once(':')
            .is_some_and(|(_, password)| !password.is_empty()),
        // A password with a slash in it looks like a port that is no number.
        None => {
            let port = host.rsplit_once(':').map_or("", |(_, port)| port);
            rest.contains('@')
                && !port.ends_with(']')
                && port.contains(|c: char| !c.is_ascii_digit())
        }
    }
}

fn has_address_with_key(text: &str) -> bool {
    text.split("://").skip(1).any(|rest| {
        let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\''));
        let rest = &rest[..end.unwrap_or(rest.len())];
        has_password(rest) || rest.split(['?', '&', ';', '#']).skip(1).any(is_key_field)
    })
}

/// Whether a value is or contains a key, whatever its name is. What the log hides counts as one.
pub fn holds_key(value: &str) -> bool {
    is_key_field(value.trim()) || is_like_key(value.trim())
}

/// As `holds_key`, but a name in `name=value` doesn't count.
fn is_like_key(value: &str) -> bool {
    let after_name = value.split_once('=').map_or("", |(_, after)| after);
    starts_like_key(value)
        || starts_like_key(after_name)
        || has_address_with_key(value)
        || scrub_secrets(value) != value
}

/// The value of a `--header` or `--env` flag: `Name: value`, `NAME=value`, or JSON with several.
fn pair_holds_key(pair: &str) -> bool {
    let is_key_header = |one: &str| {
        one.split_once(':').is_some_and(|(name, value)| {
            is_key_name(name.trim()) && !value.trim().is_empty() || holds_key(value)
        })
    };
    holds_key(pair) || pair.split(',').any(is_key_header)
}

/// The words of a name such as `--database-url` or `databaseUrl`, in lowercase and with `-` between them.
fn words_of(name: &str) -> String {
    let mut words = String::new();
    let mut was_lower = false;
    for c in name.trim_start_matches('-').chars() {
        if was_lower && c.is_ascii_uppercase() {
            words.push('-');
        }
        was_lower = c.is_ascii_lowercase();
        words.push(if c.is_ascii_alphanumeric() {
            c.to_ascii_lowercase()
        } else {
            '-'
        });
    }
    words
}

/// Whether an argument with this name holds a key. Less strict than `is_key_name`, because `--no-auth` and `--author`
/// are no keys and a server must not lose them.
fn is_key_argument(name: &str) -> bool {
    let words = words_of(name);
    let kept: Vec<&str> = words
        .split('-')
        .filter(|word| !HARMLESS_WORDS.contains(word))
        .collect();
    !name.starts_with("--no-") && is_key_name(&kept.join("-"))
}

/// Whether an argument is a flag of its own, `--word` or `-x`, and not a key that happens to start with a dash.
fn is_flag(arg: &str) -> bool {
    let Some(word) = arg.strip_prefix("--") else {
        let mut chars = arg.chars();
        return chars.next() == Some('-')
            && chars.next().is_some_and(|c| c.is_ascii_alphabetic())
            && chars.next().is_none();
    };
    // An `=` at the end is how many keys end.
    let (name, value) = word.split_once('=').unwrap_or((word, "x"));
    let has = |test: fn(&char) -> bool| name.chars().any(|c| test(&c));
    let digits = name.chars().filter(char::is_ascii_digit).count();
    let looks_random = digits > 0 && has(char::is_ascii_uppercase) && has(char::is_ascii_lowercase)
        || digits > 3 && name.len() > 15;
    name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c))
        && !looks_random
        && !is_like_key(name)
        && !value.trim_matches('=').is_empty()
}

/// Whether a flag plainly takes an address as its value.
fn takes_address(flag: &str) -> bool {
    let words = words_of(flag);
    flag.starts_with('-')
        && !flag.starts_with("--no-")
        && !flag.contains('=')
        && ADDRESS_NAMES.iter().any(|name| {
            words
                .strip_suffix(name)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('-'))
        })
}

/// The arguments without those that hold a key, and whether one was left out. One that holds a key goes as a whole,
/// because half an address would start the server with a wrong one. Switches such as `--read-only` always stay.
pub fn clean_args(args: Vec<String>) -> (Vec<String>, bool) {
    let mut out: Vec<String> = Vec::new();
    let mut dropped = false;
    let mut was_kept = false;
    let mut args = args.into_iter().peekable();
    while let Some(arg) = args.next() {
        let (name, value) = match arg.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (arg.as_str(), None),
        };
        let next = args.peek().map(String::as_str);
        let is_pair = PAIR_FLAGS.contains(&name);
        let is_key_flag = if is_pair {
            value.or(next).is_some_and(pair_holds_key)
        } else {
            // Without a value it holds no key, so it is a switch like `--auth`.
            let has_value = value.is_some() || next.is_some_and(|next| !is_flag(next));
            arg.starts_with('-') && is_key_argument(name) && has_value
        };
        if is_key_flag {
            if value.is_none() {
                args.next();
            }
            (dropped, was_kept) = (true, false);
            continue;
        }
        let is_harmless = is_key_name(name) && !is_key_argument(name);
        let is_key = is_like_key(arg.trim())
            || !is_harmless && is_key_field(arg.trim())
            || arg.strip_prefix("-H").is_some_and(pair_holds_key);
        if !is_key {
            out.push(arg);
            was_kept = true;
            continue;
        }
        if was_kept && arg.contains("://") && out.last().is_some_and(|flag| takes_address(flag)) {
            out.pop();
        }
        (dropped, was_kept) = (true, false);
    }
    (out, dropped)
}

/// The address without its password and key fields, and whether it had any. None when the key is in a part that the
/// address can't do without.
pub fn clean_address(address: &str) -> Option<(String, bool)> {
    if !holds_key(address) {
        return Some((address.to_owned(), false));
    }
    let mut url = Url::parse(address).ok()?;
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    url.set_fragment(None);
    let fields = url.query().unwrap_or_default().split('&');
    let kept: Vec<&str> = fields.filter(|field| !is_key_field(field)).collect();
    let kept = kept.join("&");
    url.set_query(Some(kept.as_str()).filter(|query| !query.is_empty()));
    let clean = url.to_string();
    (!holds_key(&clean)).then_some((clean, true))
}

/// The start of a command for its row. Some people write the arguments into the command, and those can hold a key.
pub fn shown_command(command: &str) -> String {
    let words = command.split_whitespace().map(str::to_owned).collect();
    let (words, dropped) = clean_args(words);
    if dropped {
        words.first().cloned().unwrap_or_default()
    } else {
        command.chars().take(60).collect()
    }
}
