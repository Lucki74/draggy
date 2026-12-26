//! The text rules for background tasks: what the model reads from a task's output, and how a command's final
//! folder and environment are carried to the next one. Pure functions, pinned by
//! `shared/fixtures/tools/task-*.json`.
//! Offsets and lengths count characters, as the reference counts UTF-16 units; they only differ for text
//! outside the basic plane.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use regex::{Regex, RegexBuilder};

pub const MAX_OUTPUT_CHARS: usize = 30_000;
pub const HEAD_CHARS: usize = 8_000;

/// Variables the shell itself rewrites on every run; carrying them over would only be noise.
const VOLATILE_ENV: [&str; 11] = [
    "_",
    "PWD",
    "OLDPWD",
    "SHLVL",
    "PS1",
    "PS2",
    "PROMPT_COMMAND",
    "COLUMNS",
    "LINES",
    "RANDOM",
    "SECONDS",
];

// CSI sequences (colors, cursor moves), OSC sequences (titles, hyperlinks), and lone two-byte escapes.
static ANSI: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07\x1b]*(?:\x07|\x1b\\)|\x1b[@-Z\\-_]")
        .expect("valid ANSI pattern")
});

fn is_control(c: char) -> bool {
    matches!(c, '\u{0}'..='\u{8}' | '\u{b}' | '\u{c}' | '\u{e}'..='\u{1f}' | '\u{7f}')
}

/// Output as a person would see it at the end: no color codes, progress bars reduced to their last frame,
/// and runs of identical lines folded into `line (x37)`.
pub fn clean_output(text: &str) -> String {
    let mut folder = LineFolder::default();
    for line in visible_lines(text) {
        folder.push(line);
    }
    folder.finish();
    folder.text
}

/// The lines of raw output without color codes and control characters, each reduced to its last frame.
pub(crate) fn visible_lines(text: &str) -> Vec<String> {
    let plain = ANSI.replace_all(text, "").replace("\r\n", "\n");
    plain
        .split('\n')
        .map(|line| {
            let frames: Vec<&str> = line.split('\r').collect();
            // A trailing carriage return leaves an empty last frame; the one before it is the line.
            let mut last = frames.len() - 1;
            while last > 0 && frames[last].is_empty() {
                last -= 1;
            }
            frames[last].chars().filter(|c| !is_control(*c)).collect()
        })
        .collect()
}

/// Folds runs of identical lines while lines keep arriving.
#[derive(Default)]
pub(crate) struct LineFolder {
    /// The lines whose run is over, each with its line break.
    pub(crate) text: String,
    /// The last line and how often it has come in a row, when it may still repeat.
    pub(crate) run: Option<(String, usize)>,
}

impl LineFolder {
    pub(crate) fn push(&mut self, line: String) {
        if let Some((repeated, count)) = &mut self.run
            && *repeated == line
        {
            *count += 1;
            return;
        }
        self.end_run();
        if line.trim().is_empty() {
            // Blank lines are never folded.
            self.text.push_str(&line);
            self.text.push('\n');
        } else {
            self.run = Some((line, 1));
        }
    }

    fn end_run(&mut self) {
        let Some((line, count)) = self.run.take() else {
            return;
        };
        if count > 2 {
            self.text.push_str(&format!("{line} (x{count})\n"));
        } else {
            for _ in 0..count {
                self.text.push_str(&line);
                self.text.push('\n');
            }
        }
    }

    /// Writes the last run out. The last line of a text has no line break.
    pub(crate) fn finish(&mut self) {
        self.end_run();
        self.text.pop();
    }
}

/// A cut text and whether it was cut.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Clipped {
    pub text: String,
    pub truncated: bool,
}

fn char_slice(text: &str, from: usize, to: usize) -> String {
    text.chars()
        .skip(from)
        .take(to.saturating_sub(from))
        .collect()
}

/// The start and the end of a long output, then where the rest lives.
pub fn clip_with_pointer(text: &str, task_id: Option<&str>) -> Clipped {
    let total = text.chars().count();
    if total <= MAX_OUTPUT_CHARS {
        return Clipped {
            text: text.to_string(),
            truncated: false,
        };
    }
    let tail = MAX_OUTPUT_CHARS - HEAD_CHARS;
    let cut = total - HEAD_CHARS - tail;
    let mut body = format!(
        "{}\n\n[... {cut} characters cut ...]\n\n{}",
        char_slice(text, 0, HEAD_CHARS),
        char_slice(text, total - tail, total)
    );
    if let Some(id) = task_id.filter(|id| !id.is_empty()) {
        body.push_str(&format!(
            "\n\nFull log: task {id}, read it with task_output."
        ));
    }
    Clipped {
        text: body,
        truncated: true,
    }
}

/// The part of `raw` a reader has not seen, and the offset to pass next time. `since` is the character
/// offset it last read to; anything missing or out of range reads from the start or the end.
pub fn slice_since(raw: &str, since: Option<f64>) -> (String, usize) {
    let total = raw.chars().count();
    let from = match since {
        Some(value) if value.is_finite() => (value.floor().max(0.0) as usize).min(total),
        _ => 0,
    };
    (char_slice(raw, from, total), total)
}

/// The last `count` lines of a text.
pub fn tail_lines(text: &str, count: f64) -> String {
    let lines: Vec<&str> = text.split('\n').collect();
    let n = count.floor().max(1.0) as usize;
    if lines.len() <= n {
        text.to_string()
    } else {
        lines[lines.len() - n..].join("\n")
    }
}

/// The lines of a text matching a pattern, case-insensitively, each with its line number.
pub struct Grep {
    pub text: String,
    pub matches: usize,
}

pub fn grep_lines(text: &str, pattern: &str, limit: usize) -> Result<Grep, String> {
    let regex = RegexBuilder::new(pattern)
        .case_insensitive(true)
        .build()
        .map_err(|_| "That pattern is not a valid regular expression.".to_string())?;
    let mut hits: Vec<String> = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if hits.len() >= limit {
            break;
        }
        if regex.is_match(line) {
            hits.push(format!("{}: {line}", i + 1));
        }
    }
    Ok(Grep {
        matches: hits.len(),
        text: hits.join("\n"),
    })
}

/// Shells whose final state can be captured; cmd cannot report its exit code and state together.
pub fn supports_state(shell: &str) -> bool {
    matches!(shell, "bash" | "sh" | "zsh" | "pwsh" | "powershell")
}

/// Text appended to the model's command so the shell reports where it ended up. The marker is random per
/// run, so output that merely looks like it cannot pass for the report. The command's exit code is kept.
pub fn state_epilogue(shell: &str, marker: &str) -> Option<String> {
    if matches!(shell, "pwsh" | "powershell") {
        return Some(
            [
                String::new(),
                "$__dgOk = $?; $__dgRc = $LASTEXITCODE".to_string(),
                format!("Write-Output \"{marker}:cwd:$((Get-Location).Path)\""),
                format!(
                    "Get-ChildItem Env: | ForEach-Object {{ Write-Output \"{marker}:env:$($_.Name)=$($_.Value)\" }}"
                ),
                format!("Write-Output \"{marker}:end\""),
                "if ($__dgRc) { exit $__dgRc } elseif (-not $__dgOk) { exit 1 }".to_string(),
            ]
            .join("\n"),
        );
    }
    if supports_state(shell) {
        return Some(
            [
                String::new(),
                "__dg_rc=$?".to_string(),
                format!("printf '\\n%s\\n' \"{marker}:cwd:$(pwd -W 2>/dev/null || pwd)\""),
                format!("env | sed \"s/^/{marker}:env:/\""),
                format!("printf '%s\\n' \"{marker}:end\""),
                "exit $__dg_rc".to_string(),
            ]
            .join("\n"),
        );
    }
    None
}

/// The folder and environment a shell reported at the end of a command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShellState {
    pub cwd: String,
    pub env: BTreeMap<String, String>,
}

/// Splits a finished command's output into what the model reads and the state the shell reported. The state
/// is `None` when the command never reached the epilogue (it exited early or was killed).
pub fn parse_state(output: &str, marker: &str) -> (String, Option<ShellState>) {
    let end_tag = format!("{marker}:end");
    let cwd_tag = format!("{marker}:cwd:");
    let env_tag = format!("{marker}:env:");
    let (Some(end_at), Some(first_report)) = (output.rfind(&end_tag), output.find(&cwd_tag)) else {
        return (output.to_string(), None);
    };
    if first_report > end_at {
        return (output.to_string(), None);
    }

    // A here document that was never closed swallowed the epilogue and printed it, so nothing in it is a report.
    let line = output[..first_report].rfind('\n').map_or(0, |at| at + 1);
    if output[line..first_report].starts_with("printf '")
        && let Some(at) = output[..line].rfind("__dg_rc=")
    {
        let before = output[..at].strip_suffix('\n').unwrap_or(&output[..at]);
        return (before.to_string(), None);
    }

    // The report starts on its own line; a newline the epilogue added before it is not the command's.
    let mut cut = first_report;
    if output[..cut].ends_with('\n') {
        cut -= 1;
    }
    if output[..cut].ends_with('\r') {
        cut -= 1;
    }
    let before = output[..cut].to_string();

    let mut cwd: Option<String> = None;
    let mut env: BTreeMap<String, String> = BTreeMap::new();
    let mut last: Option<String> = None;
    let report = &output[first_report..end_at];
    for line in report.strip_suffix('\n').unwrap_or(report).split('\n') {
        let line = line.strip_suffix('\r').unwrap_or(line);
        if let Some(rest) = line.strip_prefix(&cwd_tag) {
            cwd = Some(rest.to_string());
            last = None;
            continue;
        }
        let entry = line.strip_prefix(&env_tag);
        let named = entry
            .and_then(|entry| entry.split_once('='))
            .filter(|(key, _)| !key.is_empty() && !key.contains(char::is_whitespace));
        if let Some((key, value)) = named {
            env.insert(key.to_string(), value.to_string());
            last = Some(key.to_string());
        // A multi-line value, such as an exported bash function, prints its later lines as lines of their own.
        } else if let Some(value) = last.as_ref().and_then(|key| env.get_mut(key)) {
            value.push('\n');
            value.push_str(entry.unwrap_or(line));
        }
    }
    let state = cwd
        .filter(|c| !c.is_empty())
        .map(|cwd| ShellState { cwd, env });
    (before, state)
}

/// Hides the state report from output that is still arriving in pieces. `push` returns the text that is safe
/// to show; a marker split across two pieces is held back until it can be told from ordinary text. What follows the
/// report comes from a program the command left running, so it is shown.
pub struct StateFilter {
    tag: String,
    end_tag: String,
    held: String,
    /// The report has begun and its last line has not come yet.
    hidden: bool,
    /// The report has been read to its end.
    reported: bool,
    /// The rest of the stream goes elsewhere.
    released: bool,
    /// Some output has gone out, so held text is not at the start of the stream.
    passed: bool,
}

impl StateFilter {
    pub fn new(marker: &str) -> Self {
        Self {
            tag: format!("{marker}:cwd:"),
            end_tag: format!("{marker}:end"),
            held: String::new(),
            hidden: false,
            reported: false,
            released: false,
            passed: false,
        }
    }

    pub fn push(&mut self, chunk: &str) -> String {
        if self.released {
            return String::new();
        }
        if self.reported {
            return chunk.to_string();
        }
        self.held.push_str(chunk);
        if self.hidden {
            return self.after_report();
        }
        if let Some(at) = self.held.find(&self.tag) {
            self.hidden = true;
            let mut shown = self.held[..at].to_string();
            if shown.ends_with('\n') {
                shown.pop();
                if shown.ends_with('\r') {
                    shown.pop();
                }
            }
            self.held.drain(..at);
            shown.push_str(&self.after_report());
            return shown;
        }
        let split = self.report_start();
        let shown = self.held[..split].to_string();
        self.held.drain(..split);
        self.passed |= !shown.is_empty();
        shown
    }

    /// What came after the report's last line, once that line is whole. The report itself is dropped as it arrives.
    fn after_report(&mut self) -> String {
        if let Some(at) = self.held.find(&self.end_tag) {
            let Some(line) = self.held[at..].find('\n') else {
                return String::new();
            };
            let rest = self.held.split_off(at + line + 1);
            self.held.clear();
            (self.hidden, self.reported) = (false, true);
            return rest;
        }
        let mut keep = self.held.len().saturating_sub(self.end_tag.len());
        while !self.held.is_char_boundary(keep) {
            keep -= 1;
        }
        self.held.drain(..keep);
        String::new()
    }

    /// Where a tail of the held text that may still grow into the report begins, the line break before it included.
    fn report_start(&self) -> usize {
        let from = self.held.len().saturating_sub(self.tag.len() + 2);
        (from..self.held.len())
            .filter(|at| self.held.is_char_boundary(*at))
            .find(|at| {
                let rest = &self.held[*at..];
                let rest = rest
                    .strip_prefix("\r\n")
                    .or_else(|| rest.strip_prefix('\n'))
                    .unwrap_or(rest);
                self.tag.starts_with(rest)
            })
            .unwrap_or(self.held.len())
    }

    /// For a stream that ends, or moves on to a task, before any report: what is held. At an end all of it, since a
    /// report line is written whole and read to the end. On a move the rest goes elsewhere, so text starting a new line
    /// may be a report's first line cut between two reads, and stays back. A piece pushed after this shows nothing.
    pub fn release(&mut self, moved: bool) -> String {
        let held = std::mem::take(&mut self.held);
        let after_break = held
            .strip_prefix("\r\n")
            .or_else(|| held.strip_prefix('\n'));
        let starts_line = after_break.map_or(!self.passed, |line| !line.is_empty());
        self.released = true;
        if self.hidden || (moved && starts_line) {
            return String::new();
        }
        held
    }

    pub fn end(&mut self) -> String {
        let rest = if self.hidden {
            String::new()
        } else {
            std::mem::take(&mut self.held)
        };
        self.held.clear();
        rest
    }
}

/// What changed in the environment, as variables to set and variables to remove.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EnvDiff {
    pub set: BTreeMap<String, String>,
    pub unset: Vec<String>,
}

fn skipped(key: &str) -> bool {
    VOLATILE_ENV.contains(&key) || key.starts_with("__dg")
}

pub fn env_diff(before: &BTreeMap<String, String>, after: &BTreeMap<String, String>) -> EnvDiff {
    let set = after
        .iter()
        .filter(|(key, value)| !skipped(key) && before.get(*key) != Some(*value))
        .map(|(key, value)| (key.clone(), value.clone()))
        .collect();
    let unset: BTreeSet<String> = before
        .keys()
        .filter(|key| !skipped(key) && !after.contains_key(*key))
        .cloned()
        .collect();
    EnvDiff {
        set,
        unset: unset.into_iter().collect(),
    }
}

/// The environment a diff produces on top of a base.
pub fn apply_env_diff(base: &BTreeMap<String, String>, diff: &EnvDiff) -> BTreeMap<String, String> {
    let mut env = base.clone();
    env.extend(diff.set.clone());
    for key in &diff.unset {
        env.remove(key);
    }
    env
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_of_a_program_left_running_shows_after_the_report() {
        let stream = "one\nDG01:cwd:/x\nDG01:env:A=é\nDG01:end\ntwo\nthree\n";
        for size in 1..stream.len() {
            let mut filter = StateFilter::new("DG01");
            let letters: Vec<char> = stream.chars().collect();
            let mut shown = String::new();
            for piece in letters.chunks(size) {
                shown.push_str(&filter.push(&piece.iter().collect::<String>()));
            }
            shown.push_str(&filter.end());
            assert_eq!(shown, "onetwo\nthree\n", "in pieces of {size}");
        }
    }

    #[test]
    fn output_is_shown_at_once_and_only_a_possible_report_waits() {
        let mut filter = StateFilter::new("DG01");
        assert_eq!(filter.push("first\n"), "first");
        assert_eq!(filter.push("second\nD"), "\nsecond");
        assert_eq!(filter.push("G01:cwd:/x\nDG01:env:A=b\n"), "");
        assert_eq!(filter.end(), "");
        let mut ended = StateFilter::new("DG01");
        assert_eq!(ended.push("last\nDG"), "last");
        assert_eq!(ended.release(false), "\nDG");
        let mut moved = StateFilter::new("DG01");
        assert_eq!(moved.push("last\nDG"), "last");
        assert_eq!(moved.release(true), "");
        // The read under way at the move belongs to the task, so nothing of it comes out here.
        assert_eq!(moved.push("rest:env:A=1\n"), "");
    }
}
