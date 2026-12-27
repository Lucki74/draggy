import type { PermissionRule, PermissionRuleKind, Workspace } from "../types";
import { swallowed } from "../logger";
import { fits, inFolder, joinPath, normalisePath, pathCovers, programIn, ruleIn, runsNoWord, runsText, withoutKeptText } from "./commandPaths";
import { commandSegments, dialectFor } from "./commandRules";
import type { ToolAnnotations } from "./permissions";

/** A path rule as full paths. A blocked "/secrets" may mean the project's own folder, as in a .gitignore, so it counts
 * for both. */
export function rulePaths(root: string | null | undefined, rule: Pick<PermissionRule, "effect" | "value">): string[] {
  const full = ruleIn(root, rule.value);
  const bare = rule.value.trim().replace(/^["']/, "");
  const both = rule.effect === "deny" && root && /^\/[^/]/.test(bare) && !within(full, root);
  return both ? [full, ruleIn(root, bare.replace(/["']$/, "").slice(1))] : [full];
}

/** Whether a path is the folder or lies in it, by its text alone. */
function within(path: string, folder: string): boolean {
  const top = normalisePath(folder);
  return !!top && `${normalisePath(path)}/`.startsWith(`${top}/`);
}

/** Rules with full paths, as they hold in a task's worktree. A path in the repository counts for the worktree's copy of
 * it: a blocked one as well, an allowed one instead. `project` is the folder the paths were read from. */
export function rulesInWorktree(rules: PermissionRule[], worktree: string, project?: string | null): PermissionRule[] {
  // The worktree lies in ".draggy/worktrees/<id>" of its repository.
  const repository = worktree.replace(/\\/g, "/").replace(/\/+$/, "").split("/").slice(0, -3).join("/");
  return rules.flatMap((rule) => {
    const from = rule.kind === "path" && !within(rule.value, worktree) && [repository, project].find((folder) => folder && within(rule.value, folder));
    if (!from) return [rule];
    const own = { ...rule, value: joinPath(worktree, rule.value.slice(from.replace(/[\\/]+$/, "").length)) };
    return rule.effect === "deny" ? [rule, own] : [own];
  });
}

/** The rules from the Permissions page that hold in one project: its own and the ones for every project. A relative path
 * is read from the project's folder. A task has the rules of the project it was started from. */
export function rulesFor(
  rules: PermissionRule[] | undefined,
  workspace: (Pick<Workspace, "id" | "rootPath"> & Partial<Pick<Workspace, "settings">>) | null,
  projects: Pick<Workspace, "id" | "rootPath">[] = [],
): PermissionRule[] {
  const link = workspace?.settings?.worktree;
  const task = link?.task?.path;
  const root = (task && projects.find((one) => one.id === link.parentId)?.rootPath) || workspace?.rootPath;
  const held = (Array.isArray(rules) ? rules : [])
    .filter((rule) => rule && typeof rule.value === "string" && rule.value.trim())
    .filter((rule) => !rule.workspaceId || rule.workspaceId === workspace?.id || rule.workspaceId === link?.parentId)
    .flatMap((rule) => savedValues(rule).map((value) => ({ ...rule, value })))
    .flatMap((rule) => (rule.kind === "path" ? rulePaths(root, rule).map((value) => ({ ...rule, value })) : rule));
  return task ? rulesInWorktree(held, task, root) : held;
}

function hostOf(target: string): string | null {
  try {
    return new URL(/^[a-z][a-z0-9+.-]*:\/\//i.test(target) ? target : `https://${target}`).hostname.toLowerCase();
  } catch {
    return null;
  }
}

function siteCovers(rule: string, target: string): boolean {
  const ruled = hostOf(rule.trim());
  const asked = hostOf(target.trim());
  return !!ruled && !!asked && (asked === ruled || asked.endsWith(`.${ruled}`));
}

/** A word as bash runs it: quotes and escapes removed, folders dropped. */
function bashWord(word: string): string {
  const bare = word.replace(/["'\\]/g, "");
  return bare.slice(bare.lastIndexOf("/") + 1);
}

/** A word as Windows runs it: quotes and cmd's leading "@", "," and "=" removed, folders and extension dropped. */
function windowsWord(word: string): string {
  const bare = word.replace(/["']/g, "").replace(/^[@,=]+/, "");
  return bare.slice(Math.max(bare.lastIndexOf("\\"), bare.lastIndexOf("/")) + 1).replace(/\.(exe|cmd|bat|ps1)$/, "");
}

const isFlag = (word: string) => /^["'\\]*(-|\/[a-z]{1,2}["']?$)/.test(word);

/** The flags among the words, one per letter: "-rf", "-r -f", "--recursive --force" and "/r /f" are the same. */
function flagsIn(words: string[]): Set<string> {
  return new Set(
    words.filter(isFlag).flatMap((word) => {
      const flag = word.replace(/["'\\]/g, "").replace(/=.*$/, "");
      if (flag === "--recursive" || flag === "--force") return flag[2];
      return /^[-/][a-z]{1,5}$/.test(flag) ? [...flag.slice(1)] : flag;
    }),
  );
}

/** Whether the command runs what the rule names: its words in order, with flags between them or after. `anywhere`: the
 * words may start at any place, which catches the program behind a wrapper such as "env" or "time". */
function commandMentions(segment: string, rule: string, anywhere: boolean): boolean {
  const ruled = rule.trim().toLowerCase().split(/\s+/).filter(Boolean);
  if (ruled.length === 0) return false;
  const wanted = ruled.filter((word) => !isFlag(word));
  const flags = [...flagsIn(ruled)];
  const line = segment.trim().toLowerCase();
  const follows = (words: string[], read: (word: string) => string) => {
    const flagged = (start: number) => flags.length === 0 || ((given) => flags.every((flag) => given.has(flag)))(flagsIn(words.slice(start)));
    if (wanted.length === 0) return flagged(0);
    const bare = words.map((word) => word.replace(/["'\\]/g, ""));
    const [program, name] = programIn(bare);
    const last = !anywhere && runsNoWord(name, bare.slice(program)) ? program : words.length;
    // Bash also runs a program whose path is written with wildcards.
    const named = (at: number) => {
      const wild = (at === 0 || words[at].includes("/")) && /[*?[]/.test(words[at]) && /[^*?.]/.test(read(words[at]));
      // A rule such as "./deploy.sh" is matched as written, its folder included.
      return (name: string) => [read(words[at]), words[at], bare[at]].includes(name) || (wild && fits(read(words[at]), name));
    };
    return words.slice(0, last + 1).some((_, start) => {
      let found = 0;
      let value = false;
      for (let at = start; at < words.length; at += 1) {
        const flag = isFlag(words[at]);
        if (!flag && named(at)(wanted[found])) {
          found += 1;
          value = false;
          if (found === wanted.length) return flagged(start);
        } else if (found > 0 && /^\$\w+$/.test(words[at])) continue;
        else if (found > 0 && (flag || value)) value = flag && !words[at].includes("=");
        else return false;
      }
      return false;
    });
  };
  const words = line.split(/\s+/);
  // A quoted value with spaces in it is one word.
  const whole = line.match(/(?:\\.|"(?:\\.|[^"\\])*"|'[^']*'|[^\s"'\\])+/g) ?? [];
  return follows(words, bashWord) || follows(whole, bashWord) || follows(words, windowsWord);
}

export interface RuleCall {
  tool: string;
  annotations?: ToolAnnotations;
  target?: string | null;
  shell?: string | null;
  /** The full path of every file the call names. */
  paths?: string[];
}

/** Whether a deny rule stops this call. A command is refused when any command in its line names the
 * rule's words, and a line no reader can split is refused when the rule appears anywhere in it. */
export function denies(rule: PermissionRule, call: RuleCall): boolean {
  const target = call.target ?? "";
  switch (rule.kind) {
    case "tool":
      return call.tool === rule.value.trim();
    case "command": {
      if (!call.annotations?.executes || !target) return false;
      const segments = commandSegments(target, dialectFor(call.shell ?? null));
      if (!segments) {
        const line = withoutKeptText(target);
        const bare = line.replace(/["'\\^`]/g, "");
        const holds = (text: string) => text.toLowerCase().includes(rule.value.trim().toLowerCase());
        return holds(line) || holds(bare) || commandMentions(bare.replace(/[(){};|&<>$]+/g, " "), rule.value, true);
      }
      const words = segments.map((segment) => segment.toLowerCase().replace(/["'\\]/g, "").split(/\s+/));
      const anywhere = words.some((line) => runsText(programIn(line)[1], line));
      return segments.some((segment) => commandMentions(segment, rule.value, anywhere));
    }
    case "path":
      return !!target && !call.annotations?.executes && pathCovers(rule.value, target);
    case "site":
      return !!target && siteCovers(rule.value, target);
  }
}

/** For each path, the blocked paths it reaches by another name, as the disk has them. `root` is the project's folder. */
export type Aliases = (paths: string[], blocked: string[], root?: string) => Promise<string[][]>;

/** What a search of the project found, without the files a rule blocks: the person never named those, so the call itself
 * is allowed. A line starts with "path:line", or follows the "path:" it belongs to. */
export async function withoutBlockedFiles(output: string, rules: PermissionRule[], folder: string | undefined, aliases?: Aliases): Promise<string> {
  const blocked = rules.filter((rule) => rule.effect === "deny" && rule.kind === "path").map((rule) => rule.value);
  if (!folder || blocked.length === 0) return output;
  const headed = (line: string) => /^(\S.*):$/.exec(line)?.[1];
  const listed = (line: string) => /^(\S.*?)(?::\d+ | file$)/.exec(line)?.[1];
  const lines = output.split("\n");
  const paths = [...new Set(lines.flatMap((line) => [headed(line) ?? [], listed(line) ?? []].flat()))];
  const full = paths.map((path) => inFolder(folder, path));
  // Without an answer nothing says a file is not a blocked one, so none is shown.
  const others = (await aliases?.(full, blocked, folder).catch(swallowed("agent", "every file is left out", full.map(() => blocked)))) ?? [];
  const covered = (path: string) => blocked.some((rule) => pathCovers(rule, path));
  const hidden = new Set(paths.filter((_, at) => [full[at], ...(others[at] ?? [])].some(covered)));
  let inside = false;
  const kept = lines.filter((line) => {
    if (/^\s*\d+│/.test(line)) return !inside;
    inside = hidden.has(headed(line) ?? "");
    return !inside && !hidden.has(listed(line) ?? "");
  });
  return kept.length === lines.length ? output : [...kept, "Files the user has blocked in the Permissions settings were left out."].join("\n");
}

/** Whether text typed into a task holds keys that edit the line, such as Ctrl+U or Tab, so the command that runs is not
 * the one a rule reads. One key on its own types no command, unless it brings back an old one as Up does. */
export function editsItsLine(text: string): boolean {
  // eslint-disable-next-line no-control-regex
  return /[\x00-\x09\x0b\x0c\x0e-\x1f\x7f]/.test(text) && !/^(?:[\t\x1b\x03\x04\x1a\x7f]|\x1b\[[CD])$/.test(text);
}

/** Whether an allow rule lets this call through without a question. Commands are matched through
 * the command grants instead, so every command in a line must be allowed. */
export function allows(rule: PermissionRule, call: RuleCall): boolean {
  const target = call.target ?? "";
  switch (rule.kind) {
    case "tool":
      return call.tool === rule.value.trim();
    case "command":
      return false;
    case "path": {
      // A ".." can lead out of the folder the rule names.
      if (!target || call.annotations?.executes || target.split(/[\\/]/).includes("..")) return false;
      const paths = call.paths?.length ? call.paths : [target];
      return paths.every((path) => pathCovers(rule.value, path, true));
    }
    case "site":
      return !!target && !call.annotations?.executes && siteCovers(rule.value, target);
  }
}

/** The command starts the allow rules name, read alongside the grants saved from "Always". */
export function allowedCommands(rules: PermissionRule[]): string[] {
  return rules.filter((rule) => rule.effect === "allow" && rule.kind === "command").map((rule) => rule.value.trim());
}

/** One entry of a list: a name in quotes, or all up to the next comma or semicolon but for the ones in braces. */
const LISTED = /\s*(?:"[^"]*"|'[^']*')(?=\s*(?:[,;"']|$))|(?:\{[^{}]*\}|[^,;])+/g;

/** What someone typed for a rule, as one value for each rule it makes: "*.key, .env" is two, and "*.{pem,key}" and
 * "*.pem *.key" as well. A command stays as it is, and so does a name in quotes. */
export function typedRules(kind: PermissionRuleKind, text: string): string[] {
  if (kind === "command") return text.trim() ? [text.trim()] : [];
  const spread = (value: string): string[] => {
    const group = /^([^{}]*)\{([^{}]*,[^{}]*)\}([\s\S]*)$/.exec(value);
    return group ? group[2].split(",").flatMap((one) => spread(group[1] + one.trim() + group[3])) : [value];
  };
  const parts = (text.match(LISTED) ?? []).map((part) => part.trim()).filter((part) => part && part !== '""' && part !== "''");
  const values = parts.flatMap((part) => {
    if (/^(?:".*"|'.*')$/.test(part)) return [part];
    if (kind !== "path") return part.split(/\s+/);
    // A name can hold a space, so words are taken apart only when they all look like paths, or when each could end a
    // path (a pattern, a dotfile, a folder) and the next could start one.
    const words = part.split(/\s+(?![^{}]*\})/);
    const alike =
      [/^[.~/*]/, /\/[^/]*\.\w+$/].some((kind) => words.every((word) => kind.test(word))) ||
      words.every((word, at) => at === 0 || (/[*?]|^\.[^/]*$|\/$/.test(words[at - 1]) && /^[.~/]|[*?]|\/$/.test(word)));
    return (alike ? words : [part]).flatMap(spread);
  });
  return [...new Set(values)];
}

/** A saved rule's values. One saved as a list before lists were taken apart also blocks what the list names. */
function savedValues(rule: Pick<PermissionRule, "effect" | "kind" | "value">): string[] {
  return rule.effect === "deny" ? [...new Set([rule.value, ...typedRules(rule.kind, rule.value)])] : [rule.value];
}

export function sameRule(a: PermissionRule, b: PermissionRule): boolean {
  return (
    a.effect === b.effect &&
    a.kind === b.kind &&
    a.value.trim().toLowerCase() === b.value.trim().toLowerCase() &&
    (a.workspaceId ?? "") === (b.workspaceId ?? "")
  );
}

export const RULE_KINDS: PermissionRuleKind[] = ["command", "path", "tool", "site"];
