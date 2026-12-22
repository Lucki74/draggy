//! Spots text that looks like a credential, so a recipe never carries one.

/// Prefixes that known providers put on their keys and tokens.
const PREFIXES: &[&str] = &[
    "sk-",
    "sk_live_",
    "sk_test_",
    "rk_live_",
    "pk_live_",
    "ghp_",
    "gho_",
    "ghu_",
    "ghs_",
    "ghr_",
    "github_pat_",
    "glpat-",
    "xoxb-",
    "xoxp-",
    "xoxa-",
    "xoxs-",
    "AKIA",
    "ASIA",
    "AIza",
    "hf_",
    "npm_",
    "pypi-",
    "dop_v1_",
    "shpat_",
    "sq0atp-",
    "ya29.",
];

/// Flags whose value is a credential.
const FLAGS: &[&str] = &[
    "token",
    "api-key",
    "apikey",
    "api_key",
    "key",
    "secret",
    "password",
    "passwd",
    "pass",
    "auth",
    "authorization",
    "bearer",
    "access-token",
    "client-secret",
];

fn token_like(word: &str) -> bool {
    let keyish = |rest: &str| {
        rest.len() >= 8
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
    };
    if PREFIXES
        .iter()
        .any(|prefix| word.strip_prefix(prefix).is_some_and(keyish))
    {
        return true;
    }
    if word.starts_with("eyJ") && word.matches('.').count() == 2 && word.len() >= 24 {
        return true;
    }
    // A long run of mixed letters and digits with no other structure reads like a random key.
    word.len() >= 32
        && word
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '+' | '/' | '='))
        && word.chars().any(|c| c.is_ascii_digit())
        && word.chars().any(|c| c.is_ascii_lowercase())
        && word.chars().any(|c| c.is_ascii_uppercase())
}

fn flag_with_value(word: &str) -> bool {
    let Some(flag) = word.strip_prefix("--").or_else(|| word.strip_prefix('-')) else {
        return false;
    };
    let Some((name, value)) = flag.split_once('=') else {
        return false;
    };
    !value.is_empty() && FLAGS.contains(&name.to_ascii_lowercase().as_str())
}

/// Whether the text holds something that reads like a key, a token, a private key block or a password flag.
pub fn looks_secret(text: &str) -> bool {
    if text.contains("-----BEGIN") && text.contains("PRIVATE KEY") {
        return true;
    }
    let words: Vec<&str> = text
        .split(|c: char| {
            c.is_whitespace() || matches!(c, '"' | '\'' | '`' | ',' | ';' | '(' | ')' | '<' | '>')
        })
        .filter(|word| !word.is_empty())
        .collect();
    for (index, word) in words.iter().enumerate() {
        if token_like(word) || flag_with_value(word) {
            return true;
        }
        let bare = word.trim_start_matches('-').to_ascii_lowercase();
        let is_flag = word.starts_with('-') && FLAGS.contains(&bare.as_str());
        if is_flag
            && let Some(next) = words.get(index + 1)
            && !next.starts_with('-')
            && !next.starts_with('$')
            && !next.starts_with("${")
        {
            return true;
        }
        let lower = word.to_ascii_lowercase();
        if let Some((name, value)) = lower.split_once('=')
            && !value.is_empty()
            && !value.starts_with('$')
            && ["password", "passwd", "secret", "token", "api_key", "apikey"]
                .iter()
                .any(|key| name.ends_with(key))
        {
            return true;
        }
    }
    false
}
