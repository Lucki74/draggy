import type { PermissionMode, PermissionRule } from "../types";
import type { Concern } from "./smart";
import { allowedCommands, allows, denies, inFolder, pathCovers } from "./permissionRules";
import {
  commandCovered,
  commandGrantTargets,
  commandPrefix,
  commandSegments,
  dialectFor,
  outdatedCommandGrant,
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

/** Something the user has already agreed to. A grant with no target covers every call of that tool;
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
  // --output writes a file; --ext-diff and --textconv run a program the repository's config names.
  if (rest.some((word) => /^--(output|ext-diff|textconv)/.test(word))) return false;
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
  /^(\.env(\..*)?|id_(rsa|dsa|ecdsa|ed25519).*|.*\.(pem|pfx|p12|keystore)|\.netrc|\.npmrc|\.pypirc|credentials|\.git-credentials)$/i;
/** Commands that print what a file holds, where a wildcard could pick up a credential file. */
const CONTENT_READERS = new Set(["cat", "type", "head", "tail", "more", "get-content"]);

export function namesSecret(word: string): boolean {
  const path = word.replace(/^['"]|['"]$/g, "").replace(/^-[^=]*=/, "");
  return path.split(/[\\/]/).some((part) => SECRET_FOLDER.test(part) || SECRET_FILE.test(part));
}

/** A search that walks into hidden or ignored files can read a credential file without naming it. */
function searchesHidden(head: string, args: string[]): boolean {
  if (head === "grep") return args.some((w) => /^(-[a-z]*[rR][a-z]*|--recursive|--dereference-recursive|--directories=recurse)$/.test(w));
  if (head === "rg") return args.some((w) => /^(--hidden|--no-ignore.*|-[a-z]*u[a-z]*|--unrestricted)$/.test(w));
  if (head === "findstr") return args.some((w) => /^\/s$/i.test(w));
  return false;
}

function readOnlySegment(segment: string): boolean {
  const words = segment.trim().split(/\s+/);
  const head = (words[0] ?? "").toLowerCase();
  const args = words.slice(1);
  if (args.some(namesSecret)) return false;
  if (CONTENT_READERS.has(head) && args.some((w) => /[*?]/.test(w))) return false;
  if (searchesHidden(head, args)) return false;
  if (head === "git") {
    const at = words.findIndex((word, i) => i > 0 && !word.startsWith("-"));
    const sub = at > 0 ? words[at].toLowerCase() : "";
    if (!READ_ONLY_GIT.has(sub)) return false;
    return gitArgsReadOnly(sub, words.slice(at + 1));
  }
  if (
    head === "find" &&
    words.some((w) =>
      /^-(delete|exec|execdir|ok|okdir|fprint|fprint0|fprintf|fls)$/i.test(w),
    )
  )
    return false;
  // `sort -o file` writes the result to a file.
  if (head === "sort" && words.some((w) => /^(-[^-]*o|--output)/.test(w)))
    return false;
  return READ_ONLY_COMMANDS.has(head);
}

/** True when every command in the line is on the read-only list. Opaque lines are not. */
export function commandReadOnly(
  command: string | null | undefined,
  shell: string | null = null,
): boolean {
  const segments = commandSegments(command, dialectFor(shell));
  return !!segments && segments.length > 0 && segments.every(readOnlySegment);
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
    shell = null,
    hostFallback = false,
    smartApprovals = false,
  } = query;
  const isReadOnly = annotations.readOnlyHint ?? annotations.readOnly;
  const isDestructive = annotations.destructiveHint ?? annotations.destructive;

  // A "Never allow" rule wins over every mode and every earlier "Always".
  const call = { tool, annotations, target, shell };
  const denied = rules.filter((rule) => rule.effect === "deny");
  const deniedPath = (rule: PermissionRule) => rule.kind === "path" && paths.some((path) => denies(rule, { tool, target: path }));
  if (denied.some((rule) => denies(rule, call) || deniedPath(rule))) {
    return { decision: "deny", reason: "The user has blocked this in the Permissions settings. Do not try it another way." };
  }
  // Staging a folder takes everything in it, so a folder that holds a blocked path is refused too.
  const held = annotations.executes && denied.find((rule) => rule.kind === "path" && paths.some((path) => pathCovers(path, rule.value)));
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
      if (commandReadOnly(target, shell)) {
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

/** Every path a call names, for "Never allow" path rules; "Always" still remembers only the first. With a folder,
 * a relative path is read from it. */
export function pathsFromArgs(args: Record<string, unknown>, folder?: string): string[] {
  const named = PATH_KEYS.flatMap((key) => {
    const value = args[key];
    const list = Array.isArray(value) ? value : typeof value === "string" ? value.split(/\r?\n/) : [];
    return list.map((path) => String(path).trim()).filter(Boolean);
  });
  return folder ? named.map((path) => inFolder(folder, path)) : named;
}

/** What the call is about. A command is judged by its command alone, whatever else the call carries. */
export function targetFromArgs(args: Record<string, unknown>, executes = false): string | null {
  // The text the command tools run, whatever type the model sent.
  if (executes) return args.command == null ? null : String(args.command).trim() || null;
  for (const key of TARGET_KEYS) {
    const value = args[key];
    if (typeof value === "string" && value.trim()) return value.trim();
  }
  return null;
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

export function deniedByUser(tool: string): string {
  return `TOOL RESULT (${tool}): The user declined this. Do not try it again; ask them what to do instead, or carry on without it.`;
}
