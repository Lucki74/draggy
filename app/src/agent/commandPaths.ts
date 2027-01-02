import { joinLines, programName } from "./commandRules";

/** The files a shell command names, for "Never allow" path rules. A program can still reach a file no word names. */

function isAbsolute(path: string): boolean {
  return /^([a-zA-Z]:)?[\\/]/.test(path.trim()) || path.trim().startsWith("~");
}

export function joinPath(root: string, relative: string): string {
  return `${root.replace(/[\\/]+$/, "")}/${relative.trim().replace(/^\.?[\\/]+/, "")}`;
}

/** A path as a full path: a relative one read from the folder, with "." and ".." worked out. */
export function inFolder(folder: string, path: string): string {
  const full = (isAbsolute(path) ? path : joinPath(folder, path)).replace(/\\/g, "/");
  // A project on a network share keeps the two slashes its path starts with, as its rules do.
  const share = /^[\\/]{2}/.test(folder) && full.startsWith("//") ? "/" : "";
  const [first, ...rest] = full.split("/");
  const parts = [first];
  for (const part of rest) {
    if (part === "..") {
      if (parts.length > 1) parts.pop();
    } else if (part && part !== ".") parts.push(part);
  }
  return share + (parts.join("/") || "/");
}

export function normalisePath(value: string): string {
  return value
    .normalize("NFC")
    .trim()
    .replace(/[\\/]\*\*?$/, "")
    .replace(/\\/g, "/")
    .replace(/\/+$/, "")
    .toLowerCase();
}

const isWild = (text: string) => /[*?[]/.test(text);

/** Whether a character is one of those a "[...]" names. */
function inGroup(group: string, letter: string): boolean {
  const not = /^\[[!^]/.test(group);
  const names = Array.from(group.slice(not ? 2 : 1, -1));
  let found = false;
  for (let at = 0; at < names.length; at += 1) {
    const range = names[at + 1] === "-" && at + 2 < names.length;
    found ||= range ? names[at] <= letter && letter <= names[at + 2] : names[at] === letter;
    if (range) at += 2;
  }
  return found !== not;
}

/** Whether the text fits the pattern, where "*" is any text, "?" one character and "[...]" one of several. `exact`: it
 * has to be one of those, and a name that is all brackets, such as "[id]", is only itself. */
export function fits(pattern: string, text: string, exact = false): boolean {
  if (pattern === text) return true;
  if (!isWild(pattern) || (exact && (/^\[{1,2}[\w.-]+\]{1,2}$/.test(pattern) || pattern.includes("[:")))) return false;
  const wild = pattern.match(/\[(?:\[:[^\]]*:\]|[^\]])+\]|[\s\S]/gu) ?? [];
  const letters = Array.from(text);
  const same = (part: string | undefined, letter: string) =>
    part !== undefined && (part === "?" || part === letter || (part.length > 2 && (!exact || inGroup(part, letter))));
  let [at, from, star, retry] = [0, 0, -1, 0];
  while (from < letters.length) {
    if (wild[at] === "*") {
      star = at++;
      retry = from;
    } else if (same(wild[at], letters[from])) {
      at++;
      from++;
    } else if (star >= 0) {
      at = star + 1;
      from = ++retry;
    } else return false;
  }
  return wild.slice(at).every((part) => part === "*");
}

/** A variable set in front of a command. */
const SETTING = /^[A-Za-z_]\w*\+?=/;

/** The wildcards of a name, with "[...]" read as any one character. */
const plainWild = (pattern: string) => pattern.replace(/\[(?:\[:[^\]]*:\]|[^\]])+\]/g, "?");

/** Whether one name could fit both patterns. */
function meets(one: string, other: string): boolean {
  if (one === other) return true;
  const [a, b] = [Array.from(plainWild(one)), Array.from(plainWild(other))];
  let row = Array.from({ length: b.length + 1 }, (_, at) => b.slice(at).every((part) => part === "*"));
  for (let i = a.length - 1; i >= 0; i -= 1) {
    const next: boolean[] = [];
    for (let j = b.length; j >= 0; j -= 1) {
      if (a[i] === "*") next[j] = row[j] || (j < b.length && next[j + 1]);
      else if (b[j] === "*") next[j] = row[j] || next[j + 1];
      else next[j] = j < b.length && row[j + 1] && (a[i] === b[j] || a[i] === "?" || b[j] === "?");
    }
    row = next;
  }
  return row[0];
}

/** Whether the parts of a path start with those of the rule. On both sides "**" is any number of folders; in the path it
 * never stands for the last part of the rule alone, or every unknown folder would be a blocked one. */
function takesIn(ruled: string[], asked: string[], same: (word: string, name: string) => boolean): boolean {
  if (!ruled.includes("**") && !asked.includes("**")) return ruled.length <= asked.length && ruled.every((part, at) => same(asked[at], part));
  const size = asked.length;
  let row: boolean[] = Array(size + 1).fill(true);
  for (let i = ruled.length - 1; i >= 0; i -= 1) {
    const next: boolean[] = Array(size + 1).fill(false);
    if (ruled[i] === "**") next[size] = row[size];
    for (let j = size - 1; j >= 0; j -= 1) {
      if (ruled[i] === "**") next[j] = row[j] || next[j + 1];
      else if (asked[j] !== "**") next[j] = row[j + 1] && same(asked[j], ruled[i]);
      else next[j] = j + 1 < size && (next[j + 1] || (i < ruled.length - 1 && row[j]));
    }
    row = next;
  }
  return row[0];
}

/** Whether a path is the one a rule names, or lies in it. In a rule "*" and "?" stand for parts of a name.
 * `exact`: a "[...]" allows no more than it says. */
export function pathCovers(rule: string, target: string, exact = false): boolean {
  const ruled = normalisePath(rule);
  const asked = normalisePath(target);
  if (!ruled) return false;
  if (!isWild(ruled)) return asked === ruled || asked.startsWith(`${ruled}/`);
  return takesIn(ruled.split("/"), asked.split("/"), (word, name) => fits(name, word, exact));
}

/** A path rule as a full path. A relative one is read from the project's folder, and a name with a wildcard and no
 * folder, such as "*.pem", holds in every folder of it. */
export function ruleIn(root: string | null | undefined, value: string): string {
  const bare = value.trim().replace(/^(["'])([\s\S]*)\1$/, "$2");
  const anywhere = isWild(bare) && !/[\\/]./.test(bare) ? `**/${bare}` : bare;
  const full = isAbsolute(bare) ? bare : root ? joinPath(root, anywhere) : anywhere;
  // Every path is compared with its "." and ".." worked out.
  if (!isAbsolute(full) || !/[\\/]\.\.?([\\/]|$)/.test(full)) return full;
  return inFolder("", full) + (/[\\/]$/.test(full) ? "/" : "");
}

/** Words before the program a command runs, and programs that run the command after them. */
const KEYWORDS = new Set("do then else elif if while until ! { } & time".split(" "));
const STARTERS = new Set("sudo doas env nice nohup timeout command builtin exec stdbuf xargs busybox".split(" "));
/** Programs that print their words. */
const TALKERS = new Set("echo printf write-output write-host".split(" "));
/** Programs that show or make names and never what a file holds, so a wildcard reads nothing. */
const LISTERS = new Set("ls dir get-childitem gci stat du tree test [ [[ basename dirname realpath readlink mkdir touch select-object format-list format-table fl ft".split(" "));
/** Programs whose plain words are names of tasks, packages, branches and the like. */
const TASKERS = new Set(
  `npm pnpm yarn bun npx bunx cargo rustup go make kubectl oc docker podman docker-compose gh glab just task gradle gradlew mvn mvnw
  dotnet deno xcodebuild xcrun tsc vite vitest jest turbo nx bazel flutter dart rails mix sbt pdm hatch tox nox poetry uv uvx pip pipx pipenv conda terraform helm brew apt apt-get dnf yum choco winget systemctl service launchctl
  for select case export unset set alias kill pkill killall which man nvm rake bundle composer swift aws gcloud az exit return sleep date command
  next nuxt astro ng storybook eas expo fastlane ninja meson act tmux screen say ansible-playbook
  playwright cypress cmake ctest redis-cli psql artisan manage.py`.split(/\s+/),
);
const TASK_GIT = new Set("branch switch checkout push pull fetch merge rebase tag remote config worktree cherry-pick revert".split(" "));
/** Programs whose first plain word is a pattern. */
const FINDERS = new Set("grep egrep fgrep zgrep rg ag ack jq yq findstr select-string".split(" "));
const FINDER_VALUES = /^(-[ABCmdDgtT]|--(i?glob|type|type-not|include|exclude|exclude-dir|max-count|context|after-context|before-context|arg|argjson))$/;
/** Programs that print names they are given, or some of them, and ones that count them. */
const PASSERS = new Set("head tail sort grep egrep fgrep rg cut tr uniq sed tac rev awk gawk mawk sort-object where-object select-object".split(" "));
const COUNTERS = new Set(["wc", "measure-object"]);
/** What makes awk do more with a name than print it. */
const AWK_OPENS = /getline|system|(^|[^|])\|([^|]|$)|print[^;}]*>/;
/** PowerShell commands that open or move the files a list gives them, ones that run a block for each, and what opens a
 * file in such a block. */
const FED = new Set("get-content gc remove-item ri copy-item move-item select-string sls".split(" "));
const EACH = new Set(["foreach-object", "foreach", "%", "where-object"]);
const OPENERS = new Set("cat type copy cp move mv rm del".split(" "));
/** Programs that take names from what they are given. */
const NAMED = new Set(["xargs", "parallel", "read"]);
/** Scripts whose words name tasks, as in "php artisan test". */
const TASK_SCRIPT = /(^|\/)(artisan|manage\.py)$/;
/** Programs that take code, and shells. */
const CODERS = new Set("node nodejs deno python py pypy ipython ruby perl php awk gawk mawk osascript lua rscript tclsh".split(" "));
const SHELLS = new Set("sh bash zsh dash ksh fish eval cmd pwsh powershell iex invoke-expression".split(" "));
/** Programs that take a folder away with everything in it, and the flag they need for it. */
const REMOVERS: Record<string, RegExp | null> = {
  rm: /^(-[^-]*r|--rec)/i,
  "remove-item": /^-r/i,
  ri: /^-r/i,
  rmdir: /^\/s$/i,
  rd: /^\/s$/i,
  trash: null,
  del: null,
  erase: null,
  mv: null,
  move: null,
  "move-item": null,
  rimraf: null,
};
/** Programs that only show, keep or pass on what a here document gives them. */
const KEEPERS = new Set("cat tee git gh glab echo printf mkdir cd ls touch wc head tail pwd true test [ grep cp mv".split(" "));
/** Programs whose words are files, packages or names, none of which they run. */
const PLAIN_PROGRAMS = new Set(
  `cat head tail less more wc ls dir cd mkdir rmdir rm cp mv touch stat du file sort uniq cut diff tree basename dirname realpath chmod
  which where whereis man type command brew apt apt-get apk dnf yum pacman choco winget scoop pip pip3`.split(/\s+/),
);
/** Words that say in which folder a command runs. */
const FOLDER_PROGRAMS = new Set("cd pushd chdir set-location push-location sl".split(" "));
const FOLDER_FLAG = /^(-C|--cwd|--prefix|--directory)$/;
const JOINED_FOLDER = /^(?:-C|--(?:cwd|prefix|directory)=)([\s\S]+)$/;
/** Flags whose value is a message for people. */
const MESSAGE_FLAG = /^(-[a-z]*m|--message|--title|--body|-t|-b)$/;
/** Programs that take a file, or no text at all, where others take a message. */
const FILE_BODIES = new Set("aws curl ansible-playbook".split(" "));
const JOINED_MESSAGE = /^(-m|--(message|title|body)=)/;
const CODE_FLAG = /^(-c|-e|-x|--call|--eval|--command)$/;

/** Tests of "find" whose value is a pattern, and the flags that run a program on what it finds. */
const FIND_PATTERN = /^-i?(name|path|wholename|regex)$/;
const FIND_RUNS = /^-(exec|execdir|ok|okdir)$/;

/** More braces in one word are read as a wildcard, more moves in one line as a folder nobody knows, and commands deeper
 * in each other are left. */
const MOST_BRACES = 4;
const MOST_FOLDERS = 20;
const MOST_DEPTH = 12;
const MOST_NAMES = 5000;
/** Values of one variable, and ways to read one word, that are followed. */
const MOST_VALUES = 50;
/** A part of a word nobody knows before the command runs, and a wildcard that is plain text. */
const UNKNOWN = "\u0000";
const LITERAL = "\uFFFD";
/** What a name starts with whose folder nobody knows. */
const ANYWHERE = "\u0001/";

/** A word as bash gives it to the program, as Windows does, and as text to read again. */
interface Word {
  bash: string;
  windows: string;
  text: string;
  braces: boolean;
  /** The word with the variables the line sets filled in. */
  also?: string[];
}

/** Whether a shell, or a program that takes code or names, reads what a command is given or prints. */
interface Reads {
  shell: boolean;
  code: boolean;
}

interface Command {
  words: Word[];
  /** The files it is redirected to or from. */
  files: Word[];
  /** What a here document gives it, where that starts, and whether the shell fills it in first. */
  bodies: { text: string; from: number; filled: boolean }[];
  /** The command its output goes to. */
  next?: Command;
  /** Its output becomes part of another command. */
  inside: boolean;
  /** The next command runs only once this one has worked. */
  then: boolean;
}

/** The values a line gives its variables. */
type Values = Map<string, string[]>;

const dot: Word = { bash: ".", windows: ".", text: ".", braces: false };
const literal = (text: string) => text.replace(/[*?]/g, LITERAL);
const spaced = (word: Word) => /\s/.test(word.text);

/** Where the bracket opened at `start` closes, or the end of the text. */
function closing(text: string, start: number, depth = 0): number {
  const [open, close] = text[start] === "{" ? "{}" : "()";
  let opened = 0;
  for (let at = start; at < text.length; at += 1) {
    if (text[at] === "\\") at += 1;
    else if (text[at] === "'" || text[at] === '"') {
      const end = quoteEnd(text, at, depth);
      if (end < 0) break;
      at = end;
    } else if (text[at] === open) opened += 1;
    else if (text[at] === close && --opened === 0) return at;
  }
  return text.length;
}

/** Where the quote opened at `start` closes, or -1. */
function quoteEnd(text: string, start: number, depth = 0): number {
  if (text[start] === "'") return text.indexOf("'", start + 1);
  for (let at = start + 1; at < text.length && depth < MOST_DEPTH; at += 1) {
    if (text[at] === "\\") at += 1;
    else if (text[at] === '"') return at;
    else if (text[at] === "$" && text[at + 1] === "(") at = closing(text, at + 1, depth + 1);
  }
  return -1;
}

const lineEnd = (text: string, from: number) => {
  const end = text.indexOf("\n", from);
  return end < 0 ? text.length : end;
};

/** The commands in a text, those inside other commands included. `base` is where the text starts in the whole line. */
function commandsIn(text: string, inside: boolean, depth: number, values: Values = new Map(), base = 0): Command[] {
  const all: Command[] = [];
  if (depth > MOST_DEPTH) return all;
  const fresh = (): Command => ({ words: [], files: [], bodies: [], inside, then: false });
  let now = fresh();
  let before: Command | undefined;
  let word: Word | undefined;
  let toFile = false;
  // After one double quote that never closes, the rest are left out as well.
  let open = false;
  let endless = false;
  let waiting: { command: Command; end: string; tabs: boolean; filled: boolean }[] = [];

  const add = (bash: string, windows = bash, said = bash) => {
    word ??= { bash: "", windows: "", text: "", braces: false };
    word.bash += bash;
    word.windows += windows;
    word.text += said;
    word.also = word.also?.map((one) => one + bash);
  };
  const learn = (name: string, given: Word) => {
    const known = values.get(name) ?? [];
    for (const one of [given.bash, ...(given.also ?? [])]) {
      const value = one.replace(/^\w+\+?=/, "");
      if (value && value.length < 300 && !value.includes(UNKNOWN) && known.length < MOST_VALUES && !known.includes(value)) known.push(value);
    }
    if (known.length > 0) values.set(name, known);
  };
  const endWord = () => {
    if (word) (toFile ? now.files : now.words).push(word);
    const set = word && !toFile ? /^([A-Za-z_]\w*)\+?=/.exec(word.bash) : null;
    if (word && set) learn(set[1], word);
    if (word) toFile = false;
    word = undefined;
  };
  const endCommand = (piped: boolean, then = false) => {
    endWord();
    toFile = false;
    if (now.words.length + now.files.length === 0) return;
    // The names a loop goes over.
    const loop = now.words.findIndex((one, at) => one.bash === "for" && now.words[at + 2]?.bash === "in");
    if (loop >= 0) for (const one of now.words.slice(loop + 3)) learn(now.words[loop + 1].bash, one);
    now.then = then;
    if (before) before.next = now;
    before = piped ? now : undefined;
    all.push(now);
    now = fresh();
  };
  const nested = (part: string, from = NaN) => all.push(...commandsIn(part, true, depth + 1, values, base + from));
  /** A variable nobody knows, and what the line has set it to. */
  const variable = (name: string, said: string) => {
    const known = values.get(name) ?? [];
    const read = word?.also ?? [word?.bash ?? ""];
    add(UNKNOWN, UNKNOWN, said);
    if (word && known.length > 0) {
      word.also = read.flatMap((one) => known.map((value) => one + value)).slice(0, MOST_VALUES);
      word.braces ||= known.some((value) => value.includes("{"));
    }
  };
  /** Reads what the shell fills in at `at` and gives the index after it. */
  const fill = (at: number): number => {
    if (text[at] === "`") {
      let end = at + 1;
      while (end < text.length && text[end] !== "`") end += text[end] === "\\" ? 2 : 1;
      // Without a second one it is PowerShell's escape.
      if (end >= text.length) return at + 1;
      nested(text.slice(at + 1, end).replace(/\\([\\`$])/g, "$1"));
      add(UNKNOWN, UNKNOWN, text.slice(at, end + 1));
      return end + 1;
    }
    const next = text[at + 1];
    if (next === "(" || next === "{") {
      const end = closing(text, at + 1);
      const part = text.slice(at + 2, end);
      const other = next === "{" ? /^[\w@*#?!$-]+?:?[-=+]([\s\S]*)$/.exec(part)?.[1] : undefined;
      const sum = next === "(" && part.startsWith("(") && closing(part, 0) === part.length - 1;
      if (next === "(" ? !sum || /\$\(|`/.test(part) : /\$\(|`/.test(other ?? "")) nested(other ?? part, other === undefined ? at + 2 : NaN);
      const value = other === undefined ? UNKNOWN : other.replace(/["'\\]/g, "");
      if (next === "{" && other === undefined) variable(/^\w+/.exec(part)?.[0] ?? "", text.slice(at, end + 1));
      else add(value, value, text.slice(at, end + 1));
      return end + 1;
    }
    const name = /^\$(?:env:)?(?:\w+|[@*#?!$-])/i.exec(text.slice(at, at + 200))?.[0];
    if (name) variable(name.replace(/^\$(env:)?/i, ""), name);
    else if (next !== "'" && next !== '"') add("$");
    return at + (name?.length ?? 1);
  };

  let at = 0;
  while (at < text.length) {
    const c = text[at];
    const next = text[at + 1] ?? "";
    if (c === "\\") {
      add(literal(next), `/${next}`, c + next);
      at += 2;
    } else if (c === "'" || c === '"') {
      const end = open && c === '"' ? -1 : quoteEnd(text, at);
      if (end < 0) {
        open ||= c === '"';
        add(open ? "" : c);
        at += 1;
        continue;
      }
      add("");
      if (c === "'") {
        const part = text.slice(at + 1, end);
        add(literal(part), literal(part.replace(/\\+/g, "/")), part);
        at = end + 1;
        continue;
      }
      at += 1;
      while (at < end) {
        if (text[at] === "\\" && at + 1 < end) {
          const known = /["$`\\]/.test(text[at + 1]);
          add(literal(known ? text[at + 1] : `\\${text[at + 1]}`), `/${literal(text[at + 1])}`, known ? text[at + 1] : `\\${text[at + 1]}`);
          at += 2;
        } else if (text[at] === "$" || text[at] === "`") at = fill(at);
        else {
          add(literal(text[at]), literal(text[at]), text[at]);
          at += 1;
        }
      }
      at = end + 1;
    } else if (c === "$" || c === "`") at = fill(at);
    else if (c === "\n") {
      endCommand(false);
      at += 1;
      for (const { command, end, tabs, filled } of waiting) {
        let from: number = endless ? text.length : at;
        while (from < text.length) {
          const line = text.slice(from, lineEnd(text, from));
          if ((tabs ? line.replace(/^\t+/, "") : line).replace(/\r$/, "") === end) break;
          from = lineEnd(text, from) + 1;
        }
        // One that never ends is read as commands.
        endless ||= from >= text.length;
        if (endless) break;
        command.bodies.push({ text: text.slice(at, Math.max(at, from - 1)), from: base + at, filled });
        at = lineEnd(text, from) + 1;
      }
      waiting = [];
    } else if (/\s/.test(c)) {
      endWord();
      at += 1;
    } else if (c === "#" && !word) {
      while (at < text.length && text[at] !== "\n") at += 1;
    } else if (c === ";" || c === "(" || c === ")") {
      endCommand(false);
      at += 1;
    } else if (c === "|") {
      endCommand(next !== "|");
      at += next === "|" || next === "&" ? 2 : 1;
    } else if (c === "&") {
      if (next === ">") endWord();
      else endCommand(false, next === "&");
      at += next === "&" ? 2 : 1;
    } else if (c === "<" || c === ">") {
      const here = /^<<(-?)[ \t]*(\\?)(["']?)([^\s"'<>|&;()]+)\3/.exec(text.slice(at, at + 200));
      if (word && /^\d+$/.test(word.bash)) word = undefined;
      endWord();
      if (next === "(") {
        const end = closing(text, at + 1);
        nested(text.slice(at + 2, end), at + 2);
        at = end + 1;
      } else if (text.startsWith("<<<", at)) at += 3;
      else if (here) {
        waiting.push({ command: now, end: here[4], tabs: !!here[1], filled: !here[2] && !here[3] });
        at += here[0].length;
      } else {
        toFile = true;
        at += 1;
        while (/[>&|]/.test(text[at] ?? "")) at += 1;
      }
    } else {
      add(c, c === "^" ? "" : c, c);
      if (c === "{" && word) word.braces = true;
      at += 1;
    }
  }
  endCommand(false);
  return all;
}

/** "{a,b}.txt" as the words bash makes of it. */
function withoutBraces(word: string): string[] {
  const group = /^([\s\S]*?)\{([^{}]*(?:,|\.\.)[^{}]*)\}([\s\S]*)$/.exec(word);
  if (!group) return [word];
  const [, before, inside, after] = group;
  const braces = word.split("{").length - 1;
  if (braces > 50) return ["*"];
  if (braces >= MOST_BRACES || (braces > 1 && word.length > 200)) return withoutBraces(`${before}*${after}`);
  if (inside.includes(",")) return inside.split(",").flatMap((one) => withoutBraces(`${before}${one}${after}`));
  // "{1..12}" is one or two letters.
  const sizes = inside.split("..").slice(0, 2).map((end) => end.length);
  const least = Math.min(...sizes);
  const most = Math.max(least, Math.min(Math.max(...sizes), 9));
  return Array.from({ length: most - least + 1 }, (_, more) => "?".repeat(least + more)).flatMap((one) => withoutBraces(before + one + after));
}

/** A name as full paths: read from each of these folders, unless it says itself where it is. */
function placed(name: string, folders: string[]): string[] {
  if (name.startsWith(ANYWHERE)) return [inFolder("**", name.slice(ANYWHERE.length))];
  if (isAbsolute(name)) return [inFolder("", name)];
  return folders.map((one) => inFolder(one, name));
}

/** A full path, and the one it has on this computer where it starts with "/mnt/project", the sandbox's name for the
 * project's folder. */
export function outsideSandbox(path: string, folder: string | undefined): string[] {
  const [root, mount, project, ...rest] = path.split("/");
  if (!folder || root !== "" || !mount || mount === "**" || !fits(mount, "mnt")) return [path];
  if (project === "**") return [path, inFolder(folder, ["**", ...rest].join("/"))];
  return !project || fits(project, "project") ? [path, inFolder(folder, rest.join("/"))] : [path];
}

/** The paths a command names, and the ones it takes away with everything in them. */
export interface CommandPaths {
  named: string[];
  removed: string[];
  /** The disk gave no answer in time, so nothing says what the command reaches. */
  unanswered?: boolean;
}

/** Every path the words of a command name, for "Never allow" path rules: read from the project's folder, from the one
 * the last command ended in, and from each folder the line moves to. One whose folder is not known starts with "**". */
export function pathsInCommand(command: string, folder: string | undefined, last = folder, elsewhere = false): CommandPaths {
  const text = joinLines(command)
    .replace(/\$(?:env:)?(?:HOME|USERPROFILE)\b|\$\{(?:env:)?(?:HOME|USERPROFILE)\}|%USERPROFILE%/gi, "~")
    .replace(/\$PWD\b|\$\{PWD[^}]*\}|%CD%|\$\(pwd\)|`pwd`|(?<=^|\s)~\+(?=\/|\s|$)/gi, ".");
  // The names read from each list of folders, and the ones read from every folder of the line.
  type Names = Map<string[] | undefined, Set<string>>;
  const names: Names = new Map();
  const removed: Names = new Map();
  const moves: string[] = [];
  const values: Values = new Map();
  // While each command runs only after the last one worked, the folder of a line is known. After that a name is read from
  // every folder the line moves to.
  let place = folder && !elsewhere && !/CDPATH|OLDPWD/.test(text) ? [...new Set([folder, last ?? folder])] : undefined;

  const consider = (value: string, bare: boolean, wild: boolean, to = names, found = false) => {
    const rest = value.replaceAll(UNKNOWN, "").trim();
    const name = value.startsWith(UNKNOWN) && rest.startsWith("/") ? ANYWHERE + rest.slice(1) : rest;
    if (name && (bare || /[./\\*?[]/.test(name)) && (wild || !isWild(name.replace(ANYWHERE, "")))) {
      const list = to.get(place) ?? new Set();
      // Bash reads "**" as "*", other shells as any number of folders.
      to.set(place, list.add(name));
      if (!found && name.includes("**")) list.add(name.replace(/\*\*+/g, "*"));
    }
  };
  /** A word's braces written out, or read as a wildcard once a line has too many names. */
  const spread = (word: Word, form: string) =>
    !word.braces ? [form] : (names.get(place)?.size ?? 0) > MOST_NAMES ? [form.replace(/\{[^{}]*\}/g, "*")] : withoutBraces(form);
  /** A word can be a path, or hold one after a flag's letter or one of "=:,@". */
  const take = (word: Word, bare = true, wild = true) => {
    for (const form of new Set([word.bash, word.windows, ...(word.also ?? [])])) {
      for (const one of spread(word, form)) {
        consider(one, bare, wild);
        // Bash expands no wildcard after a flag's letter, only one in a word that is a path or a setting.
        if (/^-[^-]./u.test(one)) consider(one.replace(/^-./u, ""), bare, false);
        const pieces = one.split(/[=:,@]+/);
        const setting = SETTING.test(one);
        if (pieces.length > 1) for (const piece of pieces) consider(piece, bare, setting && !/^\*+$/.test(piece));
      }
    }
  };
  /** Code names a file in quotes, or as a word with a dot or a slash in it. */
  const code = (text: string) => {
    for (const [, one, two] of text.matchAll(/"([^"]*)"|'([^']*)'/g)) consider(literal(one ?? two), false, false);
    for (const piece of literal(text).split(/[\s;|&<>()"'`=:,@]+/)) consider(piece, false, false);
  };

  const visit = (commands: Command[], depth: number) => {
    const again = (part: string) => {
      const kept = place;
      place = undefined;
      if (depth < MOST_DEPTH) visit(commandsIn(part, false, depth, values), depth + 1);
      place = kept;
    };
    const programs = commands.map((one) => programIn(one.words.map((word) => word.bash), one.words.map((word) => word.windows)));
    // What a command prints reaches every program after it in the pipe, so the last is looked at first.
    const kinds = commands.map((one) => one.words.map((word) => programName(word.windows)));
    const reads = (names: string[], then?: Reads): Reads => ({
      shell: !!then?.shell || names.some((name) => SHELLS.has(name)),
      code: !!then?.code || names.some((name) => CODERS.has(name) || name === "xargs"),
    });
    const after = new Map<Command, Reads>();
    for (let at = commands.length - 1; at >= 0; at -= 1) after.set(commands[at], reads(kinds[at], commands[at].next && after.get(commands[at].next as Command)));
    const has = (one: Command, ...lists: Set<string>[]) => kinds[commands.indexOf(one)].some((kind) => lists.some((list) => list.has(kind)));
    const passes = (one: Command) => {
      const [start, name] = programs[commands.indexOf(one)];
      const words = one.words.slice(start + 1).map((word) => word.text);
      const opens = one.words.slice(0, start).some((word) => programName(word.windows) === "xargs");
      const code = words.filter((word, at) => !word.startsWith("-F") && words[at - 1] !== "-F");
      return PASSERS.has(name) && !opens && !(/awk$/.test(name) && code.some((word) => /^(-f|--file)/.test(word) || AWK_OPENS.test(word))) && !(name === "where-object" && has(one, SHELLS, CODERS, FED));
    };
    /** The commands after this one in its pipe, up to one that only counts. */
    const later = (one: Command) => {
      const rest: Command[] = [];
      for (let next = one.next; next; next = next.next) rest.push(next);
      const counts = rest.findIndex((next) => COUNTERS.has(programs[commands.indexOf(next)][1]) && !has(next, NAMED));
      return { rest: counts < 0 ? rest : rest.slice(0, counts), counted: counts >= 0 };
    };
    /** Whether the names a command prints are given to one that reads them, or become words of another command. */
    const handed = (one: Command) => {
      const { rest, counted } = later(one);
      return (
        rest.some((next) => (has(next, SHELLS, CODERS, FED, NAMED) && !passes(next)) || (has(next, EACH) && has(next, OPENERS))) || (one.inside && !counted)
      );
    };
    /** The words of a command without the text of a message, or the code of awk, which only looks like a name. */
    const own = (one: Command, start: number, name: string) => {
      const words = one.words.slice(start + 1);
      const script = /awk$/.test(name) ? words.find((word) => !word.bash.startsWith("-")) : undefined;
      const message = (word: Word, at: number) => !FILE_BODIES.has(name) && (JOINED_MESSAGE.test(word.bash) || MESSAGE_FLAG.test(words[at - 1]?.bash ?? ""));
      return words.filter((word, at) => word !== script && !(script && /(^|[^$])\{/.test(word.text)) && !message(word, at));
    };
    const filled = (words: Word[]) => words.some((word) => /[$`]/.test(word.text) || word.bash.includes(UNKNOWN));
    // The names a loop goes over are only shown.
    const quiet = programs.every(([, name]) => !name || TALKERS.has(name) || LISTERS.has(name) || TASKERS.has(name) || name === "done");
    // The same for a list that is passed on: no file and no tool is named by a variable that could hold one of them.
    const fed = new Set(commands.map((one) => one.next));
    const shown = commands.every((one, at) => {
      const [start, name] = programs[at];
      if (filled(one.files)) return false;
      if (!name || TALKERS.has(name) || LISTERS.has(name) || name === "done" || name === "read") return true;
      // A loop and a variable only hold the names; what is then given one is looked at by itself.
      if (name === "for" || name === "export") return true;
      if (filled(own(one, start, name))) return false;
      if (TASKERS.has(name)) return !has(one, NAMED);
      if (name === "git") return one.words[start + 1]?.bash === "commit" && !has(one, NAMED);
      return fed.has(one) && ((COUNTERS.has(name) && !has(one, NAMED)) || passes(one));
    });
    const look = (one: Command, index: number) => {
      const [start, name] = programs[index];
      one.files.forEach((file) => take(file));
      const readers = one.next && after.get(one.next);
      const all = kinds[index];
      for (const { text: body, filled } of one.bodies) {
        const by = after.get(one);
        if (by?.shell) again(body);
        else if (by?.code) code(body);
        else if (filled) {
          for (let at = 0; at < body.length; at += 1) {
            if (body[at] !== "`" && !body.startsWith("$(", at)) continue;
            const end = body[at] === "`" ? body.indexOf("`", at + 1) : closing(body, at + 1);
            if (end < 0) break;
            again(body.slice(at + (body[at] === "`" ? 1 : 2), end));
            at = end;
          }
        }
      }
      one.words.slice(0, start).forEach((word) => /=/.test(word.bash) && take(word, false));
      if (!name) return;
      take(one.words[start], false);
      const args = one.words.slice(start + 1);

      if (TALKERS.has(name)) {
        if (readers?.shell) again(args.map((word) => word.text).join(" "));
        else if (readers?.code || (!shown && later(one).rest.some((next) => has(next, NAMED) && !passes(next)))) {
          args.forEach((word) => take(word));
          if (one.next && emptied(one.next, true)) gone(args);
        } else if (one.inside) args.filter((word) => !spaced(word)).forEach((word) => take(word, false));
        return;
      }
      if (name === "eval" || name === "iex" || name === "invoke-expression") {
        again(args.map((word) => word.text).join(" "));
        return;
      }

      const finder = FINDERS.has(name);
      let bare = !TASKERS.has(name) && !(CODERS.has(name) && TASK_SCRIPT.test(args.find((word) => !word.bash.startsWith("-"))?.bash ?? ""));
      let sub = "";
      let from = 0;
      if (name === "git") {
        while (from < args.length && args[from].bash.startsWith("-")) from += /^(-c|-C|--git-dir|--work-tree|--namespace)$/.test(args[from].bash) ? 2 : 1;
        sub = args[from]?.bash.toLowerCase() ?? "";
        bare = !TASK_GIT.has(sub);
        // The words name branches, not files.
        const makes = sub === "switch" || sub === "branch" || (sub === "checkout" && args.some((word) => /^-[bB]$/.test(word.bash)));
        if (makes) return;
      }
      const flags = args.map((word) => word.bash);
      if (FOLDER_PROGRAMS.has(name)) {
        const to = args.find((word) => !/^(-[A-Za-z-]+|\/d)$/i.test(word.bash));
        moves.push(to?.bash ?? "~", ...(to?.also ?? []));
      }
      if (!finder) {
        flags.forEach((flag, at) => {
          const to = JOINED_FOLDER.exec(flag)?.[1] ?? (FOLDER_FLAG.test(flag) ? (flags[at + 1] ?? "~") : undefined);
          if (to === undefined) return;
          moves.push(to);
          consider(to, true, true);
        });
      }

      const compares = /^(test|\[\[?)$/.test(name);
      const wild = !((LISTERS.has(name) && (shown || !handed(one))) || (name === "for" && quiet));
      const runsShell = all.slice(start).some((kind) => SHELLS.has(kind));
      const runsCode = all.slice(start).some((kind) => CODERS.has(kind));
      const takesCode = (at: number) => runsCode || bare || CODE_FLAG.test(flags[at - 1] ?? "");
      let pattern = (finder && !flags.some((flag) => /^-pattern$/i.test(flag) || /^(-[a-zA-Z]*[ef]|--regexp|--file|--files)(=|$)|^-[ef]/.test(flag))) || (name === "git" && sub === "grep");
      let isPath = false;
      args.forEach((word, at) => {
        const flag = flags[at];
        const before = flags[at - 1] ?? "";
        if (at < from || (name === "git" && at === from)) return;
        if (flag === "--") {
          isPath = name === "git";
          return;
        }
        if (finder && (FINDER_VALUES.test(before) || /^(-e|--regexp|-pattern)$/i.test(before))) return;
        if (finder && /^--(i?glob|include|exclude|exclude-dir|regexp)=/.test(flag)) return;
        if (pattern && !flag.startsWith("-") && !/^-(literal)?path$|,$/i.test(before)) {
          pattern = false;
          // "Select-String -Path a.ts ,b.ts KEY" goes on with its files.
          if (name !== "select-string" || !flag.startsWith(",")) return;
        }
        if (name === "find" && FIND_PATTERN.test(before)) return;
        if (/^--(message|title|body|grep)=/.test(flag)) return;
        if (/^-[mk]$/.test(before) && (CODERS.has(name) || name === "pytest")) return;
        if (!spaced(word)) {
          if ((runsCode || (name !== "sed" && CODE_FLAG.test(before.startsWith("-") ? before : flag.replace(/=.*/s, "")))) && /[(){};$]/.test(word.text)) code(word.text);
          take(word, compares ? /^-[a-z]$/.test(before) : bare || isPath, wild);
          return;
        }
        if (MESSAGE_FLAG.test(before) || JOINED_MESSAGE.test(flag)) return;
        take(word, false, wild);
        if (runsShell) again(word.text);
        else if (name !== "git" && takesCode(at) && !finder) code(word.text);
      });

      if (name === "find") found(one, args, flags);
      else if (name === "git") {
        const rest = args.slice(from + 1);
        const given = flags.slice(from + 1);
        const split = given.indexOf("--");
        if (sub === "rm" && given.some((flag) => /^-[^-]*r/.test(flag))) gone(rest);
        else if (sub === "mv") gone(rest, true);
        else if (sub === "clean" && given.some((flag) => /^-[^-]*x/i.test(flag))) gone(rest.some((word) => !/^-/.test(word.bash)) ? rest : [dot]);
        else if (sub === "restore" && !(given.some((flag) => /^(-S|--staged)$/.test(flag)) && !given.some((flag) => /^(-W|--worktree)$/.test(flag)))) gone(rest);
        else if (sub === "checkout") gone(split >= 0 ? rest.slice(split + 1) : rest.filter((word) => /^\.|\/$/.test(word.bash)));
      } else if (name === "rsync") {
        if (flags.some((flag) => flag.startsWith("--delete"))) gone(args.slice(-1));
      } else if (/^(npx|bunx)$/.test(name) && all.includes("rimraf")) gone(args.slice(all.indexOf("rimraf") - start));
      else if ((Object.hasOwn(REMOVERS, name) || all.includes("xargs")) && emptied(one, true)) gone(args, /^(mv|move|move-item)$/.test(name));
    };
    /** Whether a command takes away what it names. A folder with files in it needs a flag for that. */
    const emptied = (one: Command, folders = false) => {
      const at = commands.indexOf(one);
      return [...new Set(kinds[at])].some((kind) => Object.hasOwn(REMOVERS, kind) && (!folders || !REMOVERS[kind] || one.words.some((word) => REMOVERS[kind]?.test(word.bash))));
    };
    const gone = (words: Word[], moved = false) => {
      const list = words.filter((word) => !/^(-|\/[a-z]$)/i.test(word.bash));
      // The last name is where the others go, unless a flag says that.
      const last = moved && list.length > 1 && !words.some((word) => /^(-[a-z]*t|--target)/.test(word.bash));
      for (const word of last ? list.slice(0, -1) : list) {
        const forms = [word.bash, ...(isWild(word.windows) ? [] : [word.windows]), ...(word.also ?? [])];
        for (const form of forms) for (const one of spread(word, form)) consider(one, true, true, removed);
      }
    };
    /** What "find" gives to a program or takes away: files of these names below its folders, or all that is in them. */
    const found = (one: Command, args: Word[], flags: string[]) => {
      const tests = flags.findIndex((flag) => /^[-(!]/.test(flag));
      let roots = tests === 0 ? ["."] : flags.slice(0, tests < 0 ? undefined : tests);
      if (roots.length === 0) roots = ["."];
      const given = (kind: RegExp) => args.filter((_, at) => kind.test(flags[at - 1] ?? "") && !/^(!|-not)$/.test(flags[at - 2] ?? ""));
      const named = given(/^-i?name$/);
      const paths = given(/^-i?(path|wholename)$/);
      const choices: Word[][] = [[]];
      args.forEach((word) => (/^(-o|-or|,)$/.test(word.bash) ? choices.push([]) : choices[choices.length - 1].push(word)));
      const negated = flags.some((flag, at) => /^(!|-not)$/.test(flag) && flags[at + 1] === "(");
      // Each choice of an "or" has to say a name, or files of any name count.
      const byName = !negated && choices.every((choice) => choice.some((word) => named.includes(word))) && !named.some((word) => /^\**$/.test(word.text) || word.bash.includes(UNKNOWN));
      const next = later(one).rest.find((next) => has(next, SHELLS, NAMED) && !passes(next));
      const removes =
        flags.includes("-delete") ||
        flags.some((flag, at) => FIND_RUNS.test(flag) && Object.hasOwn(REMOVERS, programName(args[at + 1]?.windows ?? ""))) ||
        (!!next && next.words.some((word) => programName(word.windows) === "xargs") && emptied(next));
      const folder = choices.length === 1 && !negated && paths.length === 1 ? /^([^*?[]*[^*?[/.][^*?[]*)\//.exec(paths[0].text)?.[1] : undefined;
      const opens = (name: string) => !!name && name !== "wc" && ![FINDERS, LISTERS, TASKERS, TALKERS].some((list) => list.has(name));
      // Searching and counting what it finds is like a search of the folder, which never names a file.
      const into = next && kinds[commands.indexOf(next)].some((kind) => kind === "xargs" || kind === "read" || SHELLS.has(kind)) ? programs[commands.indexOf(next)][1] : "";
      const shows = opens(into) || one.inside || flags.some((flag, at) => FIND_RUNS.test(flag) && opens(programName(args[at + 1]?.windows ?? "")));
      if (byName) {
        if (!removes && !shows) return;
        // Its wildcards take in names that start with a dot.
        const forms = named.map((word) => word.text).flatMap((text) => (isWild(text[0]) ? [text, `.${text}`, text.replace(/^\*+/, "")] : [text]));
        for (const root of roots) {
          for (const form of forms) {
            consider(`${root}/**/${form}`, true, true, names, true);
            if (removes) consider(`${root}/**/${form}`, true, true, removed, true);
          }
        }
      } else if (shows && !removes) {
        // In a "-path" a "*" takes in folders too.
        for (const { text } of paths) consider(text.replace(/^\*+\//, "**/").replace(/\/\*+$/, "/**/*"), true, true, names, true);
      } else if (removes && !(choices.length === 1 && flags.includes("-empty") && flags[flags.indexOf("-type") + 1] === "d")) {
        for (const root of folder ? [folder] : roots) consider(root, true, true, removed);
      }
    };

    const home = depth === 1 ? place : undefined;
    if (depth > 1) place = undefined;
    let sure = home;
    let known = 1;
    commands.forEach((one, index) => {
      const [start, name] = programs[index];
      const args = one.words.slice(start + 1);
      const flagged = !FINDERS.has(name) && args.some((word) => FOLDER_FLAG.test(word.bash) || JOINED_FOLDER.test(word.bash));
      place = one.inside || flagged ? undefined : sure;
      look(one, index);
      if (one.inside || !sure) return;
      if (FOLDER_PROGRAMS.has(name)) {
        const to = args.find((word) => !/^(-[A-Za-z-]+|\/d)$/i.test(word.bash));
        const plain = to && to.bash === to.windows && !to.braces && !/[$%*?[]|^[-+]/.test(to.bash) && !to.bash.includes(UNKNOWN);
        sure = plain && start === 0 && known++ < MOST_FOLDERS ? sure.map((from) => inFolder(from, to.bash)) : undefined;
      }
      if (!one.then || start > 0 || /^(popd|eval|iex|invoke-expression|source|\.|)$/.test(name)) sure = undefined;
    });
    place = undefined;
  };
  visit(commandsIn(text, false, 0, values), 1);

  let unknown = elsewhere;
  let here = last;
  const folders = new Set([folder, last].filter((one): one is string => !!one));
  for (const to of moves) {
    if (!here || !folder || to.includes(UNKNOWN) || /[$%*?[]|^-$/.test(to) || folders.size > MOST_FOLDERS) unknown = true;
    else {
      here = inFolder(here, to);
      folders.add(here).add(inFolder(folder, to));
    }
  }
  const every = unknown ? [...folders, "**"] : [...folders];
  const full = (list: Names) => [...new Set([...list].flatMap(([from, some]) => [...some].flatMap((name) => placed(name, from ?? every)).flatMap((path) => outsideSandbox(path, folder))))];
  return { named: full(names), removed: full(removed) };
}

/** Where the program of a command stands and its name, past settings such as "A=b" and words such as "sudo". */
export function programIn(words: string[], windows = words): [number, string] {
  let at = 0;
  let started = false;
  for (; at < words.length; at += 1) {
    const name = programName(windows[at]) || words[at];
    if (KEYWORDS.has(words[at]) || SETTING.test(words[at]) || (started && /^(-.*|\d+[smhd]?)$/.test(words[at]))) continue;
    if (!STARTERS.has(name) || (name === "command" && /^-[vV]$/.test(words[at + 1] ?? ""))) return [at, name];
    started = true;
  }
  return [at, ""];
}

/** Whether a command takes the words after its program as text, names or patterns and runs none of them. */
export function runsNoWord(program: string, words: string[]): boolean {
  if (TALKERS.has(program) || FINDERS.has(program) || PLAIN_PROGRAMS.has(program) || program === "gh") return true;
  if (program === "git") return !words.some((word) => /^(-c|rebase|bisect|submodule|filter-branch|config)$/.test(word));
  return /^(npm|pnpm|yarn)$/.test(program) && /^(run|run-script|test|start|install|i|ci|add)$/.test(words[1] ?? "");
}

/** Whether a command gives what it is sent to a shell or another program. */
export const runsText = (program: string, words: string[]) => SHELLS.has(program) || words.some((word) => programName(word) === "xargs");

/** A path as its parts, with what a rule and a command may write differently made the same. */
const partsOf = (path: string) => path.normalize("NFC").replace(/\\/g, "/").replace(/(.)\/+$/, "$1").toLowerCase().split("/");

/** Whether a word of a command could stand for a name in a rule. Bash leaves out names that start with a dot. */
function standsFor(word: string, name: string, windows: boolean): boolean {
  if (!windows && name.startsWith(".") && isWild(word[0] ?? "")) return false;
  return isWild(name) ? meets(word, name) : fits(word, name);
}

const onWindows = (rule: string) => /^([a-z]:|\/\/)/.test(rule);

/** The parts of a path as Windows writes it: "/c/app" of Git Bash, "/mnt/c/app" of WSL and "\\\\?\\C:\\app" are "c:/app". */
function withDrive(parts: string[]): string[] {
  if (parts[0] !== "") return parts;
  const drive = parts.slice(0, 4).findIndex((part) => /^[a-z]:$/.test(part));
  if (drive > 0) return parts.slice(drive);
  const at = parts[1] === "mnt" || parts[1] === "cygdrive" ? 2 : 1;
  return /^[a-z]$/.test(parts[at] ?? "") ? [`${parts[at]}:`, ...parts.slice(at + 1)] : parts;
}

/** The parts of a path on a share as "/server/share", also from its long form "\\\\?\\UNC\\server\\share". */
const withShare = (parts: string[]) => (parts[2] === "unc" && Array.from(parts[1]).length === 1 ? ["", ...parts.slice(3)] : parts);

/** A path without the first of two slashes, which a share has and a path in a command may have lost. */
const oneSlash = (path: string) => (path.startsWith("//") ? path.slice(1) : path);

/** The parts of a path a command names, written the way the rule's path is. */
function partsLike(ruled: string, named: string): string[] {
  const parts = partsOf(oneSlash(named));
  if (ruled.startsWith("//")) return withShare(parts);
  return onWindows(ruled) ? withDrive(parts) : parts;
}

/** Whether a path a command names is the rule's path or lies in it. A wildcard counts when it could stand for it. */
export function namesPath(rule: string, named: string): boolean {
  const ruled = normalisePath(rule);
  return !!ruled && takesIn(oneSlash(ruled).split("/"), partsLike(ruled, named), (word, name) => standsFor(word, name, onWindows(ruled)));
}

/** Whether a folder a command takes away holds the rule's path. A "**" in a rule could be in any folder, so only what
 * comes before it counts. */
export function holdsPath(rule: string, folder: string): boolean {
  const whole = normalisePath(rule);
  if (!whole) return false;
  const parts = oneSlash(whole).split("/");
  const ruled = parts.includes("**") ? parts.slice(0, parts.indexOf("**")) : parts;
  const asked = partsLike(whole, folder === "/" ? "" : folder);
  const same = (words: string[], start: number) => words.every((word, at) => standsFor(word, ruled[start + at], onWindows(whole)));
  const from = (start: number, words: string[]) => words.length > 0 && words.length <= ruled.length - start && same(words, start);
  if (from(0, asked)) return true;
  const last = asked.lastIndexOf("**");
  if (last < 0) return false;
  const top = asked.slice(0, last);
  const names = asked.slice(last + 1);
  const known = top.length > 0 && !top.includes("**");
  if (known && (top.length > ruled.length || !same(top, 0))) return false;
  // Files taken away by a pattern can lie in a blocked folder, and a rule without a dot in its name is read as one.
  if (known && names.some(isWild) && (/[\\/]\**$/.test(rule.trim()) || !parts[parts.length - 1].includes("."))) return true;
  return ruled.some((_, start) => start >= Math.max(1, known ? top.length : 1) && from(start, names));
}

/** The line without the text it only writes to a file or a message, where no program in it could run that text. */
export function withoutKeptText(command: string): string {
  const text = joinLines(command);
  if (!text.includes("<<")) return text;
  const commands = commandsIn(text, false, 0);
  const keeps = commands.every((one) => {
    const words = one.words.map((word) => word.bash);
    const [start, name] = programIn(words, one.words.map((word) => word.windows));
    return !name || (KEEPERS.has(name) && (name !== "git" || runsNoWord(name, words.slice(start))));
  });
  if (!keeps) return text;
  return commands
    .flatMap((one) => one.bodies)
    .filter((body) => body.from >= 0 && !(body.filled && /\$\(|`/.test(body.text)))
    .sort((a, b) => b.from - a.from)
    .reduce((left, body) => left.slice(0, body.from) + left.slice(body.from + body.text.length), text);
}

/** Flags of "git log", "git diff" and "git show" that leave out what the files hold, and ones that change nothing. */
const GIT_LISTS = /^--(stat|shortstat|numstat|name-only|name-status|quiet)$/;
const GIT_PLAIN = /^(-\d+|-n|--(oneline|graph|all|decorate|cached|staged|no-merges|merges|first-parent|reverse|no-pager|abbrev-commit|follow)|--(max-count|since|until|after|before|author|grep|pretty|format|date)=.*)$/;

/** Whether a command searches whole folders with a program that is asked about anyway, so only Smart mode needs to know. */
export function searchesFolders(command: string): boolean {
  return /(?:^|[\s;&|(/])(?:(?:ag|ack|rgrep)\b|[a-z]*grep\b[\s\S]*\s-(?:[a-z\d]*r|d\s*rec|-(?:rec|der|di[a-z]*[=\s]\s*rec))|git\b[\s\S]*\sgrep\b)/i.test(joinLines(command).replace(/["'\\^`]/g, ""));
}

/** Whether a command prints files its words do not name, as a search or a comparison does. */
export function readsUnnamed(command: string): boolean {
  const bare = joinLines(command).replace(/["'\\^`]/g, "");
  if (!/\brg\b|\bgit\b[\s\S]*\b(diff\b|show\b(?!-current|-ref|-branch)|log\b|blame\b|status\b[\s\S]*\s-(-v|[a-z]*v))/i.test(bare)) return false;
  const flags = bare.split(/\s+/).filter((word) => word.startsWith("-"));
  const lists = flags.some((flag) => GIT_LISTS.test(flag)) || !/\b(diff|show)\b/i.test(bare);
  const plain = flags.every((flag) => GIT_LISTS.test(flag) || GIT_PLAIN.test(flag));
  return !(lists && plain && bare.split(/\bgit\b/i).length === 2 && !/\b(rg|blame|status)\b/i.test(bare));
}
