//! Secret-shaped text, secret-named fields and home-directory paths. Pure functions; the writer runs them on every line it writes.

use std::sync::LazyLock;

use regex::{Captures, Regex};

use crate::text::js_len;

/// Keystore values shorter than this are not registered: they would match ordinary words.
pub(crate) const MIN_KNOWN_SECRET: usize = 6;

/// Stands for a whole text that could not be cleaned.
const HIDDEN: &str = "[secret:unavailable]";

/// Text under this many UTF-16 units is returned as it is, as in logger.cjs.
const MIN_SCANNED_LEN: usize = 6;

/// The body of a character class for JavaScript's `\s`. The regex crate's `\s` takes U+0085 and misses U+FEFF.
const JS_SPACE: &str = r"\t\n\x0B\x0C\r \x{A0}\x{1680}\x{2000}-\x{200A}\x{2028}\x{2029}\x{202F}\x{205F}\x{3000}\x{FEFF}";

/// `(?-u:\b)` is the ASCII word boundary JavaScript uses; `{S}` stands for `JS_SPACE`.
/// Divergence: `(?i)` also folds U+017F and U+212A to ASCII here, which JavaScript does not; a test records it.
const RULES: [(&str, &str); 11] = [
    (
        r##"(?i)(authorization["']?[{S}]*[:=][{S}]*["']?)(?:(?:Bearer|Basic|Token)[{S}]+)?[^{S}"',;]+"##,
        "${1}[secret:authorization]",
    ),
    (
        r"(?-u:\b)Bearer[{S}]+[A-Za-z0-9._~+/=-]{8,}",
        "Bearer [secret:bearer]",
    ),
    (
        r"(?-u:\b)sk-ant-[A-Za-z0-9_-]{8,}",
        "[secret:anthropic-key]",
    ),
    (r"(?-u:\b)sk-[A-Za-z0-9_-]{16,}", "[secret:sk-key]"),
    (r"(?-u:\b)AIza[0-9A-Za-z_-]{30,}", "[secret:google-key]"),
    (
        r"(?-u:\b)(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,})",
        "[secret:github-token]",
    ),
    (r"(?-u:\b)hf_[A-Za-z0-9]{20,}", "[secret:hf-token]"),
    (r"(?-u:\b)xox[bp]-[A-Za-z0-9-]{10,}", "[secret:slack-token]"),
    (
        r"(?-u:\b)eyJ[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}\.[A-Za-z0-9_-]{5,}",
        "[secret:jwt]",
    ),
    (
        r##"(?i)([?&](?:key|token|access_token|refresh_token|id_token|api_key|apikey|code|client_secret|code_verifier|signature|sig|policy|key-pair-id|x-amz-[a-z-]+|x-goog-[a-z-]+|x-xet-cas-uid)=)[^&{S}"'#]+"##,
        "${1}[secret:query]",
    ),
    // The password in front of the host. With a `/`, `?` or `#` in it, only what is no port number counts.
    (
        r##"(://[^{S}"'/?#@:\[]*:)(?:[^{S}"'/?#]+|[0-9]*[^{S}"'/?#@0-9][^{S}"'/?#@]*[/?#][^{S}"'@]*)@"##,
        "${1}[secret:address]@",
    ),
];

/// Field names whose value is dropped whatever it holds. Lower-case, with `-` and `_` optional in the middle.
const SECRET_KEY: &str = r"^(?:api[-_]?key|apikey|token|access[-_]?token|refresh[-_]?token|id[-_]?token|secret|client[-_]?secret|password|passwd|authorization|cookie|set-cookie|code[-_]?verifier|credentials?)$";

/// Compiled once. `None` means a pattern did not compile, and the callers fail closed.
static RULES_COMPILED: LazyLock<Option<Vec<(Regex, &'static str)>>> = LazyLock::new(|| {
    RULES
        .iter()
        .map(|(source, replacement)| {
            Regex::new(&source.replace("{S}", JS_SPACE))
                .ok()
                .map(|regex| (regex, *replacement))
        })
        .collect()
});

static SECRET_KEY_COMPILED: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(SECRET_KEY).ok());

/// Scrubs text with the fixed patterns only.
pub fn scrub_secrets(text: &str) -> String {
    scrub_with(text, &[])
}

/// Scrubs with the patterns and every registered keystore value. A pattern that fails to compile hides the whole text.
pub(crate) fn scrub_with(text: &str, known: &[String]) -> String {
    if js_len(text) < MIN_SCANNED_LEN {
        return text.to_owned();
    }
    let Some(rules) = RULES_COMPILED.as_ref() else {
        return HIDDEN.to_owned();
    };
    let mut out = text.to_owned();
    for (regex, replacement) in rules {
        out = regex.replace_all(&out, *replacement).into_owned();
    }
    for secret in known {
        if out.contains(secret.as_str()) {
            out = out.replace(secret.as_str(), "[secret:stored]");
        }
    }
    out
}

/// True for a field whose value must never be written. Only ASCII letters fold, as JavaScript's `/i` does without `u`.
/// Fails closed: with no usable pattern, every field is dropped.
pub(crate) fn is_secret_key(key: &str) -> bool {
    SECRET_KEY_COMPILED
        .as_ref()
        .is_none_or(|regex| regex.is_match(&key.to_ascii_lowercase()))
}

const SEPARATOR: &str = r"(?:[\\/]|(?i:%5C|%2F))";

/// Nothing is after it that would make it another name.
const NAME_END: &str = r"(?-u:\b{end-half})";

/// A user name shorter than this is part of ordinary words, so it is only replaced as a folder.
const MIN_BARE_NAME: usize = 3;

/// Home folders where every system has them: `/home/x`, `/Users/x` and `C:\Users\x`, on another drive and in WSL too.
static HOME_FOLDERS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    let drive = r"(?:[\\/]{2,}[?.][\\/]+)?[A-Za-z](?::|%3[Aa])";
    let share = r"[\\/]{2,}wsl(?:\$|\.localhost)[\\/]+[^\\/\s]+";
    let mounted =
        r#"/(?:[a-z]|(?:mnt|cygdrive|media/[^/\s]+)/[^/\s"']+|(?:System/)?Volumes/[^/"']+)"#;
    let name = r#"(?:%20|%[89A-Fa-f][0-9A-Fa-f]|[^\\/\s"'`<>|:*?,;()\[\]{}%])+"#;
    Regex::new(&format!(
        r"(^|%[0-9A-Fa-f]{{2}}|[^A-Za-z0-9_.-])(?:(?:{drive}|{share}|{mounted}){SEPARATOR}+(?i:Users|home)|{SEPARATOR}(?:Users|home)){SEPARATOR}+({name})"
    ))
    .ok()
});

/// Folders beside the home folders that belong to nobody.
const SHARED_FOLDERS: [&str; 3] = ["Shared", "Public", "Default"];

/// Each of `homes` becomes `~`, and each of `names` becomes `<user>` where it stands alone. Both are found as they are,
/// escaped for JSON and encoded for a URL.
pub fn scrub_paths(text: &str, homes: &[String], names: &[String]) -> String {
    let (short, bare): (Vec<&String>, Vec<&String>) = names
        .iter()
        .filter(|name| !name.is_empty())
        .partition(|name| js_len(name) < MIN_BARE_NAME);
    let bare = any_of(bare.into_iter().map(|name| spelled(name)));
    let short = any_of(short.into_iter().map(|name| spelled(name)));
    let steps = [
        (
            any_of(homes.iter().filter_map(|home| home_pattern(home))),
            "~",
        ),
        (
            bare.map(|name| {
                format!(r"(%[0-9A-F]{{2}}|\\[nrt]|(?-u:\b{{start-half}})){name}{NAME_END}")
            }),
            "${1}<user>",
        ),
        (
            short.map(|name| format!("({SEPARATOR}){name}({SEPARATOR})")),
            "${1}<user>${2}",
        ),
    ];
    let mut out = text.to_owned();
    for (pattern, replacement) in steps {
        let Some(pattern) = pattern else {
            continue;
        };
        let Ok(regex) = Regex::new(&format!("(?i){pattern}")) else {
            return HIDDEN.to_owned();
        };
        out = regex.replace_all(&out, replacement).into_owned();
    }
    out
}

/// Every home folder in its usual place becomes `~`, whoever it belongs to.
pub fn scrub_home_folders(text: &str) -> String {
    let Some(regex) = HOME_FOLDERS.as_ref() else {
        return HIDDEN.to_owned();
    };
    let replaced = regex.replace_all(text, |found: &Captures<'_>| {
        // Windows writes them in any case.
        let shared = |folder: &&str| folder.eq_ignore_ascii_case(&found[2]);
        if SHARED_FOLDERS.iter().any(shared) {
            found[0].to_owned()
        } else {
            format!("{}~", &found[1])
        }
    });
    replaced.into_owned()
}

fn any_of(patterns: impl Iterator<Item = String>) -> Option<String> {
    let patterns: Vec<String> = patterns.collect();
    (!patterns.is_empty()).then(|| format!("(?:{})", patterns.join("|")))
}

/// Finds a home folder with any separators. One on a Windows drive is also found as `\\?\C:`, `/mnt/c` and `/c`.
/// `None` for a folder right under the root, as `/root` would be found in the middle of other paths.
fn home_pattern(home: &str) -> Option<String> {
    let home = home
        .strip_prefix(r"\\?\UNC\")
        .or_else(|| home.strip_prefix(r"\\?\"))
        .unwrap_or(home);
    let mut parts: Vec<&str> = home
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    let drive = parts
        .first()
        .and_then(|part| part.strip_suffix(':'))
        .filter(|letter| letter.len() == 1 && letter.is_ascii());
    let root = match drive {
        Some(letter) => {
            parts.remove(0);
            let letter = regex::escape(letter);
            format!(
                r"(?:(?:[\\/]{{2,}}[?.][\\/]+)?{letter}(?::|%3A){SEPARATOR}+|{SEPARATOR}(?:(?:mnt|cygdrive){SEPARATOR}+)?{letter}{SEPARATOR}+|{SEPARATOR})"
            )
        }
        None => SEPARATOR.to_owned(),
    };
    if parts.len() < 2 {
        return None;
    }
    let folders: Vec<String> = parts.into_iter().map(spelled).collect();
    let folders = folders.join(&format!("{SEPARATOR}+"));
    Some(format!("{root}{folders}{NAME_END}"))
}

/// A pattern for `name` with each character as it is, escaped for JSON or encoded for a URL.
fn spelled(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                return c.to_string();
            }
            let mut buffer = [0; 4];
            let bytes = c.encode_utf8(&mut buffer).bytes();
            let encoded: String = bytes.map(|byte| format!("%{byte:02X}")).collect();
            let mut units = [0; 2];
            let units = c.encode_utf16(&mut units).iter();
            let escaped: String = units.map(|unit| format!(r"\\+u{unit:04X}")).collect();
            let plus = if c == ' ' { r"|\+" } else { "" };
            format!(
                "(?:{}|{encoded}|{escaped}{plus})",
                regex::escape(&c.to_string())
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{
        JS_SPACE, RULES, SECRET_KEY, is_secret_key, scrub_home_folders, scrub_paths, scrub_secrets,
        scrub_with,
    };

    #[test]
    fn every_pattern_compiles() {
        for (source, _) in RULES {
            let source = source.replace("{S}", JS_SPACE);
            regex::Regex::new(&source).unwrap_or_else(|err| panic!("{source}: {err}"));
        }
        regex::Regex::new(SECRET_KEY).unwrap_or_else(|err| panic!("secret key: {err}"));
    }

    #[test]
    fn scrubs_a_key_and_keeps_the_text_around_it() {
        assert_eq!(
            scrub_secrets("x sk-ant-api03-ABCDEFGH end"),
            "x [secret:anthropic-key] end"
        );
    }

    #[test]
    fn leaves_short_text_and_word_interior_matches_alone() {
        assert_eq!(scrub_secrets("sk-abc"), "sk-abc");
        assert_eq!(
            scrub_secrets("risksk-abcdefghijklmnopqrstu"),
            "risksk-abcdefghijklmnopqrstu"
        );
    }

    #[test]
    fn registered_values_are_dropped_wherever_they_appear() {
        let known = ["plain-looking-value".to_owned()];
        assert_eq!(
            scrub_with("token plain-looking-value here", &known),
            "token [secret:stored] here"
        );
    }

    #[test]
    fn secret_named_fields_are_detected_in_any_case_and_spelling() {
        for key in [
            "apiKey",
            "api_key",
            "API-KEY",
            "access_token",
            "set-cookie",
            "code_verifier",
            "credentials",
        ] {
            assert!(is_secret_key(key), "{key}");
        }
        for key in ["code", "model", "tokenCount", "path"] {
            assert!(!is_secret_key(key), "{key}");
        }
    }

    #[test]
    fn key_names_fold_only_ascii_letters() {
        assert!(!is_secret_key("\u{017F}ecret"));
        assert!(!is_secret_key("accessTo\u{212A}en"));
    }

    #[test]
    fn whitespace_before_a_bearer_token_follows_javascript_s_space_class() {
        assert_eq!(
            scrub_secrets("Bearer\u{FEFF}abcdefgh12345678"),
            "Bearer [secret:bearer]"
        );
        assert_eq!(
            scrub_secrets("Bearer\u{0085}abcdefgh12345678"),
            "Bearer\u{0085}abcdefgh12345678"
        );
    }

    #[test]
    fn a_long_s_is_matched_by_the_key_name_where_javascript_does_not_fold_it() {
        // Divergence: JavaScript leaves `ſig` alone, Rust folds it to `sig` and scrubs it. Over-matching is the safe side.
        assert_eq!(
            scrub_secrets("https://x.test/a?ſig=abcdefghijk"),
            "https://x.test/a?ſig=[secret:query]"
        );
    }

    fn owned(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn home_and_user_are_replaced_in_every_separator_style() {
        let home = ["C:", "Users", "jdoe"].join("\\");
        let text = format!(
            "{home}\\x C:/Users/jdoe/y {{\"p\":\"{}\"}}",
            home.replace('\\', "\\\\")
        );
        assert_eq!(
            scrub_paths(&text, &[home], &owned(&["jdoe"])),
            "~\\x ~/y {\"p\":\"~\"}"
        );
        assert_eq!(
            scrub_paths("owner jdoe jdoeson", &[], &owned(&["jdoe"])),
            "owner <user> jdoeson"
        );
        assert_eq!(scrub_paths("me and my", &[], &owned(&["me"])), "me and my");
    }

    #[test]
    fn every_home_and_name_of_the_person_is_replaced() {
        let homes = owned(&[
            r"C:\Users\Anna Maria",
            r"\\?\C:\Users\ANNAMA~1",
            "/var/home/anna",
        ]);
        let names = owned(&["Anna Maria", "anna", "am"]);
        let text = r"C:\Users\Anna Maria\x c:\users\annama~1\AppData /var/home/anna/x by Anna Maria (Anna) am";
        assert_eq!(
            scrub_paths(text, &homes, &names),
            r"~\x ~\AppData ~/x by <user> (<user>) am"
        );
        assert_eq!(
            scrub_paths(r"/Users/Ren\u00e9e/x", &owned(&["/Users/Renée"]), &[]),
            "~/x"
        );
    }

    #[test]
    fn a_home_folder_in_its_usual_place_is_replaced_without_knowing_the_name() {
        for (text, expected) in [
            (r"\\wsl$\Ubuntu\home\bob\x", r"~\x"),
            (r"//wsl.localhost/Ubuntu-24.04/home/bob/x", "~/x"),
            (
                r#"{"p":"\\\\wsl.localhost\\Ubuntu\\home\\bob\\x"}"#,
                r#"{"p":"~\\x"}"#,
            ),
            ("open /home/bob: denied", "open ~: denied"),
            ("file:///home/bob/x", "file://~/x"),
            ("p=%2Fhome%2Fbob%2Fx", "p=~%2Fx"),
            ("/home/ren%C3%A9e%20roy/x", "~/x"),
            (r"D:\Users\bob\x d:\users\bob", r"~\x ~"),
            ("/mnt/d/Users/bob/x", "~/x"),
            ("/Volumes/Old Mac/Users/bob/x", "~/x"),
            ("/home/a:/home/b", "~:~"),
        ] {
            assert_eq!(scrub_home_folders(text), expected, "{text}");
        }
    }

    #[test]
    fn a_folder_that_only_looks_like_a_home_stays() {
        for text in [
            "https://site.test/home/page",
            "https://api.site.test/users/42",
            "GET /users/42",
            "/Users/Shared/x",
            r"C:\Users\Public\x",
            "./home/x",
            "/opt/home/x",
        ] {
            assert_eq!(scrub_home_folders(text), text);
        }
    }
}
