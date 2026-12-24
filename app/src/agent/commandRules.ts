/** How a shell command is read for permissions: where one command ends and the next begins, and what
 * "always allow" remembers of it. A command that cannot be read safely is never covered by a grant. */

/** The grammars a command can be written in. Each reads quoting, grouping and redirects its own way.
 * "any" is a shell the runner may swap for another, so a line must read the same in all three. */
export type ShellDialect = "bash" | "pwsh" | "cmd" | "any";
type Grammar = Exclude<ShellDialect, "any">;
const GRAMMARS: Grammar[] = ["bash", "pwsh", "cmd"];

/** The grammar for a shell name. Any other name, or none, may run in any of the three. */
export function dialectFor(shell: string | null | undefined): ShellDialect {
  const name = String(shell ?? "").toLowerCase();
  if (name === "bash" || name === "sh" || name === "zsh") return "bash";
  if (name === "pwsh" || name === "powershell") return "pwsh";
  if (name === "cmd") return "cmd";
  return "any";
}

/** What the text before a "#" ends with when the "#" starts a comment. PowerShell also starts one after a quote or a comma. */
const COMMENT_AFTER: Record<Grammar, RegExp> = { bash: /^$|\s$/, pwsh: /^$|[\s\u0085,"'‘-„]$/, cmd: /^$/ };

// Writing output to nowhere, or folding errors into output, changes nothing on disk. In PowerShell
// "/dev/null" is a real path on the current drive, and in bash "$null" is an empty variable.
const HARMLESS_REDIRECTS: Record<Grammar, RegExp> = {
  bash: /\s*(?:\d|&)?>\s*(?:&\d|\/dev\/null)(?=\s|$)/g,
  pwsh: /\s*(?:\d|\*)?>\s*(?:&\d|\$null|nul)(?=\s|$)/gi,
  cmd: /\s*\d?>\s*(?:&\d|nul)(?=\s|$)/gi,
};

/** Programs whose first word says nothing about what they will do: a grant for "python" would
 * allow any script, so a grant for one of these names the whole command instead. */
const INTERPRETERS = new Set([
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
]);

/** Programs that run the command after them, other shells and script hosts, and shell keywords. Their
 * first two words say nothing about what runs, so a grant for one names the whole command too. */
const WRAPPERS = new Set([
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
]);

/** Two-word runners whose rest is a command of its own. These keep the whole line. */
const WHOLE_RUNNERS = new Set(["docker exec", "kubectl exec", "go run"]);
/** These keep the runner and what "always allow" would keep of the command it runs. */
const RUNNERS = new Set([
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
]);

/** Global git options that take a value before the subcommand, as in "git -C dir push". */
const GIT_VALUE_OPTIONS = new Set(["-c", "-C", "--git-dir", "--work-tree", "--namespace", "--exec-path"]);
const GIT_FLAG_OPTIONS = new Set(["--no-pager", "-P", "--paginate", "-p", "--bare", "--no-optional-locks"]);
/** Global git options that change which program or repository runs, so the subcommand no longer says what happens. */
const GIT_HIDING_OPTIONS = new Set(["-c", "--git-dir", "--work-tree", "--exec-path", "--namespace"]);

/** The longest prefix kept, in words: "npm run" covers every script. gh keeps three, "gh pr list" rather than "gh pr",
 * which would allow merging. */
const PREFIX_WORDS = 2;
const LONG_PREFIX = new Set(["gh"]);

const normalise = (text: string) => text.trim().replace(/\s+/g, " ");

/** Quoted text in each grammar: only bash lets a backslash protect a quote, and cmd has no single quotes. */
const QUOTED: Record<Grammar, RegExp> = {
  bash: /"(?:\\.|[^"\\])*"|'[^']*'/g,
  pwsh: /"[^"]*"|'[^']*'/g,
  cmd: /"[^"]*"/g,
};

/** The text with the inside of quotes blanked, for checks on syntax that quoting makes plain text. */
function unquoted(text: string, dialect: Grammar): string {
  return text.replace(QUOTED[dialect], '""');
}

/** Bash drops a backslash at the end of a line, so the word it is in goes on in the next line. */
export function joinLines(command: string): string {
  return command.replace(/"(?:\\[\s\S]|[^"\\])*"|'[^']*'|\\[\s\S]/g, (part) =>
    part.startsWith("'") ? part : part.replace(/\\([\s\S])/g, (pair, next) => (next === "\n" ? "" : pair)),
  );
}

/** Whether the line holds something no reader of the text can follow in this grammar. */
function opaque(text: string, dialect: Grammar): boolean {
  // Substitutions and process substitutions run a command the text never shows.
  if (/\$\(|`|<\(|>\(/.test(text)) return true;

  if (dialect === "bash") {
    // Subshells, groups and here documents hide or defer commands; "${" and "$((" expand arbitrarily.
    return /[(){}]|<<|\$\{/.test(unquoted(text, dialect)) || /\$\{/.test(text);
  }

  if (dialect === "pwsh") {
    // Script blocks, sub-expressions, array and hash literals, block comments, the call operator,
    // dot sourcing and the stop-parsing token all run text the splitter cannot see. PowerShell also
    // reads typographic quotes as quotes, and a here-string spans lines the splitter would cut.
    return /[(){}]|<#|#>|--%/.test(unquoted(text, dialect)) || /[\u2018-\u201E]|@["']/.test(text);
  }

  // cmd expands %VAR% and ^ escapes before it parses, so neither can be read from the text.
  return /[%^]/.test(text) || /[(){}]/.test(unquoted(text, dialect));
}

/** The separate commands in a command line, or null when it runs something no reader can see: a
 * substitution, a quote left open, a redirect that writes a file or a construct of the dialect. */
export function commandSegments(
  command: string | null | undefined,
  dialect: ShellDialect = "bash",
): string[] | null {
  if (dialect !== "any") return segmentsIn(command, dialect);
  // The line runs in one of three shells, so it is read only when all three read it the same way.
  const readings = GRAMMARS.map((grammar) => segmentsIn(command, grammar));
  const [first] = readings;
  if (!first) return null;
  const same = (other: string[] | null) =>
    !!other && other.length === first.length && other.every((segment, i) => segment === first[i]);
  return readings.every(same) ? first : null;
}

function segmentsIn(command: string | null | undefined, dialect: Grammar): string[] | null {
  const written = String(command ?? "");
  const text = (dialect === "bash" ? joinLines(written) : written).replace(HARMLESS_REDIRECTS[dialect], " ").trim();
  if (!text) return null;
  if (opaque(text, dialect)) return null;

  const segments: string[] = [];
  let current = "";
  let quote: string | null = null;

  const push = () => {
    const segment = normalise(current);
    if (segment) segments.push(segment);
    current = "";
  };

  for (let index = 0; index < text.length; index += 1) {
    const character = text[index];

    if (quote) {
      current += character;
      // Bash lets a backslash protect a quote inside double quotes; PowerShell uses a backtick, which
      // is already refused above.
      if (quote === '"' && dialect === "bash" && character === "\\" && index + 1 < text.length) {
        index += 1;
        current += text[index];
        continue;
      }
      if (character === quote) quote = null;
      continue;
    }

    if (dialect === "bash" && character === "\\") {
      // A protected character is text, not syntax; a trailing backslash joins lines, so it is unreadable.
      if (index + 1 >= text.length) return null;
      index += 1;
      current += `\\${text[index]}`;
      continue;
    }

    // A comment hides the rest of the line: in bash from a "#" that starts a word, in PowerShell from any.
    if (character === "#" && dialect !== "cmd" && COMMENT_AFTER[dialect].test(current)) return null;

    // Bash reads $'...' with its own escapes.
    if (dialect === "bash" && character === "$" && text[index + 1] === "'") return null;

    if (character === '"' || (character === "'" && dialect !== "cmd")) {
      quote = character;
      current += character;
      continue;
    }

    if (character === ">" || character === "<") return null;

    if (character === "&") {
      // "&&" chains in bash, cmd and PowerShell 7. A lone "&" backgrounds in bash and runs a command
      // in cmd; in PowerShell it is the call operator, which runs whatever follows it.
      if (text[index + 1] === "&") {
        index += 1;
        push();
        continue;
      }
      if (dialect === "pwsh" || dialect === "cmd") return null;
      push();
      continue;
    }

    if (character === ";" || character === "|" || character === "\n" || character === "\r") {
      push();
      continue;
    }

    current += character;
  }

  if (quote) return null;
  push();

  if (segments.length === 0) return null;

  for (const segment of segments) {
    const first = segment.split(" ")[0];
    // A command named by a variable or a dot-sourced script is unknown until it runs.
    if (first.startsWith("$") || first.startsWith("\\$")) return null;
    if (dialect !== "cmd" && first === ".") return null;
    if (dialect === "bash" && first === "!") return null;
    // cmd's "if" runs the command after its condition.
    if (dialect === "cmd" && first.toLowerCase() === "if") return null;
  }

  return segments;
}

/** The index where a git command's subcommand starts, after global options such as "-C dir". */
function gitSubcommandStart(words: string[]): number {
  let start = 1;
  while (start < words.length) {
    const word = words[start];
    if (GIT_FLAG_OPTIONS.has(word)) start += 1;
    else if (GIT_VALUE_OPTIONS.has(word)) start += 2;
    else if (GIT_VALUE_OPTIONS.has(word.split("=")[0]) && word.includes("=")) start += 1;
    else break;
  }
  return start;
}

/** Whether git's global options include one that changes which program or repository runs. */
function gitHidesCommand(words: string[]): boolean {
  return words.slice(1, gitSubcommandStart(words)).some((word) => GIT_HIDING_OPTIONS.has(word.split("=")[0]));
}

/** A command with git's global options removed, so a grant for "git push" covers "git -C dir push". */
export function canonical(segment: string): string {
  const words = segment.split(" ");
  if (words[0].toLowerCase() !== "git" || gitHidesCommand(words)) return segment;
  const start = gitSubcommandStart(words);
  return start >= words.length ? segment : ["git", ...words.slice(start)].join(" ");
}

/** A program's bare name: no folder, no Windows extension and no version number, so "python3.12" is "python". */
export function programName(word: string): string {
  const name = word.toLowerCase();
  const base = name.slice(Math.max(name.lastIndexOf("/"), name.lastIndexOf("\\")) + 1);
  return base.replace(/\.(exe|cmd|bat|ps1|com)$/, "").replace(/[\d.]+$/, "");
}

/** Whether a first word says too little about what runs: a path, a quoted or escaped name, a variable
 * assignment, an interpreter or a program that runs the command after it. */
function namesWholeLine(first: string): boolean {
  if (/["'\\/]/.test(first)) return true;
  if (/^[A-Za-z_][A-Za-z0-9_]*(?:\[[^\]]*\])?\+?=/.test(first)) return true;
  const name = programName(first);
  return INTERPRETERS.has(name) || WRAPPERS.has(name);
}

/** What "always allow" keeps of one command: its leading words up to the first flag, or the whole
 * command when its first words do not say what runs. */
export function commandPrefix(segment: string): string {
  const line = normalise(segment);
  const words = line.split(" ");
  if (namesWholeLine(words[0])) return line;

  const head = words[0].toLowerCase();
  if (words.length > 1) {
    const runner = `${head} ${words[1].toLowerCase()}`;
    if (WHOLE_RUNNERS.has(runner)) return line;
    if (RUNNERS.has(runner)) {
      const rest = words.slice(2);
      if (rest.length === 0 || rest[0].startsWith("-")) return line;
      return `${words[0]} ${words[1]} ${commandPrefix(rest.join(" "))}`;
    }
  }

  let start = 0;
  if (head === "git") {
    // "git -C dir push --force" is a push; a grant must not become one for every git command.
    if (gitHidesCommand(words)) return line;
    start = gitSubcommandStart(words);
    if (start >= words.length) return line;
  }

  const kept: string[] = [words[0]];
  for (const word of words.slice(start === 0 ? 1 : start)) {
    if (word.startsWith("-") || (word.startsWith("/") && kept.length > 0)) break;
    kept.push(word);
    if (kept.length === (LONG_PREFIX.has(head) ? 3 : PREFIX_WORDS)) break;
  }
  return kept.join(" ");
}

/** Whether a saved grant was cut at a width the current rules no longer allow: a short grant whose
 * command must now be named whole. Older builds cut "time npm" or "uv run" this way. */
export function outdatedCommandGrant(target: string): boolean {
  const words = normalise(target).split(" ");
  if (words.length > PREFIX_WORDS || INTERPRETERS.has(words[0].toLowerCase())) return false;
  return commandPrefix(`${target} --`) === `${normalise(target)} --`;
}

/** The prefixes "always allow" would store for a command line, one per command in it. Empty when
 * the line cannot be read safely, so nothing about it is remembered. */
export function commandGrantTargets(
  command: string | null | undefined,
  dialect: ShellDialect = "bash",
): string[] {
  const segments = commandSegments(command, dialect);
  if (!segments) return [];
  return [...new Set(segments.map(commandPrefix))];
}

/** Whether every command in a line is one the user has already allowed. */
export function commandCovered(
  allowed: string[],
  command: string | null | undefined,
  dialect: ShellDialect = "bash",
): boolean {
  const segments = commandSegments(command, dialect);
  if (!segments) return false;

  const prefixes = allowed.map(normalise).filter(Boolean);
  const matches = (segment: string, prefix: string) => {
    const text = canonical(segment).toLowerCase();
    return text === prefix.toLowerCase() || text.startsWith(`${prefix.toLowerCase()} `);
  };

  return segments.every((segment) => prefixes.some((prefix) => matches(segment, prefix)));
}
