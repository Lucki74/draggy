import type { PermissionMode, PermissionRule } from "../types";
import type { Concern } from "./smart";
import { holdsPath, inFolder, namesPath, pathCovers, readsUnnamed } from "./commandPaths";
import { allowedCommands, allows, denies, editsItsLine } from "./permissionRules";
import {
  commandCovered,
  commandGrantTargets,
  commandPrefix,
  commandSegments,
  dialectFor,
  outdatedCommandGrant,
  type ShellDialect,
} from "./commandRules";

/** Whether a tool call may run. One pure function for built-in and MCP tools, with flags mirroring
 * MCP's own annotations, so there is one answer everywhere. */
export interface ToolAnnotations {
  /** Reads or searches. Changes nothing, anywhere. */
  readOnly?: boolean;
  /** Can lose work: deletes, overwrites, moves. */
  destructive?: boolean;
  /** Running it twice is the same as running it once. */
  idempotent?: boolean;
  /** Reaches the network, or drives a browser at a real site. */
  openWorld?: boolean;
  /** Its effects stay inside Draggy's own storage: the output folder, the scratch directory, the
   * embedded browser. Nothing of the user's is at stake. */
  sandboxed?: boolean;
  /** Runs a command on the user's computer, which can do anything the user can. Asked about in
   * every mode but auto, unless each command in it was allowed before. */
  executes?: boolean;
  /** Runs outside the sandbox. Never allowed without a question, whatever the mode but YOLO. */
  outsideSandbox?: boolean;

  /** The hints below come from an outside MCP server. A server can claim anything, so its
   * read-only claim never skips a question on its own. */
  serverHints?: boolean;

  /** Explicit hints matching MCP and directory requirements. */
  readOnlyHint?: boolean;
  destructiveHint?: boolean;
  idempotentHint?: boolean;
  openWorldHint?: boolean;
}

type HintName = "readOnlyHint" | "destructiveHint" | "idempotentHint" | "openWorldHint";

/** A tool's flags with the MCP-named hints filled in to match. A flag left out reads as false. */
export function toolFlags(flags: Omit<ToolAnnotations, HintName>): ToolAnnotations {
  const { readOnly = false, destructive = false, idempotent = false, openWorld = false, ...scope } = flags;
  return {
    ...scope,
    readOnly,
    readOnlyHint: readOnly,
    destructive,
    destructiveHint: destructive,
    idempotent,
    idempotentHint: idempotent,
    openWorld,
    openWorldHint: openWorld,
  };
}

/** Something the user has already agreed to.A grant with no target covers every call of that tool;
 * one with a target covers that path or address and anything under it. */
export interface Grant {
  tool: string;
  target?: string;
}

export type Decision = "allow" | "ask" | "deny";

export interface Verdict {
  decision: Decision;
  /** Why. Shown to the user, and handed to the model when it is a refusal. */
  reason: string;
  /** What smart approvals found in a command it asks about, for the approval card. */
  concern?: Concern;
  /** An ask that smart approvals may settle with the risk model (smart.ts `smartVerdict`). */
  rateable?: boolean;
}

export interface PermissionQuery {
  mode: PermissionMode;
  tool: string;
  annotations?: ToolAnnotations;
  /** The path, file or address the call is about, when it has one. */
  target?: string | null;
  grants?: Grant[];
  /** The allow and deny rules from the Permissions page that hold in this project. */
  rules?: PermissionRule[];
  /** Every path the call names, each checked against "Never allow" path rules. */
  paths?: string[];
  /** Every path the words of a command could name, from "pathsInCommand", checked against the same rules. */
  named?: string[];
  /** The folders a command takes away with everything in them, from the same reading. */
  removed?: string[];
  /** The disk gave no answer in time about those. */
  unanswered?: boolean;
  /** The shell a command runs in; a missing one reads as the strictest grammar. */
  shell?: string | null;
  /** A command that runs on this computer only because the sandbox is not ready, outside YOLO. */
  hostFallback?: boolean;
  /** Smart approvals is on: a sandboxed command the rules would ask about is marked for the risk model. */
  smartApprovals?: boolean;
}

const PLAN_REFUSAL =
  "This conversation is in plan mode, which cannot change anything or run commands. Describe what you would do instead, and the user will decide.";

/** Compares paths and addresses the way the file system does on this platform. */
function sameOrInside(grantTarget: string, target: string): boolean {
  const normalise = (value: string) =>
    value
      .replace(/[\\/]+$/, "")
      .replace(/\\/g, "/")
      .toLowerCase();

  const granted = normalise(grantTarget);
  const asked = normalise(target);

  if (!granted) return true;
  if (granted === asked) return true;

  return asked.startsWith(`${granted}/`);
}

export function grantCovers(
  grant: Grant,
  tool: string,
  target?: string | null,
): boolean {
  if (grant.tool !== tool) return false;
  if (!grant.target) return true;
  if (!target) return false;

  return sameOrInside(grant.target, target);
}

/** True when a command prefix such as "npm run" takes in a longer one such as "npm run build". Paths never match. */
function prefixCovers(grant: Grant, existing: Grant): boolean {
  if (
    grant.tool !== existing.tool ||
    !grant.target ||
    !existing.target ||
    /[\\/]/.test(grant.target)
  )
    return false;
  const granted = grant.target.toLowerCase();
  const kept = existing.target.toLowerCase();
  return kept === granted || kept.startsWith(`${granted} `);
}

/** Adds a grant, dropping any it makes redundant. */
export function addGrant<T extends Grant>(grants: T[], grant: T): T[] {
  const kept = grants.filter(
    (existing) =>
      !grantCovers(grant, existing.tool, existing.target) &&
      !prefixCovers(grant, existing),
  );
  return [...kept, grant];
}

/** Saved commands cut to the prefix "always allow" keeps now, so an old "npm run build" covers every script.
 * A grant cut shorter than the rules now allow, such as "time npm", is dropped and asked again. */
export function widenCommandGrants<T extends Grant>(grants: T[]): T[] {
  return grants
    .filter((grant) => !(grant.tool === "run_command" && grant.target && outdatedCommandGrant(grant.target)))
    .reduce<T[]>(
    (all, grant) =>
      addGrant(
        all,
        grant.tool === "run_command" && grant.target
          ? { ...grant, target: commandPrefix(grant.target) }
          : grant,
      ),
    [],
  );
}

/** Commands that only read. The sandbox mount does the real enforcing; this list only decides when
 * the question can be skipped. */
const READ_ONLY_COMMANDS = new Set([
  "dir",
  "type",
  "ls",
  "cat",
  "head",
  "tail",
  "pwd",
  "echo",
  "wc",
  "find",
  "grep",
  "rg",
  "tree",
  "where",
  "which",
  "whoami",
  "hostname",
  "get-childitem",
  "get-content",
  "select-string",
  "get-location",
  "findstr",
  "sort",
  "uniq",
  "stat",
  "file",
  "du",
  "more",
  "cd",
  "set-location",
]);
const READ_ONLY_GIT = new Set([
  "status",
  "log",
  "diff",
  "show",
  "branch",
  "blame",
  "ls-files",
  "rev-parse",
  "remote",
  "describe",
]);

const BRANCH_LIST_FLAGS = new Set([
  "-a",
  "-r",
  "-v",
  "-vv",
  "-l",
  "--all",
  "--remotes",
  "--list",
  "--verbose",
  "--show-current",
]);

/** `git branch` and `git remote` list things when bare, and change things with arguments. */
function gitArgsReadOnly(sub: string, rest: string[]): boolean {
  // --output writes a file; --ext-diff and --textconv run a program the repository's config names. Git takes them cut short.
  if (rest.some((word) => /^--(ou(t|=|$)|ext|textc)/.test(word))) return false;
  // Two folders compared outside the project show every file in them, hidden ones too.
  if (sub === "diff" && rest.some((word) => /^(--no-i|[\\/~]|[A-Za-z]:)|(^|[\\/])\.\.([\\/]|$)/.test(word))) return false;
  // Outside a repository two plain words are two files or folders to compare, unless the first is clearly a commit.
  // Two names with an ending are files, and what they are called is checked with every other word.
  const names = rest.filter((word) => !word.startsWith("-"));
  const branch = names.length === 2 && names.some((word) => /^(main|master|develop)$/.test(word)) && !names.some((word) => /^\.|\/$/.test(word));
  const commit = /^(HEAD|@|v?\d+(\.\d+)+|(origin|upstream)\/.+|[0-9a-f]{7,40})([~^@].*)?$|^stash@\{\d+\}$|[~^]\d*$|\.\./;
  if (sub === "diff" && names.length > 1 && !commit.test(names[0]) && !branch && !names.every((word) => /[\w-]\.\w+$/.test(word))) return false;
  if (sub === "branch")
    return rest.every((word) => BRANCH_LIST_FLAGS.has(word.toLowerCase()));
  if (sub === "remote") {
    const action = rest.find((word) => !word.startsWith("-"));
    if (!action) return rest.every((word) => /^(-v|--verbose)$/.test(word));
    return action === "show" || action === "get-url";
  }
  return true;
}

/** Names the file tools refuse (fs_guard.rs): credentials and key folders. A command that names one asks first. */
const SECRET_FOLDER = /^(\.ssh|\.aws|\.gnupg|\.gpg|\.docker|\.kube|\.password-store|keychains|credentials\.d)$/i;
const SECRET_FILE =
  /^(\.env(\..*)?|id_(rsa|dsa|ecdsa|ed25519).*|.*\.(pem|pfx|p12|key|keystore)|\.netrc|\.npmrc|\.pypirc|credentials|\.git-credentials)$/i;
/** Commands that print what a file holds, where a wildcard could pick up a credential file. */
const CONTENT_READERS = new Set(["cat", "type", "head", "tail", "more", "get-content"]);
/** Commands that take patterns or search files, where only some wildcards could pick up a credential file. */
const PATTERN_READERS = new Set(["grep", "rg", "findstr", "select-string", "sort", "uniq", "git", "cd", "set-location"]);
/** Commands no expanded variable can make write a file or print one. */
const NAME_READERS = new Set(["echo", "pwd", "ls", "dir", "cd", "set-location", "get-location", "get-childitem", "which", "where", "whoami", "hostname"]);
/** Git options before the subcommand that leave the repository and its programs as they are. */
const PLAIN_GIT_OPTIONS = new Set(["--no-pager", "-P", "--no-optional-locks"]);

/** A disk that ignores case also reads these letters as the plain ones. */
const LOOKALIKES: [RegExp, string][] = [[/\u017F/g, "s"], [/\u212A/g, "k"], [/[\u00DF\u1E9E]/g, "ss"], [/[\uFB05\uFB06]/g, "st"]];
/** Longer than any flag with a file name joined to it. */
const LONGEST_FLAG = 300;

export function namesSecret(word: string): boolean {
  const path = LOOKALIKES.reduce((text, [letter, plain]) => text.replace(letter, plain), word.replace(/^['"]|['"]$/g, ""));
  const secret = (text: string) => text.split(/[\\/:,=]/).some((part) => SECRET_FOLDER.test(part) || SECRET_FILE.test(part));
  if (secret(path)) return true;
  // A short flag can have the file name joined to it, as in "-f.env".
  if (!/^-[^-]/.test(path)) return false;
  return path.length > LONGEST_FLAG || Array.from(path).some((_, at) => at > 1 && secret(path.slice(at)));
}

/** A search that walks into hidden or ignored files can read a credential file without naming it. */
function searchesHidden(head: string, args: string[]): boolean {
  if (head === "grep") return args.some((w) => /^(-[^-]*[rR]|--(rec|deref|direc)|recurse$)/.test(w));
  if (head === "rg") return args.some((w) => /^(--hidden|--no-ignore|--unrestricted|-(?![tTgefr])[A-Za-z0-9]*[u.])/.test(w));
  if (head === "findstr") return args.some((w) => /^[/-][a-z]*s[a-z]*$/i.test(w));
  return false;
}

/** Whether a wildcard could stand for a credential file: "*.ts" cannot, while ".e*", "*" and "*.pem" can. */
function globsSecret(word: string): boolean {
  const parts = word.replace(/^!/, "").split(/[\\/]/);
  return parts.some((part, at) => {
    // "[id]" alone stands for one letter.
    if (!/[*?[]/.test(part) || /^\[{1,2}[\w.-]+\]{1,2}$/.test(part)) return false;
    if (at < parts.length - 1) return /^\.|\[/.test(part);
    const kinds = /^[\w*?-][\w.*?-]*\.(\w+|\{\w+(?:,\w+)*\})$/.exec(part)?.[1];
    return !kinds || kinds.replace(/[{}]/g, "").split(",").some((kind) => /^(pem|pfx|p12|key|keystore|env|local)$/i.test(kind));
  });
}

/** The command with the parts its shell takes as plain text removed: what is left can still expand. */
function expandable(segment: string, dialect: ShellDialect): string {
  if (dialect === "cmd") return segment.replace(/"[^"]*"/g, '""').replace(/\$/g, "");
  if (dialect === "pwsh") return segment.replace(/"[^"]*"|'[^']*'/g, (text) => (text.startsWith("'") ? "''" : text.replace(/[*?[]/g, "")));
  return segment.replace(/\\.|"(?:\\.|[^"\\])*"|'[^']*'/g, (text) => (text.startsWith('"') ? text.replace(/\\.|[*?[]/g, "") : ""));
}

/** Whether a wildcard or a variable could make a reading command open a credential file, write or run something. */
function expandsToMore(segment: string, head: string, args: string[], dialect: ShellDialect): boolean {
  const live = dialect === "any" ? (["bash", "pwsh", "cmd"] as const).map((one) => expandable(segment, one)) : [expandable(segment, dialect)];
  if (!NAME_READERS.has(head) && live.some((text) => /\$[\w@*#?!{$-]/.test(text))) return true;
  if (CONTENT_READERS.has(head)) return args.some(globsSecret);
  if (!PATTERN_READERS.has(head)) return false;
  // PowerShell's own search expands a quoted wildcard too.
  if (head === "select-string") return args.some(globsSecret);
  // ripgrep reads a hidden file its --glob matches.
  if (head === "rg" && args.some((w, at) => /^(-[^-]*g|--i?glob)$/.test(args[at - 1] ?? "") && globsSecret(w))) return true;
  if (head === "rg" && args.some((w) => globsSecret(/^(?:-[^-]*?g|--i?glob=)(.+)$/.exec(w)?.[1] ?? ""))) return true;
  return live.some((text) => text.split(/\s+/).slice(1).some(globsSecret));
}

/** Flags and arguments that make a reading command write a file or run a program. GNU takes a long flag cut short. */
function writesOrRuns(head: string, args: string[]): boolean {
  // --files0-from prints every file another file names.
  if (head === "sort") return args.some((w) => /^(-[^-]*o|--o|--co|--fi|\/o(u|ut|utp|utpu|utput)?$)/i.test(w));
  if (head === "tree") return args.some((w) => /^(-[^-]*[oR]|--output)/.test(w));
  if (head === "uniq") {
    // The second name is where uniq writes. After "--" every word is a name; before it a number can belong to its flag.
    const end = args.indexOf("--");
    const counts = (w: string, at: number) => /^\d+$/.test(w) && /^-[fsw]$/.test(args[at - 1] ?? "");
    return args.filter((w, at) => (end >= 0 && at > end) || (at !== end && !/^(-.|\+\d+$)/.test(w) && !counts(w, at))).length > 1;
  }
  if (head === "file") return args.some((w) => /^(-[^-]*C|--c)/.test(w));
  if (head === "rg") return args.some((w) => /^--(pre|hostname-bin)(=|$)/.test(w));
  return false;
}

function readOnlyWords(words: string[]): boolean {
  const head = (words[0] ?? "").toLowerCase();
  const args = words.slice(1);
  if (args.some(namesSecret)) return false;
  if (searchesHidden(head, args)) return false;
  if (head === "git") {
    const at = args.findIndex((word) => !PLAIN_GIT_OPTIONS.has(word));
    const sub = at >= 0 ? args[at].toLowerCase() : "";
    return READ_ONLY_GIT.has(sub) && gitArgsReadOnly(sub, args.slice(at + 1));
  }
  if (
    head === "find" &&
    words.some((w) =>
      /^-(delete|exec|execdir|ok|okdir|fprint|fprint0|fprintf|fls)$/i.test(w),
    )
  )
    return false;
  if (writesOrRuns(head, args)) return false;
  return READ_ONLY_COMMANDS.has(head);
}

/** Read as written, and as the program gets it once the shell has taken the quotes and escapes away. */
function readOnlySegment(segment: string, dialect: ShellDialect): boolean {
  const words = segment.trim().split(/\s+/);
  const plain = words.map((word) => word.replace(/["'\\^`]/g, ""));
  if (!readOnlyWords(words) || !readOnlyWords(plain)) return false;
  return !expandsToMore(segment, plain[0].toLowerCase(), plain.slice(1), dialect);
}

/** True when every command in the line is on the read-only list. Opaque lines are not. */
export function commandReadOnly(
  command: string | null | undefined,
  shell: string | null = null,
): boolean {
  const dialect = dialectFor(shell);
  const segments = commandSegments(command, dialect);
  if (!segments || segments.length === 0) return false;
  // Another folder can hold a repository whose settings name a program for git to run.
  const runs = (names: RegExp) => segments.some((segment) => names.test(segment.replace(/["'\\^`]/g, "")));
  if (runs(/^(cd|set-location)\b/i) && runs(/^git\b/i)) return false;
  return segments.every((segment) => readOnlySegment(segment, dialect));
}

export function decide(query: PermissionQuery): Verdict {
  const {
    mode,
    tool,
    annotations = {},
    target = null,
    grants = [],
    rules = [],
    paths = [],
    named = [],
    removed = [],
    unanswered = false,
    shell = null,
    hostFallback = false,
    smartApprovals = false,
  } = query;
  const isReadOnly = annotations.readOnlyHint ?? annotations.readOnly;
  const isDestructive = annotations.destructiveHint ?? annotations.destructive;

  // A "Never allow" rule wins over every mode and every earlier "Always".
  const call = { tool, annotations, target, shell, paths };
  const denied = rules.filter((rule) => rule.effect === "deny");
  const deniedPath = (rule: PermissionRule) =>
    rule.kind === "path" && (paths.some((path) => pathCovers(rule.value, path)) || named.some((path) => namesPath(rule.value, path)));
  if (unanswered) {
    return { decision: "deny", reason: "Draggy could not check in time whether this reaches a file the user has blocked, so it was not run. Name a smaller folder." };
  }
  if (denied.some((rule) => denies(rule, call) || deniedPath(rule))) {
    return { decision: "deny", reason: "The user has blocked this in the Permissions settings. Do not try it another way." };
  }
  if (tool === "task_input" && denied.some((rule) => rule.kind === "command") && editsItsLine(target ?? "")) {
    return {
      decision: "deny",
      reason: "The commands blocked in the Permissions settings cannot be checked in text with control characters. Type the command as plain text.",
    };
  }
  // Staging, comparing or deleting a folder takes everything in it, so a folder that holds a blocked path is refused too.
  const held = (annotations.executes || tool === "git_diff") && denied.find((rule) => rule.kind === "path" && (paths.some((path) => pathCovers(path, rule.value) || holdsPath(rule.value, path)) || removed.some((path) => holdsPath(rule.value, path) || namesPath(rule.value, path))));
  if (held) {
    return {
      decision: "deny",
      reason: `A folder this names holds ${held.value}, which the user has blocked in the Permissions settings. Name the other files one by one instead.`,
    };
  }

  // Reading is allowed everywhere, plan mode included: looking at the project
  // is exactly what plan mode is for.
  if (isReadOnly && !annotations.serverHints) {
    return { decision: "allow", reason: "This tool only reads." };
  }

  if (mode === "plan") {
    if (tool === "run_subagent") return { decision: "allow", reason: "In plan mode a subagent gets read-only tools." };
    return isReadOnly
      ? {
          decision: "ask",
          reason:
            "The server says this tool only reads, so the user confirms it first.",
        }
      : { decision: "deny", reason: PLAN_REFUSAL };
  }

  // Neither an earlier Always nor an allow rule covers it: the user agrees to each command that leaves for the host.
  if (hostFallback) {
    return { decision: "ask", reason: "This runs a command on the user's computer, so the user is asked for this one command." };
  }

  if (rules.some((rule) => rule.effect === "allow" && allows(rule, call))) {
    return { decision: "allow", reason: "The user allows this in the Permissions settings." };
  }

  if (mode === "auto") {
    return {
      decision: "allow",
      reason: "This workspace runs tools without asking.",
    };
  }

  // A command can do anything, so accepting edits does not cover it; only an earlier "always"
  // for every command in the line does.
  if (annotations.executes) {
    if (!annotations.outsideSandbox) {
      if (mode === "turbo") {
        return {
          decision: "allow",
          reason: "Turbo runs commands inside the project sandbox.",
        };
      }
      // A search can print a blocked file without naming it.
      const mayShowBlocked = denied.some((rule) => rule.kind === "path") && readsUnnamed(target ?? "");
      if (!mayShowBlocked && commandReadOnly(target, shell)) {
        return {
          decision: "allow",
          reason: "This command only reads, inside the sandbox.",
        };
      }
    }
    const allowed = grants
      .filter((grant) => grant.tool === tool && grant.target)
      .map((grant) => commandPrefix(grant.target as string))
      .concat(allowedCommands(rules));

    if (commandCovered(allowed, target, dialectFor(shell))) {
      return {
        decision: "allow",
        reason: "The user has already allowed this command.",
      };
    }

    return {
      decision: "ask",
      reason:
        "This runs a command on the user's computer, so the user is asked first.",
      ...(smartApprovals && !annotations.outsideSandbox && (mode === "ask" || mode === "acceptEdits")
        ? { rateable: true }
        : {}),
    };
  }

  // Writing a file Draggy made, running code in the scratch directory, driving
  // the embedded browser: nothing here is the user's to lose.
  if (annotations.sandboxed && !isDestructive) {
    return {
      decision: "allow",
      reason: "This stays inside Draggy's own storage.",
    };
  }

  // Posting on the user's behalf outside the computer (a pull request, a comment) is asked every time.
  if (!annotations.outsideSandbox && grants.some((grant) => grantCovers(grant, tool, target))) {
    return { decision: "allow", reason: "The user has already allowed this." };
  }

  if (mode === "turbo" && !annotations.outsideSandbox) {
    return {
      decision: "allow",
      reason: "Turbo has no limits inside the project folder.",
    };
  }

  if (mode === "acceptEdits" && !isDestructive) {
    return {
      decision: "allow",
      reason: "Edits are accepted in this workspace.",
    };
  }

  return {
    decision: "ask",
    reason: isDestructive
      ? "This can lose work, so the user is asked first."
      : "This changes something outside Draggy, so the user is asked first.",
  };
}

/** What an approval remembers. A command keeps the start of each command in it, so "always" for
 * "npm test --watch" allows "npm test" again but not anything chained after it. */
export function grantsFor(
  tool: string,
  target: string | null | undefined,
  annotations: ToolAnnotations = {},
  shell: string | null = null,
): Grant[] {
  if (annotations.executes) {
    return commandGrantTargets(target, dialectFor(shell)).map((prefix) => ({
      tool,
      target: prefix,
    }));
  }
  return [{ tool, ...(target ? { target } : {}) }];
}

/** What the user is being asked about: the path, file or address in the call. */
const TARGET_KEYS = [
  "path",
  "filepath",
  "file_path",
  "filename",
  "file",
  "directory",
  "folder",
  "source",
  "url",
  "command",
];

/** The arguments a tool declared. A key the model added on its own is ignored, so it cannot stand in for the target. */
export function declaredArgs(
  args: Record<string, unknown>,
  parameters: Record<string, unknown> | undefined,
): Record<string, unknown> {
  // A schema that declares no top-level properties, as a $ref or allOf one does, has every argument read.
  if (!parameters || Object.keys(parameters).length === 0) return args;
  return Object.fromEntries(Object.entries(args).filter(([key]) => Object.hasOwn(parameters, key)));
}

/** Arguments that name a file or folder. "paths" holds one per line. */
const PATH_KEYS = [
  "path",
  "filepath",
  "file_path",
  "filename",
  "file",
  "directory",
  "folder",
  "source",
  "video",
  "reference_image",
  "paths",
];

/** A list a model wrote as text, which reaches a connected tool as a list. */
function listInText(value: string): unknown[] {
  if (!value.trimStart().startsWith("[")) return [];
  try {
    const list: unknown = JSON.parse(value);
    return Array.isArray(list) ? list : [];
  } catch {
    return [];
  }
}

/** Every path a call names, for "Never allow" path rules; "Always" still remembers only the first. With a folder, a
 * relative path is read from it. One starting with "~" counts both ways: the file tools read it as a folder name. */
export function pathsFromArgs(args: Record<string, unknown>, folder?: string): string[] {
  const named = PATH_KEYS.flatMap((key) => {
    const value = args[key];
    const list = Array.isArray(value) ? value : typeof value === "string" ? pathsInText(value) : [];
    return list.map((path) => String(path).trim()).filter(Boolean);
  });
  return fromFolder(named, folder);
}

/** How a connected tool's argument names paths: by a name of the list above, or by one that only reads like it. */
type PathName = "listed" | "alike" | undefined;

function pathName(key: string): PathName {
  if (PATH_KEYS.includes(key)) return "listed";
  const plain = plainKey(key);
  return PLAIN_PATH_KEYS.has(plain) || endsInPath(plain) ? "alike" : undefined;
}

const plainKey = (key: string) => key.toLowerCase().replace(/[_-]/g, "");
const PLAIN_PATH_KEYS = new Set([...PATH_KEYS.map(plainKey), "files", "filenames", "uri", "uris", "dir"]);

/** Whether the names inside an argument are paths, as in { files: { "src/a.ts": "text" } }. */
function holdsPathNames(key: string): boolean {
  const plain = plainKey(key);
  return plain === "files" || plain === "filenames" || (plain.endsWith("s") && endsInPath(plain));
}

/** An XPath or a JSONPath names a place in a page or in data, never a file. */
const endsInPath = (plain: string) => /paths?$/.test(plain) && !/^(x|json)paths?$/.test(plain);

/** Every path in the arguments a connected tool's server gets, however deep, for path rules. Draggy's own tools take only
 * the paths above, so a file whose text is JSON with a "path" in it is not one. */
export function pathsSent(sent: Record<string, unknown>, folder?: string): string[] {
  const named: string[] = [];
  // A list of what is left to read and no recursion, so no depth hides a path.
  const left: { value: unknown; name: PathName; names?: "all" | "written" }[] = [{ value: sent, name: undefined }];
  for (let next = left.pop(); next; next = left.pop()) {
    const { value, name, names } = next;
    if (typeof value === "string" && name) named.push(...pathsInText(value).flatMap((path) => (typeof path === "string" ? pathsMeant(path.trim(), name) : [])));
    // The objects in a list of files have fields such as "content", so there only a name written as a path is one.
    else if (Array.isArray(value)) for (const item of value) left.push({ value: item, name, names: names && "written" });
    else if (typeof value === "object" && value !== null) {
      for (const [key, item] of Object.entries(value)) {
        if (names === "all" || (names && /[\\/.]/.test(key))) named.push(...pathsMeant(key.trim(), "alike"));
        left.push({ value: item, name: pathName(key), names: holdsPathNames(key) ? "all" : undefined });
      }
    }
  }
  return fromFolder(named.filter(Boolean), folder);
}

/** The paths a text stands for. Under a listed name the text itself always counts, so that no rule reads less of it. */
function pathsMeant(text: string, name: PathName): string[] {
  const asIs = name === "listed" ? [text] : [];
  if (/^file:/i.test(text)) return [...asIs, ...pathsInAddress(text)];
  // One letter before the colon is a Windows drive.
  return /^[a-z][a-z0-9+.-]+:\/\//i.test(text) ? asIs : [text];
}

/** The paths servers read in a file address: the one it stands for, and what is left when only its start is cut off. */
function pathsInAddress(address: string): string[] {
  const cut = address.replace(/^file:(\/\/)?/i, "");
  let meant: string;
  try {
    const { hostname, pathname } = new URL(address);
    meant = (hostname && `//${hostname}`) + decoded(pathname);
  } catch {
    // An address that cannot be read has no path but the one it is written with.
    meant = cut;
  }
  return [...new Set([cut, decoded(cut), meant].map((path) => path.replace(/^\/(?=[a-z]:)/i, "")))];
}

/** Text with its %20 and the like read, as UTF-8. */
const decoded = (text: string) =>
  text.replace(/(?:%[0-9a-f]{2})+/gi, (run) =>
    new TextDecoder("utf-8", { ignoreBOM: true }).decode(Uint8Array.from(run.slice(1).split("%"), (byte) => parseInt(byte, 16))),
  );

const pathsInText = (value: string): unknown[] => [...value.split(/\r?\n/), ...listInText(value)];

function fromFolder(named: string[], folder?: string): string[] {
  if (!folder) return named;
  return named.flatMap((path) => (path.startsWith("~") ? [path, inFolder(folder, `./${path}`)] : [inFolder(folder, path)]));
}

/** The words of an argument that names something. A connected tool may take a list or an object there, which is named
 * by its JSON, so that "Always" never covers more than the call that was shown. */
function named(value: unknown): string {
  if (typeof value === "string") return value.trim();
  return typeof value === "object" && value !== null ? JSON.stringify(value) : "";
}

/** What a call was given besides `target`, one argument a line, so its question shows all of it. */
export function givenBeside(args: Record<string, unknown>, target: string | null): string | undefined {
  const about = target && Object.keys(args).find((key) => named(args[key]) === target);
  const lines = Object.entries(args)
    .filter(([key, value]) => key !== about && value != null && value !== "")
    .map(([key, value]) => `${key}: ${typeof value === "string" ? value : JSON.stringify(value)}`);
  return lines.join("\n") || undefined;
}

/** What the call is about. A command is judged by its command alone, whatever else the call carries. */
export function targetFromArgs(args: Record<string, unknown>, executes = false): string | null {
  // The text the command tools run, whatever type the model sent.
  if (executes) return args.command == null ? null : String(args.command).trim() || null;
  for (const key of TARGET_KEYS) {
    const target = named(args[key]);
    if (target) return target;
  }
  return null;
}

/** The argument a call must have to be about anything, when it is missing: "Always" on such a call would cover every
 * file or address. Null for a complete call and for a tool that is about nothing in particular. */
export function missingTarget(args: Record<string, unknown>, required: string[]): string | null {
  // A command sent as a list is asked about by the text it runs, so only an empty one is missing.
  if (required.includes("command") && !String(args.command ?? "").trim()) return "command";
  const names = required.filter((key) => key !== "command" && TARGET_KEYS.includes(key));
  const given = (key: string) => !!named(args[key]);
  return names.length > 0 && !names.some(given) ? names[0] : null;
}

const MODE_NAMES: Record<PermissionMode, string> = {
  plan: "Plan",
  ask: "Ask",
  acceptEdits: "Accept edits",
  turbo: "Turbo",
  auto: "Auto",
};

/** Told to the model on the first turn after the user switched mode, since earlier replies still speak of the old one. */
export function modeChangeNote(previous: PermissionMode | undefined, current: PermissionMode): string | null {
  if (!previous || previous === current) return null;
  return `[The permission mode changed from ${MODE_NAMES[previous]} to ${MODE_NAMES[current]}. Work by ${MODE_NAMES[current]} mode from now on; what earlier messages say about ${MODE_NAMES[previous]} mode no longer applies.]`;
}

/** What a refusal reads like to the model, in the shape tools answer in. */
export function refusalFor(tool: string, verdict: Verdict): string {
  return `TOOL RESULT (${tool}): Not allowed. ${verdict.reason}`;
}

/** The verdict on a post to a place that may belong to someone else, which no mode, rule or earlier answer covers. */
export const ASKED_EVERY_TIME: Verdict = {
  decision: "ask",
  reason: "This posts to a repository that may belong to someone else, so the user is asked every time.",
};

/** What a call that needs a yes reads like where nobody answers, as in a routine. */
export function nobodyToAsk(tool: string): string {
  return `TOOL RESULT (${tool}): Not allowed. This needs the user's yes, and nobody is here to give it. Carry on without it, and say in your reply what was left out.`;
}

export function deniedByUser(tool: string): string {
  return `TOOL RESULT (${tool}): The user declined this. Do not try it again; ask them what to do instead, or carry on without it.`;
}
