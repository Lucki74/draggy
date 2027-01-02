//! The files a command's words could name, for "Never allow" path rules. Port of the same part of
//! `src/agent/commandPaths.ts`.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use unicode_normalization::UnicodeNormalization;

use crate::command_rules::{join_lines, program_name};
use crate::js::{CaseFold, Flags, JsRegex, cached, is_js_space, trim_js, utf16_len};

type Pattern = OnceLock<Option<JsRegex>>;
const EXACT: Flags = Flags {
    case: CaseFold::Off,
    dot_all: false,
};
const IGNORE_CASE: Flags = Flags {
    case: CaseFold::AsciiOnly,
    dot_all: false,
};

/// Words before the program a command runs, and programs that run the command after them.
const KEYWORDS: &str = "do then else elif if while until ! { } & time";
const STARTERS: &str = "sudo doas env nice nohup timeout command builtin exec stdbuf xargs busybox";
/// Programs that print their words.
const TALKERS: &str = "echo printf write-output write-host";
/// Programs that show or make names and never what a file holds, so a wildcard reads nothing.
const LISTERS: &str = "ls dir get-childitem gci stat du tree test [ [[ basename dirname realpath readlink mkdir touch select-object format-list format-table fl ft";
/// Programs whose plain words are names of tasks, packages, branches and the like.
const TASKERS: &str = "npm pnpm yarn bun npx bunx cargo rustup go make kubectl oc docker podman docker-compose gh glab \
    just task gradle gradlew mvn mvnw dotnet deno xcodebuild xcrun tsc vite vitest jest turbo nx bazel flutter dart \
    rails mix sbt pdm hatch tox nox poetry uv uvx pip pipx pipenv conda terraform helm brew apt apt-get dnf yum choco \
    winget systemctl service launchctl for select case export unset set alias kill pkill killall which man nvm rake \
    bundle composer swift aws gcloud az exit return sleep date command \
    next nuxt astro ng storybook eas expo fastlane ninja meson act tmux screen say ansible-playbook \
    playwright cypress cmake ctest redis-cli psql artisan manage.py";
/// Scripts whose words name tasks, as in `php artisan test`.
const TASK_SCRIPTS: &str = "artisan manage.py";
/// Programs that only show, keep or pass on what a here document gives them.
const KEEPERS: &str =
    "cat tee git gh glab echo printf mkdir cd ls touch wc head tail pwd true test [ grep cp mv";
/// Programs whose words are files, packages or names, none of which they run.
const PLAIN_PROGRAMS: &str = "cat head tail less more wc ls dir cd mkdir rmdir rm cp mv touch stat du file sort uniq \
    cut diff tree basename dirname realpath chmod which where whereis man type command brew apt apt-get apk dnf yum \
    pacman choco winget scoop pip pip3";
/// Programs that take a folder away with everything in it. Some need a flag for that.
const REMOVERS: &str = "rm remove-item ri rmdir rd trash del erase mv move move-item rimraf";
const TASK_GIT: &str = "branch switch checkout push pull fetch merge rebase tag remote config worktree cherry-pick revert";
/// Programs whose first plain word is a pattern.
const FINDERS: &str = "grep egrep fgrep zgrep rg ag ack jq yq findstr select-string";
const FINDER_VALUES: &str = r"^(-[ABCmdDgtT]|--(i?glob|type|type-not|include|exclude|exclude-dir|max-count|context|after-context|before-context|arg|argjson))$";
/// Flags whose value is the text of a message.
const MESSAGE_FLAG: &str = r"^(-[a-z]*m|--message|--title|--body|-t|-b)$";
const JOINED_MESSAGE: &str = r"^(-m|--(message|title|body)=)";
/// Programs that take a file, or no text at all, where others take a message.
const FILE_BODIES: &str = "aws curl ansible-playbook";
/// Programs that print names they are given, or some of them, and ones that count them.
const PASSERS: &str = "head tail sort grep egrep fgrep rg cut tr uniq sed tac rev awk gawk mawk sort-object where-object select-object";
const COUNTERS: &str = "wc measure-object";
/// What makes awk do more with a name than print it.
const AWK_OPENS: &str = r"getline|system|(^|[^|])\|([^|]|$)|print[^;}]*>";
/// PowerShell commands that open or move the files a list gives them, ones that run a block for each, and what opens a
/// file in such a block.
const FED: &str = "get-content gc remove-item ri copy-item move-item select-string sls";
const EACH: &str = "foreach-object foreach % where-object";
const OPENERS: &str = "cat type copy cp move mv rm del";
/// Programs that take names from what they are given.
const NAMED: &str = "xargs parallel read";
/// Programs that take code, and shells.
const CODERS: &str = "node nodejs deno python py pypy ipython ruby perl php awk gawk mawk osascript lua rscript tclsh";
const SHELLS: &str = "sh bash zsh dash ksh fish eval cmd pwsh powershell iex invoke-expression";
/// Words that say in which folder a command runs.
const FOLDER_PROGRAMS: &str = "cd pushd chdir set-location push-location sl";
const FOLDER_FLAGS: [&str; 4] = ["-C", "--cwd", "--prefix", "--directory"];
const JOINED_FOLDERS: [&str; 4] = ["-C", "--cwd=", "--prefix=", "--directory="];
const CODE_FLAGS: [&str; 6] = ["-c", "-e", "-x", "--call", "--eval", "--command"];
/// More braces in one word are read as a wildcard, more moves in one line as a folder nobody knows, and commands
/// deeper in each other are left.
const MOST_BRACES: usize = 4;
const MOST_FOLDERS: usize = 20;
const MOST_DEPTH: usize = 12;
const MOST_NAMES: usize = 5000;
/// A part of a word nobody knows before the command runs, and a wildcard that is plain text.
const UNKNOWN: char = '\0';
const LITERAL: char = '\u{FFFD}';
/// What a name starts with whose folder nobody knows.
const ANYWHERE: &str = "\u{1}/";
/// Values of one variable, and ways to read one word, that are followed.
const MOST_VALUES: usize = 50;

/// The values a line gives its variables.
type Values = BTreeMap<String, Vec<String>>;

fn one_of(list: &str, name: &str) -> bool {
    list.split_ascii_whitespace().any(|one| one == name)
}

/// The wildcards of a name, with `[...]` read as any one character.
fn plain_wild(pattern: &str) -> Option<Vec<char>> {
    static SET: Pattern = OnceLock::new();
    let set = cached(&SET, r"\[(?:\[:[^\]]*:\]|[^\]])+\]", EXACT)?;
    Some(set.replace_all(pattern, "?").chars().collect())
}

/// Whether one name could fit both patterns.
fn meets(one: &str, other: &str) -> bool {
    if one == other {
        return true;
    }
    let (Some(a), Some(b)) = (plain_wild(one), plain_wild(other)) else {
        return true;
    };
    let mut row: Vec<bool> = (0..=b.len())
        .map(|at| b[at..].iter().all(|c| *c == '*'))
        .collect();
    for one in a.iter().rev() {
        let mut next = vec![false; b.len() + 1];
        for at in (0..=b.len()).rev() {
            next[at] = if *one == '*' {
                row[at] || (at < b.len() && next[at + 1])
            } else {
                match b.get(at) {
                    Some('*') => row[at] || next[at + 1],
                    Some(other) => row[at + 1] && (one == other || *one == '?' || *other == '?'),
                    None => false,
                }
            };
        }
        row = next;
    }
    row[0]
}

/// Whether the parts of a path start with those of the rule. On both sides `**` is any number of folders; in the path
/// it never stands for the last part of the rule alone, or every unknown folder would be a blocked one.
fn takes_in(ruled: &[&str], asked: &[&str], same: impl Fn(&str, &str) -> bool) -> bool {
    if !ruled.contains(&"**") && !asked.contains(&"**") {
        return ruled.len() <= asked.len()
            && ruled.iter().zip(asked).all(|(name, word)| same(word, name));
    }
    let size = asked.len();
    let mut row = vec![true; size + 1];
    for (at, name) in ruled.iter().enumerate().rev() {
        let mut next = vec![false; size + 1];
        let any = *name == "**";
        next[size] = any && row[size];
        for (from, word) in asked.iter().enumerate().rev() {
            next[from] = if any {
                row[from] || next[from + 1]
            } else if *word == "**" {
                from + 1 < size && (next[from + 1] || (at + 1 < ruled.len() && row[from]))
            } else {
                row[from + 1] && same(word, name)
            };
        }
        row = next;
    }
    row[0]
}

/// Whether a path is the one a rule names (as `rule_path` writes both), or lies in it. In a rule `*` and `?` stand for
/// parts of a name. `exact`: a `[...]` allows no more than it says.
pub(crate) fn covers(ruled: &str, asked: &str, exact: bool) -> bool {
    if ruled.is_empty() {
        return false;
    }
    if !wild(ruled) {
        return asked == ruled || asked.starts_with(&format!("{ruled}/"));
    }
    let ruled: Vec<&str> = ruled.split('/').collect();
    let asked: Vec<&str> = asked.split('/').collect();
    takes_in(&ruled, &asked, |word, name| {
        if exact {
            fits_exactly(name, word)
        } else {
            fits(name, word)
        }
    })
}

/// A path rule as a full path. A relative one is read from the project's folder, and a name with a wildcard and no
/// folder, such as `*.pem`, holds in every folder of it.
pub fn rule_in(root: Option<&str>, value: &str) -> String {
    static DOTS: Pattern = OnceLock::new();
    let slashes = ['/', '\\'];
    let value = trim_js(value);
    let bare = ['"', '\'']
        .iter()
        .find_map(|quote| value.strip_prefix(*quote)?.strip_suffix(*quote))
        .unwrap_or(value);
    let folder = bare.find(slashes).is_some_and(|at| at + 1 < bare.len());
    let anywhere = if wild(bare) && !folder {
        format!("**/{bare}")
    } else {
        bare.to_owned()
    };
    let full = match root {
        _ if is_absolute(bare) => bare.to_owned(),
        Some(root) => {
            let relative = trim_js(&anywhere);
            let relative = match relative.strip_prefix('.') {
                Some(rest) if rest.starts_with(slashes) => rest,
                _ => relative,
            };
            let relative = relative.trim_start_matches(slashes);
            format!("{}/{relative}", root.trim_end_matches(slashes))
        }
        None => anywhere,
    };
    // Every path is compared with its "." and ".." worked out.
    if !is_absolute(&full) || !matches(&DOTS, r"[\\/]\.\.?([\\/]|$)", &full) {
        return full;
    }
    let end = if full.ends_with(slashes) { "/" } else { "" };
    in_folder("", &full) + end
}

/// Whether the text fits the pattern, where `*` is any text, `?` one character and `[...]` one of several.
pub(crate) fn fits(pattern: &str, text: &str) -> bool {
    if pattern == text {
        return true;
    }
    let Some(wild) = plain_wild(pattern) else {
        return true;
    };
    runs_through(
        &wild,
        text,
        |part, c| *part == '?' || *part == c,
        |part| *part == '*',
    )
}

/// `fits`, where a `[...]` is only one of the characters it names, and a name that is all brackets, such as `[id]`, is
/// only itself.
fn fits_exactly(pattern: &str, text: &str) -> bool {
    static NAME: Pattern = OnceLock::new();
    static PARTS: Pattern = OnceLock::new();
    if pattern == text {
        return true;
    }
    if !wild(pattern)
        || pattern.contains("[:")
        || matches(&NAME, r"^\[{1,2}[\w.-]+\]{1,2}$", pattern)
    {
        return false;
    }
    let Some(parts) = cached(&PARTS, r"\[[^\]]+\]|[\s\S]", EXACT) else {
        return false;
    };
    let parts: Vec<Vec<char>> = parts
        .find_all(pattern)
        .into_iter()
        .map(|(start, end)| pattern[start..end].chars().collect())
        .collect();
    let same = |part: &Vec<char>, c: char| match part.as_slice() {
        [one] => *one == '?' || *one == c,
        group => in_group(group, c),
    };
    runs_through(&parts, text, same, |part| part.as_slice() == ['*'])
}

/// Whether a character is one of those a `[...]` names.
fn in_group(group: &[char], c: char) -> bool {
    let inner = &group[1..group.len() - 1];
    let not = inner.len() > 1 && matches!(inner[0], '!' | '^');
    let names = if not { &inner[1..] } else { inner };
    let (mut at, mut found) = (0, false);
    while at < names.len() {
        if names.get(at + 1) == Some(&'-') && at + 2 < names.len() {
            found |= names[at] <= c && c <= names[at + 2];
            at += 3;
        } else {
            found |= names[at] == c;
            at += 1;
        }
    }
    found != not
}

/// Whether the text runs through all parts of a pattern, each one character of it but for the stars.
fn runs_through<P>(
    wild: &[P],
    text: &str,
    same: impl Fn(&P, char) -> bool,
    any: impl Fn(&P) -> bool,
) -> bool {
    let text: Vec<char> = text.chars().collect();
    let (mut at, mut from, mut star, mut retry) = (0, 0, None, 0);
    while from < text.len() {
        if wild.get(at).is_some_and(&any) {
            star = Some(at);
            at += 1;
            retry = from;
        } else if wild.get(at).is_some_and(|part| same(part, text[from])) {
            at += 1;
            from += 1;
        } else if let Some(star) = star {
            at = star + 1;
            retry += 1;
            from = retry;
        } else {
            return false;
        }
    }
    wild[at.min(wild.len())..].iter().all(any)
}

fn is_absolute(path: &str) -> bool {
    static DRIVE: Pattern = OnceLock::new();
    path.starts_with('~')
        || cached(&DRIVE, r"^([a-zA-Z]:)?[\\/]", EXACT).is_none_or(|regex| regex.is_match(path))
}

/// `path` read from `folder`, with "." and ".." worked out by text alone.
fn in_folder(folder: &str, path: &str) -> String {
    let full = if is_absolute(path) {
        path.replace('\\', "/")
    } else {
        let folder = folder.trim_end_matches(['/', '\\']);
        format!("{folder}/{}", trim_js(path)).replace('\\', "/")
    };
    let share = folder.starts_with("//") || folder.starts_with("\\\\");
    let mut parts = full.split('/');
    let mut kept = vec![parts.next().unwrap_or("")];
    for part in parts {
        match part {
            ".." => {
                if kept.len() > 1 {
                    kept.pop();
                }
            }
            "" | "." => {}
            part => kept.push(part),
        }
    }
    let path = kept.join("/");
    let path = if path.is_empty() { "/".into() } else { path };
    if share && full.starts_with("//") {
        format!("/{path}")
    } else {
        path
    }
}

/// A word as bash gives it to the program, as Windows does, and as text to read again.
#[derive(Default, Clone)]
struct Word {
    bash: String,
    windows: String,
    text: String,
    braces: bool,
    /// The word with the variables the line sets filled in.
    also: Option<Vec<String>>,
}

/// What a here document gives a command: where that starts in the whole line, when known, and whether the shell fills it
/// in first.
struct Body {
    text: String,
    from: Option<usize>,
    filled: bool,
}

/// Whether a shell, or a program that takes code or names, reads what a command is given or prints.
#[derive(Default, Clone, Copy)]
struct Reads {
    shell: bool,
    code: bool,
}

#[derive(Default)]
struct Command {
    words: Vec<Word>,
    /// The files it is redirected to or from.
    files: Vec<Word>,
    bodies: Vec<Body>,
    /// The command its output goes to.
    next: Option<usize>,
    /// Its output becomes part of another command.
    inside: bool,
    /// The next command runs only once this one has worked.
    then: bool,
}

fn literal(text: &str) -> String {
    text.replace(['*', '?'], "\u{FFFD}")
}

fn literal_char(c: char) -> char {
    if matches!(c, '*' | '?') { LITERAL } else { c }
}

fn has_space(text: &str) -> bool {
    text.contains(is_js_space)
}

pub(crate) fn wild(text: &str) -> bool {
    text.contains(['*', '?', '['])
}

fn matches(cell: &'static Pattern, source: &str, text: &str) -> bool {
    cached(cell, source, EXACT).is_none_or(|regex| regex.is_match(text))
}

/// One group of a pattern, when the text has it.
fn group(cell: &'static Pattern, source: &str, text: &str, at: usize) -> Option<String> {
    cached(cell, source, EXACT)?
        .captures(text)?
        .get(at)
        .copied()
        .flatten()
        .map(str::to_owned)
}

/// Where the bracket opened at `start` closes, or the end of the text.
fn closing(text: &[char], start: usize, depth: usize) -> usize {
    let (open, close) = if text.get(start) == Some(&'{') {
        ('{', '}')
    } else {
        ('(', ')')
    };
    let mut opened = 0usize;
    let mut at = start;
    while at < text.len() {
        match text[at] {
            '\\' => at += 1,
            '\'' | '"' => match quote_end(text, at, depth) {
                Some(end) => at = end,
                None => break,
            },
            c if c == open => opened += 1,
            c if c == close => {
                opened = opened.saturating_sub(1);
                if opened == 0 {
                    return at;
                }
            }
            _ => {}
        }
        at += 1;
    }
    text.len()
}

/// Where the quote opened at `start` closes.
fn quote_end(text: &[char], start: usize, depth: usize) -> Option<usize> {
    let single = text[start] == '\'';
    let mut at = start + 1;
    while at < text.len() && (single || depth < MOST_DEPTH) {
        match text[at] {
            c if c == text[start] => return Some(at),
            '\\' if text[start] == '"' => at += 1,
            '$' if text[start] == '"' && text.get(at + 1) == Some(&'(') => {
                at = closing(text, at + 1, depth + 1);
            }
            _ => {}
        }
        at += 1;
    }
    None
}

fn line_end(text: &[char], from: usize) -> usize {
    text[from..]
        .iter()
        .position(|c| *c == '\n')
        .map_or(text.len(), |at| from + at)
}

fn string(text: &[char]) -> String {
    text.iter().collect()
}

fn part(text: &[char], from: usize, to: usize) -> &[char] {
    let to = to.min(text.len());
    &text[from.min(to)..to]
}

/// A here document whose text starts on the next line. Without a command it belongs to the one being read.
struct Waiting {
    command: Option<usize>,
    end: String,
    tabs: bool,
    filled: bool,
}

struct Scanner<'a> {
    text: &'a [char],
    all: Vec<Command>,
    now: Command,
    before: Option<usize>,
    word: Option<Word>,
    to_file: bool,
    /// After one double quote that never closes, the rest are left out as well.
    open: bool,
    endless: bool,
    waiting: Vec<Waiting>,
    inside: bool,
    depth: usize,
    values: &'a mut Values,
    base: Option<usize>,
}

/// The commands in a text, those inside other commands included. `base` is where the text starts in the whole line.
fn commands_in(
    text: &str,
    inside: bool,
    depth: usize,
    values: &mut Values,
    base: Option<usize>,
) -> Vec<Command> {
    if depth > MOST_DEPTH {
        return Vec::new();
    }
    let text: Vec<char> = text.chars().collect();
    let mut scanner = Scanner {
        text: &text,
        all: Vec::new(),
        now: Command {
            inside,
            ..Command::default()
        },
        before: None,
        word: None,
        to_file: false,
        open: false,
        endless: false,
        waiting: Vec::new(),
        inside,
        depth,
        values,
        base,
    };
    scanner.scan();
    scanner.all
}

impl Scanner<'_> {
    fn add(&mut self, bash: &str, windows: &str, said: &str) {
        let word = self.word.get_or_insert_with(Word::default);
        word.bash.push_str(bash);
        word.windows.push_str(windows);
        word.text.push_str(said);
        for one in word.also.iter_mut().flatten() {
            one.push_str(bash);
        }
    }

    fn learn(&mut self, name: &str, given: &Word) {
        let mut known = self.values.get(name).cloned().unwrap_or_default();
        for one in std::iter::once(&given.bash).chain(given.also.iter().flatten()) {
            let value = without_setting(one);
            if !value.is_empty()
                && utf16_len(value) < 300
                && !value.contains(UNKNOWN)
                && known.len() < MOST_VALUES
                && !known.iter().any(|other| other == value)
            {
                known.push(value.to_owned());
            }
        }
        if !known.is_empty() {
            self.values.insert(name.to_owned(), known);
        }
    }

    /// A variable nobody knows, and what the line has set it to.
    fn variable(&mut self, name: &str, said: &str) {
        let known = self.values.get(name).cloned().unwrap_or_default();
        let read = self.word.as_ref().map_or_else(
            || vec![String::new()],
            |word| word.also.clone().unwrap_or_else(|| vec![word.bash.clone()]),
        );
        let unknown = UNKNOWN.to_string();
        self.add(&unknown, &unknown, said);
        if let (Some(word), false) = (&mut self.word, known.is_empty()) {
            word.also = Some(
                read.iter()
                    .flat_map(|one| known.iter().map(move |value| format!("{one}{value}")))
                    .take(MOST_VALUES)
                    .collect(),
            );
            word.braces |= known.iter().any(|value| value.contains('{'));
        }
    }

    fn add_char(&mut self, c: char) {
        let mut buffer = [0; 4];
        let c = c.encode_utf8(&mut buffer);
        self.add(c, c, c);
    }

    fn end_word(&mut self) {
        if let Some(word) = self.word.take() {
            if self.to_file {
                self.now.files.push(word);
            } else {
                if is_setting(&word.bash) {
                    let name = word.bash.split(['+', '=']).next().unwrap_or("").to_owned();
                    self.learn(&name, &word);
                }
                self.now.words.push(word);
            }
            self.to_file = false;
        }
    }

    fn end_command(&mut self, piped: bool, then: bool) {
        self.end_word();
        self.to_file = false;
        if self.now.words.is_empty() && self.now.files.is_empty() {
            return;
        }
        // The names a loop goes over.
        let is =
            |at: usize, text: &str| self.now.words.get(at).is_some_and(|word| word.bash == text);
        let over = (0..self.now.words.len()).find(|at| is(*at, "for") && is(at + 2, "in"));
        if let Some(over) = over {
            let words = std::mem::take(&mut self.now.words);
            for one in &words[over + 3..] {
                self.learn(&words[over + 1].bash, one);
            }
            self.now.words = words;
        }
        self.now.then = then;
        let at = self.all.len();
        if let Some(before) = self.before {
            self.all[before].next = Some(at);
        }
        self.before = piped.then_some(at);
        let fresh = Command {
            inside: self.inside,
            ..Command::default()
        };
        self.all.push(std::mem::replace(&mut self.now, fresh));
        for waiting in &mut self.waiting {
            waiting.command.get_or_insert(at);
        }
    }

    fn nested(&mut self, text: &str, from: Option<usize>) {
        let offset = self.all.len();
        let base = self.base.zip(from).map(|(base, from)| base + from);
        let inner = commands_in(text, true, self.depth + 1, self.values, base);
        self.all.extend(inner.into_iter().map(|one| Command {
            next: one.next.map(|next| next + offset),
            ..one
        }));
    }

    /// Reads what the shell fills in at `at` and gives the index after it.
    fn fill(&mut self, at: usize) -> usize {
        static OTHER: Pattern = OnceLock::new();
        static NAME: Pattern = OnceLock::new();
        static ESCAPE: Pattern = OnceLock::new();
        let text = self.text;
        let unknown = UNKNOWN.to_string();
        if text[at] == '`' {
            let mut end = at + 1;
            while end < text.len() && text[end] != '`' {
                end += if text[end] == '\\' { 2 } else { 1 };
            }
            // Without a second one it is PowerShell's escape.
            if end >= text.len() {
                return at + 1;
            }
            let inside = string(&text[at + 1..end]);
            let escapes = cached(&ESCAPE, r"\\[\\`$]", EXACT)
                .map(|regex| regex.find_all(&inside))
                .unwrap_or_default();
            let inside: String = inside
                .char_indices()
                .filter(|(at, _)| !escapes.iter().any(|(start, _)| start == at))
                .map(|(_, c)| c)
                .collect();
            self.nested(&inside, None);
            self.add(&unknown, &unknown, &string(&text[at..=end]));
            return end + 1;
        }
        let next = text.get(at + 1).copied();
        if matches!(next, Some('(' | '{')) {
            let end = closing(text, at + 1, 0);
            let inside = part(text, at + 2, end);
            let said = string(inside);
            let runs = |text: &str| text.contains("$(") || text.contains('`');
            let other = (next == Some('{'))
                .then(|| group(&OTHER, r"^[\w@*#?!$-]+?:?[-=+]([\s\S]*)$", &said, 1))
                .flatten();
            let sum = inside.first() == Some(&'(') && closing(inside, 0, 0) + 1 == inside.len();
            if next == Some('(') && (!sum || runs(&said)) {
                self.nested(&said, Some(at + 2));
            } else if let Some(other) = other.as_deref().filter(|other| runs(other)) {
                self.nested(other, None);
            }
            let whole = string(part(text, at, end + 1));
            match other {
                Some(other) => {
                    let value = other.replace(['"', '\'', '\\'], "");
                    self.add(&value, &value, &whole);
                }
                None if next == Some('{') => self.variable(word_start(&said), &whole),
                None => self.add(&unknown, &unknown, &whole),
            }
            return end + 1;
        }
        let ahead = string(part(text, at, at + 200));
        let name = cached(&NAME, r"^\$(?:env:)?(?:\w+|[@*#?!$-])", IGNORE_CASE)
            .and_then(|regex| regex.find_all(&ahead).first().copied())
            .map(|(start, end)| ahead[start..end].to_owned());
        if let Some(name) = name {
            let bare = &name[1..];
            let env = bare
                .get(..4)
                .is_some_and(|start| start.eq_ignore_ascii_case("env:"));
            self.variable(if env { &bare[4..] } else { bare }, &name);
            return at + name.chars().count();
        }
        if !matches!(next, Some('\'' | '"')) {
            self.add_char('$');
        }
        at + 1
    }

    /// Reads the quoted text that opens at `at` and gives the index after it.
    fn quoted(&mut self, at: usize) -> usize {
        static SLASHES: Pattern = OnceLock::new();
        let text = self.text;
        let double = text[at] == '"';
        let end = (!(self.open && double))
            .then(|| quote_end(text, at, 0))
            .flatten();
        let Some(end) = end else {
            self.open |= double;
            if self.open {
                self.add("", "", "");
            } else {
                self.add_char(text[at]);
            }
            return at + 1;
        };
        self.add("", "", "");
        if text[at] == '\'' {
            let said = string(&text[at + 1..end]);
            let windows = cached(&SLASHES, r"\\+", EXACT)
                .map(|regex| regex.replace_all(&said, "/").to_string())
                .unwrap_or_else(|| said.clone());
            self.add(&literal(&said), &literal(&windows), &said);
            return end + 1;
        }
        let mut at = at + 1;
        while at < end {
            let c = text[at];
            if c == '\\' && at + 1 < end {
                let next = text[at + 1];
                let said = if matches!(next, '"' | '$' | '`' | '\\') {
                    next.to_string()
                } else {
                    format!("\\{next}")
                };
                self.add(&literal(&said), &format!("/{}", literal_char(next)), &said);
                at += 2;
            } else if matches!(c, '$' | '`') {
                at = self.fill(at);
            } else {
                let (plain, said) = (literal_char(c).to_string(), c.to_string());
                self.add(&plain, &plain, &said);
                at += 1;
            }
        }
        end + 1
    }

    /// Takes the here documents that start at `at` and gives the index after them.
    fn bodies(&mut self, mut at: usize) -> usize {
        let text = self.text;
        for waiting in std::mem::take(&mut self.waiting) {
            let mut from = if self.endless { text.len() } else { at };
            while from < text.len() {
                let line = string(&text[from..line_end(text, from)]);
                let line = if waiting.tabs {
                    line.trim_start_matches('\t')
                } else {
                    &line
                };
                if line.strip_suffix('\r').unwrap_or(line) == waiting.end {
                    break;
                }
                from = line_end(text, from) + 1;
            }
            // One that never ends is read as commands.
            self.endless |= from >= text.len();
            if self.endless {
                break;
            }
            let body = Body {
                text: string(part(text, at, from.saturating_sub(1).max(at))),
                from: self.base.map(|base| base + at),
                filled: waiting.filled,
            };
            at = line_end(text, from) + 1;
            let command = match waiting.command {
                Some(command) => &mut self.all[command],
                None => &mut self.now,
            };
            command.bodies.push(body);
        }
        at
    }

    /// Reads a redirect at `at` and gives the index after it.
    fn redirect(&mut self, at: usize) -> usize {
        static HERE: Pattern = OnceLock::new();
        let text = self.text;
        if self.word.as_ref().is_some_and(|word| {
            !word.bash.is_empty() && word.bash.bytes().all(|digit| digit.is_ascii_digit())
        }) {
            self.word = None;
        }
        self.end_word();
        if text.get(at + 1) == Some(&'(') {
            let end = closing(text, at + 1, 0);
            self.nested(&string(part(text, at + 2, end)), Some(at + 2));
            return end + 1;
        }
        let ahead = string(part(text, at, at + 200));
        if ahead.starts_with("<<<") {
            return at + 3;
        }
        let source = r#"^<<(-?)[ \t]*(\\?)(["']?)([^\s"'<>|&;()]+)\3"#;
        let found = cached(&HERE, source, EXACT).and_then(|regex| regex.captures(&ahead));
        if let Some([Some(whole), tabs, escape, quote, Some(end)]) = found.as_deref() {
            let given = |group: &Option<&str>| group.is_some_and(|text| !text.is_empty());
            self.waiting.push(Waiting {
                command: None,
                end: (*end).to_owned(),
                tabs: given(tabs),
                filled: !given(escape) && !given(quote),
            });
            return at + whole.chars().count();
        }
        self.to_file = true;
        let mut at = at + 1;
        while matches!(text.get(at), Some('>' | '&' | '|')) {
            at += 1;
        }
        at
    }

    fn scan(&mut self) {
        let text = self.text;
        let mut at = 0;
        while at < text.len() {
            let c = text[at];
            let next = text.get(at + 1).copied();
            at = match c {
                '\\' => {
                    let next = next.map(String::from).unwrap_or_default();
                    self.add(&literal(&next), &format!("/{next}"), &format!("\\{next}"));
                    at + 2
                }
                '\'' | '"' => self.quoted(at),
                '$' | '`' => self.fill(at),
                '\n' => {
                    self.end_command(false, false);
                    self.bodies(at + 1)
                }
                c if is_js_space(c) => {
                    self.end_word();
                    at + 1
                }
                '#' if self.word.is_none() => {
                    at + text[at..].iter().take_while(|c| **c != '\n').count()
                }
                ';' | '(' | ')' => {
                    self.end_command(false, false);
                    at + 1
                }
                '|' => {
                    self.end_command(next != Some('|'), false);
                    at + if matches!(next, Some('|' | '&')) {
                        2
                    } else {
                        1
                    }
                }
                '&' => {
                    if next == Some('>') {
                        self.end_word();
                    } else {
                        self.end_command(false, next == Some('&'));
                    }
                    at + if next == Some('&') { 2 } else { 1 }
                }
                '<' | '>' => self.redirect(at),
                '^' => {
                    self.add("^", "", "^");
                    at + 1
                }
                c => {
                    self.add_char(c);
                    if let (Some(word), '{') = (&mut self.word, c) {
                        word.braces = true;
                    }
                    at + 1
                }
            };
        }
        self.end_command(false, false);
    }
}

/// `{a,b}.txt` as the words bash makes of it.
fn without_braces(word: &str) -> Vec<String> {
    static GROUP: Pattern = OnceLock::new();
    let groups = cached(
        &GROUP,
        r"^([\s\S]*?)\{([^{}]*(?:,|\.\.)[^{}]*)\}([\s\S]*)$",
        EXACT,
    )
    .and_then(|regex| regex.captures(word));
    let Some([_, Some(before), Some(inside), Some(after)]) = groups.as_deref() else {
        return vec![word.to_owned()];
    };
    let braces = word.matches('{').count();
    if braces > 50 {
        return vec!["*".to_owned()];
    }
    if braces >= MOST_BRACES || (braces > 1 && utf16_len(word) > 200) {
        return without_braces(&format!("{before}*{after}"));
    }
    let each: Vec<String> = if inside.contains(',') {
        inside.split(',').map(str::to_owned).collect()
    } else {
        // "{1..12}" is one or two letters.
        let sizes: Vec<usize> = inside.split("..").take(2).map(utf16_len).collect();
        let least = sizes.iter().copied().min().unwrap_or(0);
        let most = sizes.iter().copied().max().unwrap_or(0).min(9).max(least);
        (least..=most).map(|size| "?".repeat(size)).collect()
    };
    each.into_iter()
        .flat_map(|one| without_braces(&format!("{before}{one}{after}")))
        .collect()
}

/// A name as full paths: read from each of these folders, unless it says itself where it is.
fn placed(name: &str, folders: &[String]) -> Vec<String> {
    if let Some(rest) = name.strip_prefix(ANYWHERE) {
        return vec![in_folder("**", rest)];
    }
    if is_absolute(name) {
        return vec![in_folder("", name)];
    }
    folders.iter().map(|one| in_folder(one, name)).collect()
}

/// A full path, and the one it has on this computer where it starts with `/mnt/project`, the sandbox's name for the
/// project's folder.
pub(crate) fn outside_sandbox(path: String, folder: Option<&str>) -> Vec<String> {
    let Some(folder) = folder else {
        return vec![path];
    };
    let parts: Vec<&str> = path.split('/').collect();
    let mounted = parts[0].is_empty()
        && parts
            .get(1)
            .is_some_and(|mount| !matches!(*mount, "" | "**") && fits(mount, "mnt"));
    let rest = match parts.get(2) {
        _ if !mounted => return vec![path],
        Some(&"**") => parts[2..].join("/"),
        Some(project) if !project.is_empty() && !fits(project, "project") => return vec![path],
        _ => parts.get(3..).unwrap_or_default().join("/"),
    };
    let own = in_folder(folder, &rest);
    vec![path, own]
}

/// The paths a command names, and the ones it takes away with everything in them.
#[derive(Debug, Default, Clone)]
pub struct CommandPaths {
    pub named: Vec<String>,
    pub removed: Vec<String>,
    /// The disk gave no answer in time, so nothing says what the command reaches.
    pub unanswered: bool,
}

/// The names read from each list of folders, by its place in `Reader::places`, and the ones read from every folder of
/// the line.
type Names = BTreeMap<Option<usize>, BTreeSet<String>>;

/// What reading a line gathers: names as they are written, and the folders the line moves to.
#[derive(Default)]
struct Reader {
    names: Names,
    removed: Names,
    moves: Vec<String>,
    values: Values,
    places: Vec<Vec<String>>,
    /// While each command runs only after the last one worked, the folder of a line is known. After that a name is read
    /// from every folder the line moves to.
    place: Option<usize>,
}

/// The commands of one text with what each of them is.
struct Line<'a> {
    commands: &'a [Command],
    programs: Vec<(usize, String)>,
    kinds: Vec<Vec<String>>,
}

impl Line<'_> {
    /// Whether a command takes away what it names. A folder with files in it needs a flag for that.
    fn emptied(&self, at: usize, folders: bool) -> bool {
        self.kinds[at].iter().any(|kind| {
            one_of(REMOVERS, kind) && (!folders || takes_folders(kind, &self.commands[at].words))
        })
    }

    fn runs(&self, at: usize, name: &str) -> bool {
        self.kinds[at].iter().any(|kind| kind == name)
    }

    fn passes(&self, at: usize) -> bool {
        static OPENS: Pattern = OnceLock::new();
        let (start, name) = &self.programs[at];
        let words = self.commands[at].words.get(start + 1..).unwrap_or_default();
        let mut code = words.iter().enumerate().filter(|(at, word)| {
            !word.text.starts_with("-F") && (*at == 0 || words[at - 1].text != "-F")
        });
        one_of(PASSERS, name)
            && !(name == "where-object" && self.has(at, &[SHELLS, CODERS, FED]))
            && !self.kinds[at]
                .iter()
                .take(*start)
                .any(|kind| kind == "xargs")
            && !(name.ends_with("awk")
                && code.any(|(_, word)| {
                    word.text.starts_with("-f")
                        || word.text.starts_with("--file")
                        || matches(&OPENS, AWK_OPENS, &word.text)
                }))
    }

    /// The words of a command without the text of a message, or the code of awk, which only looks like a name.
    fn own_words(&self, at: usize) -> Vec<&Word> {
        static MESSAGE: Pattern = OnceLock::new();
        static JOINED: Pattern = OnceLock::new();
        static CODE: Pattern = OnceLock::new();
        let (start, name) = &self.programs[at];
        let words = self.commands[at].words.get(start + 1..).unwrap_or_default();
        let script = words
            .iter()
            .position(|word| !word.bash.starts_with('-'))
            .filter(|_| name.ends_with("awk"));
        let message = |at: usize, word: &Word| {
            matches(&JOINED, JOINED_MESSAGE, &word.bash)
                || (at > 0 && matches(&MESSAGE, MESSAGE_FLAG, &words[at - 1].bash))
        };
        let given = |at: usize, word: &Word| {
            script.is_some_and(|script| script == at || matches(&CODE, r"(^|[^$])\{", &word.text))
                || (!one_of(FILE_BODIES, name) && message(at, word))
        };
        let own = words
            .iter()
            .enumerate()
            .filter(|(at, word)| !given(*at, word));
        own.map(|(_, word)| word).collect()
    }

    /// The commands after this one in its pipe, up to one that only counts, and whether there is such a one.
    fn later(&self, at: usize) -> (Vec<usize>, bool) {
        let mut rest = Vec::new();
        let mut next = self.commands[at].next;
        while let Some(at) = next {
            if one_of(COUNTERS, &self.programs[at].1) && !self.has(at, &[NAMED]) {
                return (rest, true);
            }
            rest.push(at);
            next = self.commands[at].next;
        }
        (rest, false)
    }

    fn has(&self, at: usize, lists: &[&str]) -> bool {
        self.kinds[at]
            .iter()
            .any(|kind| lists.iter().any(|list| one_of(list, kind)))
    }

    /// Whether the names a command prints are given to one that reads them, or become words of another command.
    fn handed(&self, at: usize) -> bool {
        let (rest, counted) = self.later(at);
        let reads = |next: &usize| {
            (self.has(*next, &[SHELLS, CODERS, FED, NAMED]) && !self.passes(*next))
                || (self.has(*next, &[EACH]) && self.has(*next, &[OPENERS]))
        };
        rest.iter().any(reads) || (self.commands[at].inside && !counted)
    }

    /// The first command after this one that takes names from what it is given.
    fn taker(&self, at: usize, lists: &[&str]) -> Option<usize> {
        let (rest, _) = self.later(at);
        rest.into_iter()
            .find(|next| self.has(*next, lists) && !self.passes(*next))
    }

    /// Whether the names a loop goes over are only shown.
    fn quiet(&self) -> bool {
        let shown = [TALKERS, LISTERS, TASKERS, "done"];
        self.programs
            .iter()
            .all(|(_, name)| name.is_empty() || shown.iter().any(|list| one_of(list, name)))
    }

    /// The same for a list that is passed on: no file and no tool is named by a variable that could hold one of them.
    fn shown(&self) -> bool {
        let filled = |words: &[&Word]| {
            words
                .iter()
                .any(|word| word.text.contains(['$', '`']) || word.bash.contains(UNKNOWN))
        };
        self.commands.iter().enumerate().all(|(at, one)| {
            let (start, name) = &self.programs[at];
            if filled(&one.files.iter().collect::<Vec<_>>()) {
                return false;
            }
            let shows = [TALKERS, LISTERS, "done read"];
            if name.is_empty() || shows.iter().any(|list| one_of(list, name)) {
                return true;
            }
            // A loop and a variable only hold the names; what is then given one is looked at by itself.
            if matches!(name.as_str(), "for" | "export") {
                return true;
            }
            if filled(&self.own_words(at)) {
                return false;
            }
            if one_of(TASKERS, name) {
                return !self.has(at, &[NAMED]);
            }
            if name == "git" {
                let sub = one.words.get(start + 1);
                return sub.is_some_and(|word| word.bash == "commit") && !self.has(at, &[NAMED]);
            }
            self.commands.iter().any(|other| other.next == Some(at))
                && ((one_of(COUNTERS, name) && !self.has(at, &[NAMED])) || self.passes(at))
        })
    }
}

/// Whether the words hold the flag this program needs to take a folder away.
fn takes_folders(remover: &str, words: &[Word]) -> bool {
    static RM: Pattern = OnceLock::new();
    let flagged = |fits: &dyn Fn(&str) -> bool| words.iter().any(|word| fits(&word.bash));
    match remover {
        "rm" => flagged(&|flag| {
            cached(&RM, r"^(-[^-]*r|--rec)", IGNORE_CASE).is_some_and(|regex| regex.is_match(flag))
        }),
        "remove-item" | "ri" => flagged(&|flag| flag.to_ascii_lowercase().starts_with("-r")),
        "rmdir" | "rd" => flagged(&|flag| flag.eq_ignore_ascii_case("/s")),
        _ => true,
    }
}

/// Whether a flag has this letter among its short ones.
fn has_letter(flag: &str, letter: char) -> bool {
    flag.strip_prefix('-')
        .is_some_and(|rest| rest.split('-').next().unwrap_or("").contains(letter))
}

/// The letters, digits and underscores a text starts with.
fn word_start(text: &str) -> &str {
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    &text[..end]
}

/// `A=b` without its `A=`.
fn without_setting(text: &str) -> &str {
    let rest = &text[word_start(text).len()..];
    if rest.len() == text.len() {
        return text;
    }
    rest.strip_prefix('+')
        .unwrap_or(rest)
        .strip_prefix('=')
        .unwrap_or(text)
}

fn is_folder_option(flag: &str) -> bool {
    static OPTION: Pattern = OnceLock::new();
    cached(&OPTION, r"^(-[A-Za-z-]+|\/d)$", IGNORE_CASE).is_some_and(|regex| regex.is_match(flag))
}

/// The folder a flag says a command runs in: joined to it, or `Some(None)` when it is the next word.
fn folder_in(flag: &str) -> Option<Option<&str>> {
    let joined = JOINED_FOLDERS
        .iter()
        .find_map(|start| flag.strip_prefix(start))
        .filter(|to| !to.is_empty());
    joined
        .map(Some)
        .or(FOLDER_FLAGS.contains(&flag).then_some(None))
}

fn is_setting(word: &str) -> bool {
    static SETTING: Pattern = OnceLock::new();
    matches(&SETTING, r"^[A-Za-z_]\w*\+?=", word)
}

impl Reader {
    /// Notes a name, among those taken away when `gone`. `found`: its `**` is any number of folders and never one.
    fn note(&mut self, value: &str, bare: bool, expands: bool, gone: bool, found: bool) {
        static STARS: Pattern = OnceLock::new();
        let rest = trim_js(&value.replace(UNKNOWN, "")).to_owned();
        let name = if value.starts_with(UNKNOWN) && rest.starts_with('/') {
            format!("{ANYWHERE}{}", &rest[1..])
        } else {
            rest
        };
        if !name.is_empty()
            && (bare || name.contains(['.', '/', '\\', '*', '?', '[']))
            && (expands || !wild(&name))
        {
            let place = self.place;
            let to = if gone {
                &mut self.removed
            } else {
                &mut self.names
            };
            let list = to.entry(place).or_default();
            // Bash reads "**" as "*", other shells as any number of folders.
            if !found
                && name.contains("**")
                && let Some(stars) = cached(&STARS, r"\*\*+", EXACT)
            {
                list.insert(stars.replace_all(&name, "*"));
            }
            list.insert(name);
        }
    }

    fn consider(&mut self, value: &str, bare: bool, expands: bool) {
        self.note(value, bare, expands, false, false);
    }

    /// A word's braces written out, or read as a wildcard once a line has too many names.
    fn spread(&self, word: &Word, form: &str) -> Vec<String> {
        static BRACES: Pattern = OnceLock::new();
        if !word.braces {
            return vec![form.to_owned()];
        }
        match cached(&BRACES, r"\{[^{}]*\}", EXACT) {
            Some(regex)
                if self
                    .names
                    .get(&self.place)
                    .is_some_and(|some| some.len() > MOST_NAMES) =>
            {
                vec![regex.replace_all(form, "*")]
            }
            _ => without_braces(form),
        }
    }

    /// A word can be a path, or hold one after a flag's letter or one of `=:,@`.
    fn take(&mut self, word: &Word, bare: bool, expands: bool) {
        for form in [&word.bash, &word.windows]
            .into_iter()
            .chain(word.also.iter().flatten())
        {
            for one in self.spread(word, form) {
                self.consider(&one, bare, expands);
                // Bash expands no wildcard after a flag's letter, only one in a word that is a path or a setting.
                let mut letters = one.chars();
                if letters.next() == Some('-')
                    && letters.next().is_some_and(|c| c != '-')
                    && !letters.as_str().is_empty()
                {
                    self.consider(letters.as_str(), bare, false);
                }
                if one.contains(['=', ':', ',', '@']) {
                    let setting = is_setting(&one);
                    for piece in one.split(['=', ':', ',', '@']) {
                        let stars = piece.chars().all(|c| c == '*');
                        self.consider(piece, bare, setting && !stars);
                    }
                }
            }
        }
    }

    /// Code names a file in quotes, or as a word with a dot or a slash in it.
    fn code(&mut self, text: &str) {
        static QUOTED: Pattern = OnceLock::new();
        if let Some(regex) = cached(&QUOTED, r#""([^"]*)"|'([^']*)'"#, EXACT) {
            for (start, end) in regex.find_all(text) {
                let inner = literal(&text[start + 1..end - 1]);
                self.consider(&inner, false, false);
            }
        }
        for piece in literal(text).split(|c: char| is_js_space(c) || ";|&<>()\"'`=:,@".contains(c))
        {
            self.consider(piece, false, false);
        }
    }

    fn again(&mut self, text: &str, depth: usize) {
        if depth < MOST_DEPTH {
            let kept = self.place.take();
            let commands = commands_in(text, false, depth, &mut self.values, None);
            self.visit(&commands, depth + 1);
            self.place = kept;
        }
    }

    /// A here document is a script, code, or text the shell fills in.
    fn body(&mut self, body: &Body, by: Reads, depth: usize) {
        let text = &body.text;
        if by.shell {
            self.again(text, depth);
        } else if by.code {
            self.code(text);
        } else if body.filled {
            let text: Vec<char> = text.chars().collect();
            let mut at = 0;
            while at < text.len() {
                let (from, end) = if text[at] == '`' {
                    match text[at + 1..].iter().position(|c| *c == '`') {
                        Some(end) => (at + 1, at + 1 + end),
                        None => break,
                    }
                } else if text[at] == '$' && text.get(at + 1) == Some(&'(') {
                    (at + 2, closing(&text, at + 1, 0))
                } else {
                    at += 1;
                    continue;
                };
                self.again(&string(part(&text, from, end)), depth);
                at = end + 1;
            }
        }
    }

    fn visit(&mut self, commands: &[Command], depth: usize) {
        let programs: Vec<(usize, String)> = commands
            .iter()
            .map(|one| {
                program_in(
                    &one.words
                        .iter()
                        .map(|word| (word.bash.as_str(), word.windows.as_str()))
                        .collect::<Vec<_>>(),
                )
            })
            .collect();
        // What a command prints reaches every program after it in the pipe, so the last is looked at first.
        let kinds: Vec<Vec<String>> = commands
            .iter()
            .map(|one| {
                one.words
                    .iter()
                    .map(|word| program_name(&word.windows))
                    .collect()
            })
            .collect();
        let mut reads = vec![Reads::default(); commands.len()];
        for at in (0..commands.len()).rev() {
            let then = commands[at]
                .next
                .and_then(|next| reads.get(next).copied())
                .unwrap_or_default();
            reads[at] = Reads {
                shell: then.shell || kinds[at].iter().any(|kind| one_of(SHELLS, kind)),
                code: then.code
                    || kinds[at]
                        .iter()
                        .any(|kind| one_of(CODERS, kind) || kind == "xargs"),
            };
        }
        let line = Line {
            commands,
            programs,
            kinds,
        };
        let quiet = (line.quiet(), line.shown());
        let mut sure = if depth == 1 { self.place } else { None };
        for (index, one) in commands.iter().enumerate() {
            let (start, name) = &line.programs[index];
            let args = one.words.get(start + 1..).unwrap_or_default();
            let moves = |word: &Word| folder_in(&word.bash).is_some();
            let flagged = !one_of(FINDERS, name) && args.iter().any(moves);
            self.place = if one.inside || flagged { None } else { sure };
            self.look(&line, index, &reads, quiet, depth);
            let Some(place) = sure.filter(|_| !one.inside) else {
                continue;
            };
            if one_of(FOLDER_PROGRAMS, name) {
                let to = args.iter().find(|word| !is_folder_option(&word.bash));
                sure = to
                    .filter(|to| {
                        *start == 0
                            && self.places.len() < MOST_FOLDERS
                            && to.bash == to.windows
                            && !to.braces
                            && !to.bash.contains(['$', '%', '*', '?', '[', UNKNOWN])
                            && !to.bash.starts_with(['-', '+'])
                    })
                    .map(|to| {
                        let next = self.places[place]
                            .iter()
                            .map(|from| in_folder(from, &to.bash))
                            .collect();
                        self.places.push(next);
                        self.places.len() - 1
                    });
            }
            let hides = "popd eval iex invoke-expression source .";
            if !one.then || *start > 0 || name.is_empty() || one_of(hides, name) {
                sure = None;
            }
        }
        self.place = None;
    }

    fn look(
        &mut self,
        line: &Line,
        index: usize,
        reads: &[Reads],
        quiet: (bool, bool),
        depth: usize,
    ) {
        let one = &line.commands[index];
        let (start, name) = &line.programs[index];
        for file in &one.files {
            self.take(file, true, true);
        }
        let readers = one
            .next
            .and_then(|at| reads.get(at).copied())
            .unwrap_or_default();
        for body in &one.bodies {
            self.body(body, reads[index], depth);
        }
        for word in &one.words[..*start] {
            if word.bash.contains('=') {
                self.take(word, false, true);
            }
        }
        if name.is_empty() {
            return;
        }
        self.take(&one.words[*start], false, true);
        let args = &one.words[start + 1..];
        let said = || {
            args.iter()
                .map(|word| word.text.as_str())
                .collect::<Vec<_>>()
                .join(" ")
        };
        if one_of(TALKERS, name) {
            if readers.shell {
                self.again(&said(), depth);
            } else if readers.code || (!quiet.1 && line.taker(index, &[NAMED]).is_some()) {
                args.iter().for_each(|word| self.take(word, true, true));
                if one.next.is_some_and(|next| line.emptied(next, true)) {
                    self.gone(args, false);
                }
            } else if one.inside {
                args.iter()
                    .filter(|word| !has_space(&word.text))
                    .for_each(|word| self.take(word, false, true));
            }
        } else if matches!(name.as_str(), "eval" | "iex" | "invoke-expression") {
            self.again(&said(), depth);
        } else {
            self.arguments(line, index, quiet, depth);
        }
    }

    fn arguments(&mut self, line: &Line, index: usize, quiet: (bool, bool), depth: usize) {
        static FINDER_VALUE: Pattern = OnceLock::new();
        static FINDER_FILE: Pattern = OnceLock::new();
        static FINDER_JOINED: Pattern = OnceLock::new();
        static MESSAGE: Pattern = OnceLock::new();
        static JOINED: Pattern = OnceLock::new();
        static JOINED_TEXT: Pattern = OnceLock::new();
        static FIND_VALUE: Pattern = OnceLock::new();
        let (start, name) = &line.programs[index];
        let args = &line.commands[index].words[start + 1..];
        let all = &line.kinds[index][*start..];
        let flags: Vec<&str> = args.iter().map(|word| word.bash.as_str()).collect();
        let git = name == "git";
        let finder = one_of(FINDERS, name);
        let coder = one_of(CODERS, name);
        let script = flags.iter().find(|flag| !flag.starts_with('-'));
        let tasks = script.is_some_and(|script| {
            one_of(TASK_SCRIPTS, script.rsplit('/').next().unwrap_or(script))
        });
        let mut bare = !one_of(TASKERS, name) && !(coder && tasks);
        let mut from = 0;
        let mut sub = String::new();
        if git {
            while flags.get(from).is_some_and(|flag| flag.starts_with('-')) {
                let value = ["-c", "-C", "--git-dir", "--work-tree", "--namespace"];
                from += if value.contains(&flags[from]) { 2 } else { 1 };
            }
            sub = flags
                .get(from)
                .map(|sub| sub.to_lowercase())
                .unwrap_or_default();
            bare = !one_of(TASK_GIT, &sub);
            // The words name branches, not files.
            let makes = matches!(sub.as_str(), "switch" | "branch")
                || (sub == "checkout" && flags.iter().any(|flag| matches!(*flag, "-b" | "-B")));
            if makes {
                return;
            }
        }

        if one_of(FOLDER_PROGRAMS, name) {
            let to = args.iter().find(|word| !is_folder_option(&word.bash));
            self.moves.push(to.map_or("~", |to| &to.bash).to_owned());
            self.moves
                .extend(to.and_then(|to| to.also.clone()).unwrap_or_default());
        }
        if !finder {
            for (at, flag) in flags.iter().enumerate() {
                let to = folder_in(flag)
                    .map(|to| to.unwrap_or(flags.get(at + 1).copied().unwrap_or("~")));
                if let Some(to) = to {
                    self.moves.push(to.to_owned());
                    self.consider(to, true, true);
                }
            }
        }

        let compares = matches!(name.as_str(), "test" | "[" | "[[");
        let expands = !((one_of(LISTERS, name) && (quiet.1 || !line.handed(index)))
            || (name == "for" && quiet.0));
        let runs_shell = all.iter().any(|kind| one_of(SHELLS, kind));
        let runs_code = all.iter().any(|kind| one_of(CODERS, kind));
        let has_pattern = !flags.iter().any(|flag| {
            flag.eq_ignore_ascii_case("-pattern")
                || matches(
                    &FINDER_FILE,
                    r"^(-[a-zA-Z]*[ef]|--regexp|--file|--files)(=|$)|^-[ef]",
                    flag,
                )
        });
        let mut pattern = (finder && has_pattern) || (git && sub == "grep");
        let mut is_path = false;
        for (at, word) in args.iter().enumerate() {
            let flag = flags[at];
            let after = if at > 0 { flags[at - 1] } else { "" };
            if at < from || (git && at == from) {
                continue;
            }
            if flag == "--" {
                is_path = git;
                continue;
            }
            if finder
                && (matches!(after, "-e" | "--regexp")
                    || after.eq_ignore_ascii_case("-pattern")
                    || matches(&FINDER_VALUE, FINDER_VALUES, after)
                    || matches(
                        &FINDER_JOINED,
                        r"^--(i?glob|include|exclude|exclude-dir|regexp)=",
                        flag,
                    ))
            {
                continue;
            }
            let is_file = after.ends_with(',')
                || ["-path", "-literalpath"]
                    .iter()
                    .any(|named| after.eq_ignore_ascii_case(named));
            if pattern && !flag.starts_with('-') && !is_file {
                pattern = false;
                // "Select-String -Path a.ts ,b.ts KEY" goes on with its files.
                if name != "select-string" || !flag.starts_with(',') {
                    continue;
                }
            }
            if name == "find" && matches(&FIND_VALUE, r"^-i?(name|path|wholename|regex)$", after) {
                continue;
            }
            if matches(&JOINED_TEXT, r"^--(message|title|body|grep)=", flag) {
                continue;
            }
            if matches!(after, "-m" | "-k") && (coder || name == "pytest") {
                continue;
            }
            if !has_space(&word.text) {
                let given = if after.starts_with('-') {
                    after
                } else {
                    flag.split('=').next().unwrap_or(flag)
                };
                if (runs_code || (name != "sed" && CODE_FLAGS.contains(&given)))
                    && word.text.contains(['(', ')', '{', '}', ';', '$'])
                {
                    self.code(&word.text);
                }
                let bare = if compares {
                    after.len() == 2
                        && after.starts_with('-')
                        && after.ends_with(|c: char| c.is_ascii_lowercase())
                } else {
                    bare || is_path
                };
                self.take(word, bare, expands);
                continue;
            }
            if matches(&MESSAGE, MESSAGE_FLAG, after) || matches(&JOINED, JOINED_MESSAGE, flag) {
                continue;
            }
            self.take(word, false, expands);
            if runs_shell {
                self.again(&word.text, depth);
            } else if !git && !finder && (runs_code || bare || CODE_FLAGS.contains(&after)) {
                self.code(&word.text);
            }
        }
        match name.as_str() {
            "find" => self.found(line, index),
            "git" => self.git_removals(&sub, args.get(from + 1..).unwrap_or_default()),
            "rsync" => {
                if flags.iter().any(|flag| flag.starts_with("--delete")) {
                    self.gone(&args[args.len() - 1..], false);
                }
            }
            "npx" | "bunx" if line.runs(index, "rimraf") => {
                let at = line.kinds[index].iter().position(|kind| kind == "rimraf");
                let at = at.unwrap_or(0).saturating_sub(*start);
                self.gone(args.get(at..).unwrap_or_default(), false);
            }
            _ => {
                if (one_of(REMOVERS, name) || line.runs(index, "xargs"))
                    && line.emptied(index, true)
                {
                    self.gone(args, matches!(name.as_str(), "mv" | "move" | "move-item"));
                }
            }
        }
    }

    /// The files git takes away or puts back as they were.
    fn git_removals(&mut self, sub: &str, rest: &[Word]) {
        let flagged = |fits: &dyn Fn(&str) -> bool| rest.iter().any(|word| fits(&word.bash));
        match sub {
            "rm" if flagged(&|flag| has_letter(flag, 'r')) => self.gone(rest, false),
            "mv" => self.gone(rest, true),
            "clean" if flagged(&|flag| has_letter(flag, 'x') || has_letter(flag, 'X')) => {
                if rest.iter().all(|word| word.bash.starts_with('-')) {
                    self.note(".", true, true, true, false);
                } else {
                    self.gone(rest, false);
                }
            }
            "restore" => {
                let staged = flagged(&|flag| matches!(flag, "-S" | "--staged"));
                if !staged || flagged(&|flag| matches!(flag, "-W" | "--worktree")) {
                    self.gone(rest, false);
                }
            }
            "checkout" => match rest.iter().position(|word| word.bash == "--") {
                Some(split) => self.gone(&rest[split + 1..], false),
                None => {
                    for word in rest {
                        if word.bash.starts_with('.') || word.bash.ends_with('/') {
                            self.gone(std::slice::from_ref(word), false);
                        }
                    }
                }
            },
            _ => {}
        }
    }

    /// Notes what a command takes away. What is moved keeps its files, so the last word, where they go, is left out.
    fn gone(&mut self, words: &[Word], moved: bool) {
        static OPTION: Pattern = OnceLock::new();
        static INTO: Pattern = OnceLock::new();
        // The last name is where the others go, unless a flag says that.
        let into = words
            .iter()
            .any(|word| matches(&INTO, r"^(-[a-z]*t|--target)", &word.bash));
        let mut gone: Vec<&Word> = words
            .iter()
            .filter(|word| {
                !cached(&OPTION, r"^(-|\/[a-z]$)", IGNORE_CASE)
                    .is_some_and(|regex| regex.is_match(&word.bash))
            })
            .collect();
        if moved && !into && gone.len() > 1 {
            gone.pop();
        }
        for word in gone {
            let windows = (!wild(&word.windows)).then_some(&word.windows);
            for form in std::iter::once(&word.bash)
                .chain(windows)
                .chain(word.also.iter().flatten())
            {
                for one in self.spread(word, form) {
                    self.note(&one, true, true, true, false);
                }
            }
        }
    }

    /// What `find` gives to a program or takes away: files of these names below its folders, or all that is in them.
    fn found(&mut self, line: &Line, index: usize) {
        static NAME: Pattern = OnceLock::new();
        static PATH: Pattern = OnceLock::new();
        let one = &line.commands[index];
        let args = &one.words[line.programs[index].0 + 1..];
        let flags: Vec<&str> = args.iter().map(|word| word.bash.as_str()).collect();
        let flag = |at: usize| flags.get(at).copied().unwrap_or("");
        let not = |flag: &str| matches!(flag, "!" | "-not");
        let tests = flags
            .iter()
            .position(|flag| flag.starts_with(['-', '(', '!']))
            .unwrap_or(flags.len());
        let roots = if tests == 0 { &["."] } else { &flags[..tests] };
        let given = |cell: &'static Pattern, source: &str| -> Vec<usize> {
            (1..args.len())
                .filter(|at| {
                    matches(cell, source, flags[at - 1]) && !(*at > 1 && not(flags[at - 2]))
                })
                .collect()
        };
        let named = given(&NAME, r"^-i?name$");
        let paths = given(&PATH, r"^-i?(path|wholename)$");
        let mut choices = vec![false];
        for (at, flag) in flags.iter().enumerate() {
            if matches!(*flag, "-o" | "-or" | ",") {
                choices.push(false);
            } else if named.contains(&at) {
                *choices.last_mut().expect("starts with one") = true;
            }
        }
        let negated = flags.windows(2).any(|pair| not(pair[0]) && pair[1] == "(");
        // Each choice of an "or" has to say a name, or files of any name count.
        let by_name = !negated
            && choices.iter().all(|choice| *choice)
            && !named.iter().any(|at| {
                args[*at].text.chars().all(|c| c == '*') || args[*at].bash.contains(UNKNOWN)
            });
        let run: Vec<String> = flags
            .iter()
            .enumerate()
            .filter(|(_, flag)| matches!(**flag, "-exec" | "-execdir" | "-ok" | "-okdir"))
            .map(|(at, _)| program_name(args.get(at + 1).map_or("", |word| &word.windows)))
            .collect();
        let next = line.taker(index, &[SHELLS, NAMED]);
        let removes = flags.contains(&"-delete")
            || run.iter().any(|name| one_of(REMOVERS, name))
            || next.is_some_and(|next| line.runs(next, "xargs") && line.emptied(next, false));
        let opens = |name: &str| {
            !name.is_empty()
                && name != "wc"
                && ![FINDERS, LISTERS, TASKERS, TALKERS]
                    .iter()
                    .any(|list| one_of(list, name))
        };
        // Searching and counting what it finds is like a search of the folder, which never names a file.
        let into = next.filter(|next| {
            line.kinds[*next]
                .iter()
                .any(|kind| kind == "xargs" || kind == "read" || one_of(SHELLS, kind))
        });
        let shows = one.inside
            || run.iter().any(|name| opens(name))
            || into.is_some_and(|next| opens(&line.programs[next].1));
        if by_name {
            if !removes && !shows {
                return;
            }
            for root in roots {
                for at in &named {
                    // Its wildcards take in names that start with a dot.
                    let text = &args[*at].text;
                    let mut forms = vec![text.clone()];
                    if text.starts_with(['*', '?', '[']) {
                        forms.push(format!(".{text}"));
                        forms.push(text.trim_start_matches('*').to_owned());
                    }
                    for form in forms {
                        let path = format!("{root}/**/{form}");
                        self.note(&path, true, true, false, true);
                        if removes {
                            self.note(&path, true, true, true, true);
                        }
                    }
                }
            }
            return;
        }
        if shows && !removes {
            static FRONT: Pattern = OnceLock::new();
            static BACK: Pattern = OnceLock::new();
            // In a "-path" a "*" takes in folders too.
            for at in &paths {
                let mut path = args[*at].text.clone();
                for (cell, source, with) in
                    [(&FRONT, r"^\*+\/", "**/"), (&BACK, r"\/\*+$", "/**/*")]
                {
                    if let Some(regex) = cached(cell, source, EXACT) {
                        path = regex.replace_all(&path, with).to_string();
                    }
                }
                self.note(&path, true, true, false, true);
            }
        }
        let kind = flags
            .iter()
            .position(|flag| *flag == "-type")
            .map_or(0, |at| at + 1);
        let empty = choices.len() == 1 && flags.contains(&"-empty") && flag(kind) == "d";
        if !removes || empty {
            return;
        }
        // "-path ./dist/*" is about one folder.
        let folder = paths
            .first()
            .filter(|_| choices.len() == 1 && !negated && paths.len() == 1)
            .and_then(|at| {
                let text = &args[*at].text;
                let plain = &text[..text.find(['*', '?', '[']).unwrap_or(text.len())];
                let folder = &plain[..plain.rfind('/')?];
                folder
                    .contains(|c| !matches!(c, '/' | '.'))
                    .then_some(folder)
            });
        for root in folder.as_ref().map_or(roots, std::slice::from_ref) {
            self.note(root, true, true, true, false);
        }
    }
}

/// Every path the words of a command name, for "Never allow" path rules: read from the project's folder, from the one
/// the last command ended in, and from each folder the line moves to. One whose folder is not known starts with `**`.
pub fn paths_in_command(
    command: &str,
    folder: Option<&str>,
    last: Option<&str>,
    elsewhere: bool,
) -> CommandPaths {
    static HOME: Pattern = OnceLock::new();
    static HERE: Pattern = OnceLock::new();

    let mut text = join_lines(command);
    for (cell, source, with) in [
        (
            &HOME,
            r"\$(?:env:)?(?:HOME|USERPROFILE)\b|\$\{(?:env:)?(?:HOME|USERPROFILE)\}|%USERPROFILE%",
            "~",
        ),
        (
            &HERE,
            r"\$PWD\b|\$\{PWD[^}]*\}|%CD%|\$\(pwd\)|`pwd`|(?<=^|\s)~\+(?=\/|\s|$)",
            ".",
        ),
    ] {
        if let Some(regex) = cached(cell, source, IGNORE_CASE) {
            text = regex.replace_all(&text, with).to_string();
        }
    }
    let last = last.or(folder);
    let mut reader = Reader::default();
    if let (Some(folder), Some(last)) = (folder, last)
        && !elsewhere
        && !text.contains("CDPATH")
        && !text.contains("OLDPWD")
    {
        let mut start = vec![folder.to_owned()];
        if last != folder {
            start.push(last.to_owned());
        }
        reader.places.push(start);
        reader.place = Some(0);
    }
    let commands = commands_in(&text, false, 0, &mut reader.values, None);
    reader.visit(&commands, 1);

    let mut unknown = elsewhere;
    let mut here = last.map(str::to_owned);
    let mut folders: BTreeSet<String> = [folder, last]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect();
    for to in &reader.moves {
        let vague = to == "-" || to.contains([UNKNOWN, '$', '%', '*', '?', '[']);
        match (&here, folder) {
            (Some(from), Some(folder)) if !vague && folders.len() <= MOST_FOLDERS => {
                let next = in_folder(from, to);
                folders.insert(next.clone());
                folders.insert(in_folder(folder, to));
                here = Some(next);
            }
            _ => unknown = true,
        }
    }
    let mut every: Vec<String> = folders.into_iter().collect();
    if unknown {
        every.push("**".to_owned());
    }
    let full = |list: &Names| {
        let full: BTreeSet<String> = list
            .iter()
            .flat_map(|(place, names)| {
                let from = place.map_or(&every, |place| &reader.places[place]);
                names
                    .iter()
                    .flat_map(move |name| placed(name, from))
                    .flat_map(|path| outside_sandbox(path, folder))
            })
            .collect();
        full.into_iter().collect()
    };
    CommandPaths {
        named: full(&reader.names),
        removed: full(&reader.removed),
        unanswered: false,
    }
}

/// Where the program of a command stands and its name, past settings such as `A=b` and words such as `sudo`. Each word
/// comes as bash and as Windows reads it.
pub(crate) fn program_in(words: &[(&str, &str)]) -> (usize, String) {
    let mut started = false;
    for (at, (bash, windows)) in words.iter().enumerate() {
        let number = bash.strip_suffix(['s', 'm', 'h', 'd']).unwrap_or(bash);
        let given = bash.starts_with('-')
            || (!number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit()));
        if one_of(KEYWORDS, bash) || is_setting(bash) || (started && given) {
            continue;
        }
        let name = program_name(windows);
        let name = if name.is_empty() {
            (*bash).to_owned()
        } else {
            name
        };
        let asks = name == "command"
            && words
                .get(at + 1)
                .is_some_and(|(flag, _)| matches!(*flag, "-v" | "-V"));
        if !one_of(STARTERS, &name) || asks {
            return (at, name);
        }
        started = true;
    }
    (words.len(), String::new())
}

/// Whether a command takes the words after its program as text, names or patterns and runs none of them.
pub(crate) fn runs_no_word(program: &str, words: &[&str]) -> bool {
    if [TALKERS, FINDERS, PLAIN_PROGRAMS, "gh"]
        .iter()
        .any(|list| one_of(list, program))
    {
        return true;
    }
    if program == "git" {
        let runs = "-c rebase bisect submodule filter-branch config";
        return !words.iter().any(|word| one_of(runs, word));
    }
    matches!(program, "npm" | "pnpm" | "yarn")
        && words
            .get(1)
            .is_some_and(|word| one_of("run run-script test start install i ci add", word))
}

/// Whether a command gives what it is sent to a shell or another program.
pub(crate) fn runs_text(program: &str, words: &[&str]) -> bool {
    one_of(SHELLS, program) || words.iter().any(|word| program_name(word) == "xargs")
}

/// A path as its parts, with what a rule and a command may write differently made the same.
fn parts_of(path: &str) -> Vec<String> {
    let path = path.nfc().collect::<String>().replace('\\', "/");
    let trimmed = path.trim_end_matches('/');
    let path = if trimmed.is_empty() && !path.is_empty() {
        "/"
    } else {
        trimmed
    };
    path.to_lowercase().split('/').map(str::to_owned).collect()
}

/// Whether a word of a command could stand for a name in a rule. Bash leaves out names that start with a dot.
pub(crate) fn stands_for(word: &str, name: &str, windows: bool) -> bool {
    if !windows && name.starts_with('.') && word.starts_with(['*', '?', '[']) {
        return false;
    }
    if wild(name) {
        meets(word, name)
    } else {
        fits(word, name)
    }
}

fn on_windows(ruled: &str) -> bool {
    ruled.starts_with("//")
        || (ruled.as_bytes().get(1) == Some(&b':') && ruled.as_bytes()[0].is_ascii_alphabetic())
}

/// The parts of a path as Windows writes it: `/c/app` of Git Bash, `/mnt/c/app` of WSL and `\\?\C:\app` are `c:/app`.
fn with_drive(parts: Vec<String>) -> Vec<String> {
    let part = |at: usize| parts.get(at).map_or("", String::as_str);
    if parts.first().is_none_or(|first| !first.is_empty()) {
        return parts;
    }
    let is_drive =
        |part: &String| matches!(part.as_bytes(), [letter, b':'] if letter.is_ascii_lowercase());
    if let Some(at) = parts.iter().take(4).position(is_drive) {
        return parts[at..].to_vec();
    }
    let at = if matches!(part(1), "mnt" | "cygdrive") {
        2
    } else {
        1
    };
    let drive = part(at);
    if drive.len() == 1 && drive.as_bytes()[0].is_ascii_lowercase() {
        let own = std::iter::once(format!("{drive}:"));
        return own.chain(parts[at + 1..].iter().cloned()).collect();
    }
    parts
}

/// The parts of a path on a share as `/server/share`, also from its long form `\\?\UNC\server\share`.
fn with_share(parts: Vec<String>) -> Vec<String> {
    let long = parts.get(2).is_some_and(|part| part == "unc")
        && parts.get(1).is_some_and(|mark| mark.chars().count() == 1);
    if !long {
        return parts;
    }
    let top = std::iter::once(String::new());
    top.chain(parts.into_iter().skip(3)).collect()
}

/// A path without the first of two slashes, which a share has and a path in a command may have lost.
fn one_slash(path: &str) -> &str {
    path.strip_prefix('/')
        .filter(|rest| rest.starts_with('/'))
        .unwrap_or(path)
}

/// The parts of a path a command names, written the way the rule's path is.
fn parts_like(ruled: &str, named: &str) -> Vec<String> {
    let parts = parts_of(one_slash(named));
    match on_windows(ruled) {
        _ if ruled.starts_with("//") => with_share(parts),
        true => with_drive(parts),
        false => parts,
    }
}

/// Whether a path a command names is the rule's path (as `rule_path` writes it) or lies in it. A wildcard counts when
/// it could stand for it.
pub(crate) fn names_path(ruled: &str, named: &str) -> bool {
    let windows = on_windows(ruled);
    let asked = parts_like(ruled, named);
    let asked: Vec<&str> = asked.iter().map(String::as_str).collect();
    let parts: Vec<&str> = one_slash(ruled).split('/').collect();
    !ruled.is_empty() && takes_in(&parts, &asked, |word, name| stands_for(word, name, windows))
}

/// Whether a folder a command takes away holds the rule's path. `is_folder`: the rule says it is a folder. A `**` in a
/// rule could be in any folder, so only what comes before it counts.
pub(crate) fn holds_path(whole: &str, is_folder: bool, folder: &str) -> bool {
    if whole.is_empty() {
        return false;
    }
    let parts: Vec<&str> = one_slash(whole).split('/').collect();
    let open = parts.iter().position(|part| *part == "**");
    let ruled = &parts[..open.unwrap_or(parts.len())];
    let asked = parts_like(whole, if folder == "/" { "" } else { folder });
    let windows = on_windows(whole);
    let same = |words: &[String], start: usize| {
        words
            .iter()
            .zip(&ruled[start..])
            .all(|(word, name)| stands_for(word, name, windows))
    };
    let from = |start: usize, words: &[String]| {
        !words.is_empty() && words.len() <= ruled.len() - start && same(words, start)
    };
    if from(0, &asked) {
        return true;
    }
    let Some(last) = asked.iter().rposition(|part| part == "**") else {
        return false;
    };
    let (top, names) = (&asked[..last], &asked[last + 1..]);
    let known = !top.is_empty() && !top.iter().any(|part| part == "**");
    if known && (top.len() > ruled.len() || !same(top, 0)) {
        return false;
    }
    // Files taken away by a pattern can lie in a blocked folder, and a rule without a dot in its name is read as one.
    let is_folder = is_folder || !parts.last().is_some_and(|name| name.contains('.'));
    if known && is_folder && names.iter().any(|name| wild(name)) {
        return true;
    }
    let first = if known { top.len().max(1) } else { 1 };
    (first..ruled.len()).any(|start| from(start, names))
}

/// The line without the text it only writes to a file or a message, where no program in it could run that text.
pub(crate) fn without_kept_text(command: &str) -> String {
    let text = join_lines(command);
    if !text.contains("<<") {
        return text;
    }
    let commands = commands_in(&text, false, 0, &mut Values::new(), Some(0));
    let keeps = commands.iter().all(|one| {
        let words: Vec<(&str, &str)> = one
            .words
            .iter()
            .map(|word| (word.bash.as_str(), word.windows.as_str()))
            .collect();
        let (start, name) = program_in(&words);
        let rest: Vec<&str> = words[start..].iter().map(|(bash, _)| *bash).collect();
        name.is_empty() || (one_of(KEEPERS, &name) && (name != "git" || runs_no_word(&name, &rest)))
    });
    if !keeps {
        return text;
    }
    let mut left: Vec<char> = text.chars().collect();
    let mut bodies: Vec<(usize, usize)> = commands
        .iter()
        .flat_map(|one| &one.bodies)
        .filter(|body| !(body.filled && (body.text.contains("$(") || body.text.contains('`'))))
        .filter_map(|body| Some((body.from?, body.text.chars().count())))
        .collect();
    bodies.sort_unstable();
    for (from, size) in bodies.into_iter().rev() {
        left.drain(from..from + size);
    }
    left.into_iter().collect()
}

/// Whether a command searches whole folders with a program that is asked about anyway, so only Smart mode needs to know.
pub(crate) fn searches_folders(command: &str) -> bool {
    static SEARCHES: Pattern = OnceLock::new();
    let bare = join_lines(command).replace(['"', '\'', '\\', '^', '`'], "");
    cached(
        &SEARCHES,
        r"(?:^|[\s;&|(/])(?:(?:ag|ack|rgrep)\b|[a-z]*grep\b[\s\S]*\s-(?:[a-z\d]*r|d\s*rec|-(?:rec|der|di[a-z]*[=\s]\s*rec))|git\b[\s\S]*\sgrep\b)",
        IGNORE_CASE,
    )
    .is_none_or(|regex| regex.is_match(&bare))
}

/// Whether a command prints files its words do not name, as a search or a comparison does.
pub(crate) fn reads_unnamed(command: &str) -> bool {
    static READS: Pattern = OnceLock::new();
    static LISTS: Pattern = OnceLock::new();
    static PLAIN: Pattern = OnceLock::new();
    static CONTENTS: Pattern = OnceLock::new();
    static OTHERS: Pattern = OnceLock::new();
    static GIT: Pattern = OnceLock::new();
    let bare = join_lines(command).replace(['"', '\'', '\\', '^', '`'], "");
    let has = |cell: &'static Pattern, source: &str| {
        cached(cell, source, IGNORE_CASE).is_none_or(|regex| regex.is_match(&bare))
    };
    if !has(
        &READS,
        r"\brg\b|\bgit\b[\s\S]*\b(diff\b|show\b(?!-current|-ref|-branch)|log\b|blame\b|status\b[\s\S]*\s-(-v|[a-z]*v))",
    ) {
        return false;
    }
    // Flags of "git log", "git diff" and "git show" that leave out what the files hold, and ones that change nothing.
    let lists = |flag: &str| {
        matches(
            &LISTS,
            r"^--(stat|shortstat|numstat|name-only|name-status|quiet)$",
            flag,
        )
    };
    let plain = |flag: &str| {
        matches(
            &PLAIN,
            r"^(-\d+|-n|--(oneline|graph|all|decorate|cached|staged|no-merges|merges|first-parent|reverse|no-pager|abbrev-commit|follow)|--(max-count|since|until|after|before|author|grep|pretty|format|date)=.*)$",
            flag,
        )
    };
    let flags: Vec<&str> = bare
        .split(is_js_space)
        .filter(|word| word.starts_with('-'))
        .collect();
    let listed = flags.iter().any(|flag| lists(flag)) || !has(&CONTENTS, r"\b(diff|show)\b");
    let once =
        cached(&GIT, r"\bgit\b", IGNORE_CASE).is_some_and(|regex| regex.find_all(&bare).len() == 1);
    !(listed
        && once
        && flags.iter().all(|flag| lists(flag) || plain(flag))
        && !has(&OTHERS, r"\b(rg|blame|status)\b"))
}
