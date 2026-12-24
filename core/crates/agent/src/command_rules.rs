//! How a shell command is read for permissions: command boundaries and what "always allow" remembers.
//! A command that cannot be read safely is never covered by a grant. Port of `src/agent/commandRules.ts`.

use std::sync::OnceLock;

use crate::js::{CaseFold, Flags, JsRegex, cached, is_js_space, trim_js};

/// The grammars a command can be written in. Each reads quoting, grouping and redirects its own way. `Any` is a shell
/// the runner may swap for another, so a line must read the same in all three.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    Bash,
    Pwsh,
    Cmd,
    Any,
}

/// The grammar for a shell name. Any other name, or none, may run in any of the three.
pub fn dialect_for(shell: Option<&str>) -> Dialect {
    match shell.unwrap_or("").to_lowercase().as_str() {
        "bash" | "sh" | "zsh" => Dialect::Bash,
        "pwsh" | "powershell" => Dialect::Pwsh,
        "cmd" => Dialect::Cmd,
        _ => Dialect::Any,
    }
}

/// Words kept by "always allow": "npm run" covers every script. gh keeps three, "gh pr list" rather than "gh pr",
/// which would allow merging.
const PREFIX_WORDS: usize = 2;
const LONG_PREFIX: &[&str] = &["gh"];

static BASH_REDIRECTS: OnceLock<Option<JsRegex>> = OnceLock::new();
static PWSH_REDIRECTS: OnceLock<Option<JsRegex>> = OnceLock::new();
static CMD_REDIRECTS: OnceLock<Option<JsRegex>> = OnceLock::new();
static BASH_QUOTED: OnceLock<Option<JsRegex>> = OnceLock::new();
static PWSH_QUOTED: OnceLock<Option<JsRegex>> = OnceLock::new();
static CMD_QUOTED: OnceLock<Option<JsRegex>> = OnceLock::new();

// Writing output to nowhere, or folding errors into output, changes nothing on disk. In PowerShell "/dev/null" is a
// real path on the current drive, and in bash "$null" is an empty variable.
const BASH_REDIRECTS_SOURCE: &str = r"\s*(?:\d|&)?>\s*(?:&\d|\/dev\/null)(?=\s|$)";
const PWSH_REDIRECTS_SOURCE: &str = r"\s*(?:\d|\*)?>\s*(?:&\d|\$null|nul)(?=\s|$)";
const CMD_REDIRECTS_SOURCE: &str = r"\s*\d?>\s*(?:&\d|nul)(?=\s|$)";
// Quoted text in each grammar: only bash lets a backslash protect a quote, and cmd has no single quotes.
const BASH_QUOTED_SOURCE: &str = r#""(?:\\.|[^"\\])*"|'[^']*'"#;
const PWSH_QUOTED_SOURCE: &str = r#""[^"]*"|'[^']*'"#;
const CMD_QUOTED_SOURCE: &str = r#""[^"]*""#;

/// Programs whose first word says nothing about what they will do: a grant for "python" would allow any script, so
/// a grant for one of these names the whole command instead.
const INTERPRETERS: &[&str] = &[
    "python",
    "python3",
    "py",
    "node",
    "bun",
    "deno",
    "ruby",
    "perl",
    "php",
    "pwsh",
    "powershell",
    "cmd",
    "bash",
    "sh",
    "zsh",
    "wsl",
    "npx",
    "uvx",
    "bunx",
    "pnpx",
    "pipx",
    "sudo",
    "env",
    "eval",
    "exec",
    "source",
    "xargs",
    "nohup",
    "timeout",
    "iex",
    "invoke-expression",
    "invoke-command",
    "icm",
    "invoke-item",
    "ii",
    "start-process",
    "saps",
    "start",
    "start-job",
    "sajb",
];

/// Programs that run the command after them, other shells and script hosts, and shell keywords. Their first two words
/// say nothing about what runs, so a grant for one names the whole command too.
const WRAPPERS: &[&str] = &[
    "time",
    "nice",
    "ionice",
    "command",
    "builtin",
    "doas",
    "stdbuf",
    "ssh",
    "watch",
    "chroot",
    "unbuffer",
    "taskset",
    "setsid",
    "nsenter",
    "runuser",
    "su",
    "strace",
    "flock",
    "chrt",
    "busybox",
    "call",
    "coproc",
    "find",
    "dash",
    "ksh",
    "fish",
    "tcsh",
    "csh",
    "pythonw",
    "nodejs",
    "pypy",
    "ipython",
    "osascript",
    "cscript",
    "wscript",
    "mshta",
    "rscript",
    "lua",
    "java",
    "tclsh",
    "if",
    "then",
    "else",
    "elif",
    "fi",
    "do",
    "done",
    "while",
    "until",
    "for",
    "case",
    "esac",
    "select",
    "function",
];

/// Two-word runners whose rest is a command of its own. These keep the whole line.
const WHOLE_RUNNERS: &[&str] = &["docker exec", "kubectl exec", "go run"];
/// These keep the runner and what "always allow" would keep of the command it runs.
const RUNNERS: &[&str] = &[
    "uv run",
    "npm exec",
    "npm x",
    "pnpm exec",
    "pnpm dlx",
    "yarn dlx",
    "yarn exec",
    "poetry run",
    "pipenv run",
    "conda run",
    "pdm run",
    "hatch run",
    "pixi run",
    "mise exec",
    "bundle exec",
];

/// Global git options that take a value before the subcommand, as in "git -C dir push".
const GIT_VALUE_OPTIONS: &[&str] = &[
    "-c",
    "-C",
    "--git-dir",
    "--work-tree",
    "--namespace",
    "--exec-path",
];
const GIT_FLAG_OPTIONS: &[&str] = &[
    "--no-pager",
    "-P",
    "--paginate",
    "-p",
    "--bare",
    "--no-optional-locks",
];
/// Global git options that change which program or repository runs, so the subcommand no longer says what happens.
const GIT_HIDING_OPTIONS: &[&str] = &[
    "-c",
    "--git-dir",
    "--work-tree",
    "--exec-path",
    "--namespace",
];

/// Collapses whitespace runs to one space and trims both ends, as `trim().replace(/\s+/g, " ")` does.
fn normalise(text: &str) -> String {
    text.split(is_js_space)
        .filter(|word| !word.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

/// The text with the inside of quotes blanked, for checks on syntax that quoting makes plain text.
fn unquoted(text: &str, dialect: Dialect) -> Option<String> {
    let (cell, source) = match dialect {
        Dialect::Bash | Dialect::Any => (&BASH_QUOTED, BASH_QUOTED_SOURCE),
        Dialect::Pwsh => (&PWSH_QUOTED, PWSH_QUOTED_SOURCE),
        Dialect::Cmd => (&CMD_QUOTED, CMD_QUOTED_SOURCE),
    };
    let regex = cached(
        cell,
        source,
        Flags {
            case: CaseFold::Off,
            dot_all: false,
        },
    )?;
    Some(regex.replace_all(text, "\"\"").to_string())
}

/// Bash drops a backslash at the end of a line, so the word it is in goes on in the next line.
pub(crate) fn join_lines(command: &str) -> String {
    static PARTS: OnceLock<Option<JsRegex>> = OnceLock::new();
    let source = r#""(?:\\[\s\S]|[^"\\])*"|'[^']*'|\\[\s\S]"#;
    let flags = Flags {
        case: CaseFold::Off,
        dot_all: false,
    };
    let parts = cached(&PARTS, source, flags)
        .map(|regex| regex.find_all(command))
        .unwrap_or_default();
    let mut out = String::with_capacity(command.len());
    let mut last = 0;
    for (start, end) in parts {
        out.push_str(&command[last..start]);
        last = end;
        let part = &command[start..end];
        if part.starts_with('\'') {
            out.push_str(part);
            continue;
        }
        let mut chars = part.chars();
        while let Some(c) = chars.next() {
            let next = (c == '\\').then(|| chars.next()).flatten();
            if next != Some('\n') {
                out.push(c);
                out.extend(next);
            }
        }
    }
    out.push_str(&command[last..]);
    out
}

/// Whether the line holds something no reader of the text can follow in this grammar.
fn opaque(text: &str, dialect: Dialect) -> bool {
    // Substitutions and process substitutions run a command the text never shows.
    if text.contains("$(") || text.contains('`') || text.contains("<(") || text.contains(">(") {
        return true;
    }
    let Some(bare) = unquoted(text, dialect) else {
        return true;
    };
    let grouping = bare.contains(['(', ')', '{', '}']);
    match dialect {
        // Subshells, groups and here documents hide or defer commands; "${" expands arbitrarily.
        Dialect::Bash => {
            grouping || bare.contains("<<") || bare.contains("${") || text.contains("${")
        }
        // Script blocks, sub-expressions, array and hash literals, block comments, the call operator, dot sourcing and
        // the stop-parsing token all run text the splitter cannot see. PowerShell also reads typographic quotes as
        // quotes, and a here-string spans lines the splitter would cut.
        Dialect::Pwsh => {
            grouping
                || bare.contains("<#")
                || bare.contains("#>")
                || bare.contains("--%")
                || text.contains(|c: char| ('\u{2018}'..='\u{201E}').contains(&c))
                || text.contains("@\"")
                || text.contains("@'")
        }
        // cmd expands %VAR% and ^ escapes before it parses, so neither can be read from the text.
        Dialect::Cmd => text.contains(['%', '^']) || grouping,
        Dialect::Any => true,
    }
}

/// The separate commands in a command line, or `None` when it runs something no reader can see: a substitution, a
/// quote left open, a redirect that writes a file or a construct of the dialect.
pub fn command_segments(command: Option<&str>, dialect: Dialect) -> Option<Vec<String>> {
    if dialect != Dialect::Any {
        return segments_in(command, dialect);
    }
    // The line runs in one of three shells, so it is read only when all three read it the same way.
    let first = segments_in(command, Dialect::Bash)?;
    let same = [Dialect::Pwsh, Dialect::Cmd]
        .into_iter()
        .all(|grammar| segments_in(command, grammar).as_ref() == Some(&first));
    same.then_some(first)
}

fn segments_in(command: Option<&str>, dialect: Dialect) -> Option<Vec<String>> {
    let (cell, source, case) = match dialect {
        Dialect::Bash => (&BASH_REDIRECTS, BASH_REDIRECTS_SOURCE, CaseFold::Off),
        Dialect::Pwsh => (&PWSH_REDIRECTS, PWSH_REDIRECTS_SOURCE, CaseFold::AsciiOnly),
        Dialect::Cmd => (&CMD_REDIRECTS, CMD_REDIRECTS_SOURCE, CaseFold::AsciiOnly),
        Dialect::Any => return None,
    };
    let redirects = cached(
        cell,
        source,
        Flags {
            case,
            dot_all: false,
        },
    )?;
    let written = command.unwrap_or("");
    let stripped = if dialect == Dialect::Bash {
        redirects.replace_all(&join_lines(written), " ")
    } else {
        redirects.replace_all(written, " ")
    };
    let text = trim_js(&stripped);
    if text.is_empty() || opaque(text, dialect) {
        return None;
    }

    let chars: Vec<char> = text.chars().collect();
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        index += 1;
        if let Some(open) = quote {
            current.push(c);
            // Bash lets a backslash protect a quote inside double quotes.
            if open == '"' && dialect == Dialect::Bash && c == '\\' && index < chars.len() {
                current.push(chars[index]);
                index += 1;
                continue;
            }
            if c == open {
                quote = None;
            }
            continue;
        }
        if dialect == Dialect::Bash && c == '\\' {
            // A protected character is text, not syntax; a trailing backslash joins lines, so it is unreadable.
            if index >= chars.len() {
                return None;
            }
            current.push('\\');
            current.push(chars[index]);
            index += 1;
            continue;
        }
        // A comment hides the rest of the line: a "#" that starts a word in bash, or follows a space, quote or comma in PowerShell.
        if c == '#'
            && ((dialect == Dialect::Pwsh
                && (current.is_empty()
                    || current.ends_with(|ch: char| {
                        is_js_space(ch)
                            || matches!(ch, '\u{85}' | ',' | '"' | '\'' | '\u{2018}'..='\u{201e}')
                    })))
                || (dialect == Dialect::Bash
                    && (current.is_empty() || current.ends_with(is_js_space))))
        {
            return None;
        }
        // Bash reads $'...' with its own escapes.
        if dialect == Dialect::Bash && c == '$' && chars.get(index) == Some(&'\'') {
            return None;
        }
        match c {
            '"' => {
                quote = Some(c);
                current.push(c);
            }
            '\'' if dialect != Dialect::Cmd => {
                quote = Some(c);
                current.push(c);
            }
            '<' | '>' => return None,
            '&' => {
                // "&&" chains in every shell. A lone "&" backgrounds in bash; in PowerShell it is the call operator
                // and in cmd it runs a command, so neither can be read.
                if chars.get(index) == Some(&'&') {
                    index += 1;
                } else if dialect != Dialect::Bash {
                    return None;
                }
                push_segment(&mut segments, &mut current);
            }
            ';' | '|' | '\n' | '\r' => push_segment(&mut segments, &mut current),
            _ => current.push(c),
        }
    }
    if quote.is_some() {
        return None;
    }
    push_segment(&mut segments, &mut current);
    if segments.is_empty() {
        return None;
    }

    for segment in &segments {
        let first = segment.split(' ').next().unwrap_or("");
        // A command named by a variable or a dot-sourced script is unknown until it runs.
        if first.starts_with('$') || first.starts_with("\\$") {
            return None;
        }
        if dialect != Dialect::Cmd && first == "." {
            return None;
        }
        if dialect == Dialect::Bash && first == "!" {
            return None;
        }
        // cmd's "if" runs the command after its condition.
        if dialect == Dialect::Cmd && first.eq_ignore_ascii_case("if") {
            return None;
        }
    }
    Some(segments)
}

fn push_segment(segments: &mut Vec<String>, current: &mut String) {
    let segment = normalise(current);
    if !segment.is_empty() {
        segments.push(segment);
    }
    current.clear();
}

/// The index where a git command's subcommand starts, after global options such as "-C dir".
fn git_subcommand_start(words: &[&str]) -> usize {
    let mut start = 1;
    while start < words.len() {
        let word = words[start];
        let name = word.split('=').next().unwrap_or("");
        if GIT_FLAG_OPTIONS.contains(&word) {
            start += 1;
        } else if GIT_VALUE_OPTIONS.contains(&word) {
            start += 2;
        } else if word.contains('=') && GIT_VALUE_OPTIONS.contains(&name) {
            start += 1;
        } else {
            break;
        }
    }
    start
}

/// Whether git's global options include one that changes which program or repository runs.
fn git_hides_command(words: &[&str]) -> bool {
    let end = git_subcommand_start(words).min(words.len());
    words[1.min(end)..end]
        .iter()
        .any(|word| GIT_HIDING_OPTIONS.contains(&word.split('=').next().unwrap_or("")))
}

/// A command with git's global options removed, so a grant for "git push" covers "git -C dir push".
pub fn canonical(segment: &str) -> String {
    let words: Vec<&str> = segment.split(' ').collect();
    if words[0].to_lowercase() != "git" || git_hides_command(&words) {
        return segment.to_string();
    }
    let start = git_subcommand_start(&words);
    if start >= words.len() {
        return segment.to_string();
    }
    let mut kept = vec!["git"];
    kept.extend_from_slice(&words[start..]);
    kept.join(" ")
}

/// A program's bare name: no folder, no Windows extension and no version number, so "python3.12" is "python".
pub(crate) fn program_name(word: &str) -> String {
    let name = word.to_lowercase();
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let base = [".exe", ".cmd", ".bat", ".ps1", ".com"]
        .iter()
        .find_map(|ext| base.strip_suffix(ext))
        .unwrap_or(base);
    base.trim_end_matches(|c: char| c.is_ascii_digit() || c == '.')
        .to_string()
}

/// Whether a first word says too little about what runs: a path, a quoted or escaped name, a variable assignment, an
/// interpreter or a program that runs the command after it.
fn names_whole_line(first: &str) -> bool {
    if first.contains(['"', '\'', '\\', '/']) {
        return true;
    }
    let name_end = first
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(first.len());
    let starts_ok = first
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_');
    let rest = &first[name_end..];
    // "name[index]=value" sets a variable too, as "name=value" does.
    let rest = if starts_ok && rest.starts_with('[') {
        rest.find(']').map_or(rest, |close| &rest[close + 1..])
    } else {
        rest
    };
    if starts_ok && name_end > 0 && (rest.starts_with('=') || rest.starts_with("+=")) {
        return true;
    }
    let name = program_name(first);
    INTERPRETERS.contains(&name.as_str()) || WRAPPERS.contains(&name.as_str())
}

/// What "always allow" keeps of one command: its leading words up to the first flag, or the whole command when its
/// first words do not say what runs.
pub fn command_prefix(segment: &str) -> String {
    let line = normalise(segment);
    let words: Vec<&str> = line.split(' ').collect();
    if names_whole_line(words[0]) {
        return line;
    }

    let head = words[0].to_lowercase();
    if words.len() > 1 {
        let runner = format!("{head} {}", words[1].to_lowercase());
        if WHOLE_RUNNERS.contains(&runner.as_str()) {
            return line;
        }
        if RUNNERS.contains(&runner.as_str()) {
            let rest = &words[2..];
            if rest.first().is_none_or(|word| word.starts_with('-')) {
                return line;
            }
            return format!(
                "{} {} {}",
                words[0],
                words[1],
                command_prefix(&rest.join(" "))
            );
        }
    }

    let mut start = 0;
    if head == "git" {
        // "git -C dir push --force" is a push; a grant must not become one for every git command.
        if git_hides_command(&words) {
            return line;
        }
        start = git_subcommand_start(&words);
        if start >= words.len() {
            return line;
        }
    }

    let limit = if LONG_PREFIX.contains(&head.as_str()) {
        3
    } else {
        PREFIX_WORDS
    };
    let mut kept: Vec<&str> = vec![words[0]];
    for word in &words[if start == 0 { 1 } else { start }..] {
        if word.starts_with('-') || word.starts_with('/') {
            break;
        }
        kept.push(word);
        if kept.len() == limit {
            break;
        }
    }
    kept.join(" ")
}

/// Whether a saved grant was cut at a width the current rules no longer allow: a short grant whose command must now be
/// named whole. Older builds cut "time npm" or "uv run" this way.
pub fn outdated_command_grant(target: &str) -> bool {
    let normalised = normalise(target);
    let words: Vec<&str> = normalised.split(' ').collect();
    if words.len() > PREFIX_WORDS || INTERPRETERS.contains(&words[0].to_lowercase().as_str()) {
        return false;
    }
    command_prefix(&format!("{normalised} --")) == format!("{normalised} --")
}

/// The prefixes "always allow" would store for a command line, one per command, each once. Empty when the line
/// cannot be read safely, so nothing about it is remembered.
pub fn command_grant_targets(command: Option<&str>, dialect: Dialect) -> Vec<String> {
    let Some(segments) = command_segments(command, dialect) else {
        return Vec::new();
    };
    let mut targets: Vec<String> = Vec::new();
    for prefix in segments.iter().map(|segment| command_prefix(segment)) {
        if !targets.contains(&prefix) {
            targets.push(prefix);
        }
    }
    targets
}

/// Whether every command in a line is one the user has already allowed.
pub fn command_covered(allowed: &[String], command: Option<&str>, dialect: Dialect) -> bool {
    let Some(segments) = command_segments(command, dialect) else {
        return false;
    };
    let prefixes: Vec<String> = allowed
        .iter()
        .map(|prefix| normalise(prefix))
        .filter(|p| !p.is_empty())
        .collect();
    segments.iter().all(|segment| {
        let segment = canonical(segment);
        prefixes.iter().any(|prefix| covers(&segment, prefix))
    })
}

/// Whether `segment` is `prefix`, or starts with `prefix` and a space, ignoring case.
fn covers(segment: &str, prefix: &str) -> bool {
    let segment = segment.to_lowercase();
    let prefix = prefix.to_lowercase();
    segment == prefix || segment.starts_with(&format!("{prefix} "))
}
