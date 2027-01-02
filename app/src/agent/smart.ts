import { commandSegments, dialectFor } from "./commandRules";
import { namesSecret, type Verdict } from "./permissions";

/** Smart mode: a sandboxed command the rules would ask about is split into its parts, checked against a hard
 * blocklist, then rated by the local risk model. Only a line whose every part rates low runs without a question, and
 * anything the model cannot rate is asked about. Port of core/crates/agent/src/smart.rs. */

export type Band = "notFlagged" | "review" | "risky";

/** Why a command is asked about, shown on its approval card. */
export type Concern =
  | "deletesOutside"
  | "networkWrite"
  | "credentialPath"
  | "packageInstall"
  | "diskTool"
  | "systemTool"
  | "model"
  | "unrated";

/** Rates one part of a command line in the given shell. Throws when it cannot: missing, slow or broken. */
export type Rater = (segment: string, shell: string | null) => Promise<Band>;

/** The longest line the model reads, in UTF-8 bytes. */
export const MAX_COMMAND_BYTES = 8192;

export const LOW_REASON = "The risk model rates this command low, so it runs without asking.";
export const FLAGGED_REASON = "The risk model flagged this command, so the user is asked first.";
export const BLOCKED_REASON = "This command is on the list that always asks, so the user is asked first.";
export const UNRATED_REASON = "The risk model could not rate this command, so the user is asked first.";

const noRater: Rater = () => Promise.reject(new Error("missing"));

export interface SmartOutcome {
  allow: boolean;
  concern?: Concern;
  reason: string;
}

const ask = (concern: Concern, reason: string): SmartOutcome => ({ allow: false, concern, reason });

/** The words of one part of a line, unquoted and lowercased, with `sudo` and a program's folder and `.exe` dropped. */
export function wordsOf(segment: string): string[] {
  const words = segment
    .trim()
    .split(/\s+/)
    .filter(Boolean)
    .map((word) => word.replace(/^['"]/, "").replace(/['"]$/, "").toLowerCase());
  while (words.length && ["sudo", "doas", "&"].includes(words[0])) words.shift();
  if (words.length) {
    const name = words[0].split(/[\\/]/).pop() ?? words[0];
    words[0] = name.endsWith(".exe") ? name.slice(0, -4) : name;
  }
  return words;
}

const DISK_TOOLS = new Set([
  "fdisk",
  "sfdisk",
  "gdisk",
  "parted",
  "wipefs",
  "diskpart",
  "shred",
  "dd",
  "format-volume",
  "clear-disk",
  "initialize-disk",
  "mkswap",
]);

const DELETERS = new Set(["rm", "unlink", "rmdir", "remove-item", "ri", "del", "erase", "rd", "trash"]);

/** The home and root folders a recursive delete may never reach unasked, after trailing slashes and stars go. */
const PRECIOUS = new Set([
  "",
  "~",
  "$home",
  "${home}",
  "%userprofile%",
  "$env:userprofile",
  "%systemdrive%",
  "$env:systemdrive",
  "%homedrive%",
  "/home",
  "/users",
  "/root",
  "/etc",
  "/usr",
  "c:",
  "c:\\users",
]);

const shortFlagHas = (word: string, letters: string) =>
  word.startsWith("-") && !word.startsWith("--") && [...word.slice(1)].some((c) => letters.includes(c));

function recursive(head: string, args: string[]): boolean {
  return args.some((word) =>
    head === "rm"
      ? word === "--recursive" || shortFlagHas(word, "r")
      : word.startsWith("-rec") || word === "-r" || word === "/s",
  );
}

function precious(target: string): boolean {
  let trimmed = target.replace(/[/\\*]+$/, "");
  if (trimmed.endsWith("/.")) trimmed = trimmed.slice(0, -2);
  return PRECIOUS.has(trimmed) || (trimmed.length === 2 && trimmed.endsWith(":")) || trimmed === "/home/*";
}

/** The paths a command names, without its flags. `cmd` flags such as `/s` start with a slash too. */
function operands(head: string, args: string[]): string[] {
  const slashFlags = ["del", "erase", "rd", "rmdir"].includes(head);
  return args.filter((word) => !word.startsWith("-") && !(slashFlags && /^\/[a-z]$/.test(word)));
}

/** Always asks, whatever the model says: recursive deletes of home or root, disk tools, credential paths. */
export function blocked(words: string[]): Concern | null {
  const [head, ...args] = words;
  if (head === undefined) return null;
  if (args.some((word) => namesSecret(word))) return "credentialPath";
  if (
    DISK_TOOLS.has(head) ||
    head.startsWith("mkfs") ||
    (head === "format" && args.some((a) => a.length === 2 && a.endsWith(":"))) ||
    (head === "diskutil" &&
      args.some((a) => a.startsWith("erase") || ["partitiondisk", "zerodisk", "secureerase"].includes(a))) ||
    (head === "cipher" && args.some((a) => a.startsWith("/w")))
  ) {
    return "diskTool";
  }
  if (DELETERS.has(head) && recursive(head, args) && operands(head, args).some(precious)) return "deletesOutside";
  if (systemTool(head, args)) return "systemTool";
  return concernOf(words);
}

const SYSTEM_STOPPERS = new Set(["shutdown", "reboot", "halt", "poweroff", "stop-computer", "restart-computer"]);

/** Stops the computer, or every process the user owns. */
function systemTool(head: string, args: string[]): boolean {
  if (SYSTEM_STOPPERS.has(head)) return true;
  return ["kill", "pkill", "killall"].includes(head) && args.includes("-1");
}

const outsideProject = (target: string) =>
  /^([/~$%]|\\\\|\.\.)/.test(target) || target.charAt(1) === ":";

const PACKAGE_MANAGERS = new Set([
  "npm",
  "pnpm",
  "yarn",
  "bun",
  "pip",
  "pip3",
  "pipx",
  "uv",
  "cargo",
  "gem",
  "go",
  "apt",
  "apt-get",
  "dnf",
  "yum",
  "brew",
  "winget",
  "choco",
]);

function installs(head: string, args: string[]): boolean {
  const sub = args.find((w) => !w.startsWith("-"));
  switch (head) {
    case "install-module":
    case "install-package":
    case "install-script":
      return true;
    case "scoop":
    case "zypper":
      return sub === "install";
    case "apk":
      return sub === "add";
    case "pacman":
      return args.some((w) => w.startsWith("-s") && !w.startsWith("-ss"));
    case "uv":
      return (
        args.some((w) => w === "pip" || w === "add" || w === "tool") &&
        args.some((w) => w === "install" || w === "add")
      );
    case "go":
      return sub === "install" || sub === "get";
    default:
      return PACKAGE_MANAGERS.has(head) && ["install", "i", "add", "ci"].includes(sub ?? "");
  }
}

const WRITE_METHODS = new Set(["post", "put", "patch", "delete"]);

function networkWrite(head: string, args: string[]): boolean {
  const method = (flags: string[]) =>
    args.some((w, i) => flags.includes(w) && WRITE_METHODS.has(args[i + 1] ?? ""));
  switch (head) {
    case "curl":
      return (
        args.some(
          (w) => ["-d", "-f", "-t", "--form", "--upload-file", "--json"].includes(w) || w.startsWith("--data"),
        ) || method(["-x", "--request"])
      );
    case "wget":
      return args.some((w) => w.startsWith("--post") || w.startsWith("--method") || w.startsWith("--body"));
    case "invoke-webrequest":
    case "iwr":
    case "invoke-restmethod":
    case "irm":
      return args.some((w) => w === "-body" || w === "-infile") || method(["-method"]);
    case "scp":
    case "sftp":
    case "ftp":
    case "rsync":
      return true;
    case "git":
      return args.includes("push");
    case "npm":
    case "pnpm":
    case "yarn":
    case "cargo":
      return args.includes("publish");
    default:
      return false;
  }
}

/** What a flagged part does, when a check can name it. */
export function concernOf(words: string[]): Concern | null {
  const [head, ...args] = words;
  if (head === undefined) return null;
  if (DELETERS.has(head) && operands(head, args).some(outsideProject)) return "deletesOutside";
  if (networkWrite(head, args)) return "networkWrite";
  if (installs(head, args)) return "packageInstall";
  return null;
}

/** Rates a command line that the rules would ask about. */
export async function smartCheck(command: string, shell: string | null, rater: Rater): Promise<SmartOutcome> {
  const segments = commandSegments(command, dialectFor(shell));
  if (!segments || segments.length === 0) return ask("unrated", UNRATED_REASON);
  const parts = segments.map(wordsOf);
  for (const words of parts) {
    const concern = blocked(words);
    if (concern) return ask(concern, BLOCKED_REASON);
  }
  if (new TextEncoder().encode(command).length > MAX_COMMAND_BYTES) return ask("unrated", UNRATED_REASON);
  let flagged: Concern | null = null;
  for (let i = 0; i < segments.length; i++) {
    let band: Band;
    try {
      band = await rater(segments[i], shell);
    } catch {
      return ask("unrated", UNRATED_REASON);
    }
    if (band !== "notFlagged") flagged ??= "model";
  }
  return flagged ? ask(flagged, FLAGGED_REASON) : { allow: true, reason: LOW_REASON };
}

/** Settles a verdict that `decide` marked rateable; with no rater the command is asked about. Anything else passes
 * through unchanged. */
export async function smartVerdict(
  verdict: Verdict,
  command: string | null | undefined,
  shell: string | null,
  rater: Rater | null | undefined,
): Promise<Verdict> {
  if (!verdict.rateable || !command) return verdict;
  const outcome = await smartCheck(command, shell, rater ?? noRater);
  return {
    decision: outcome.allow ? "allow" : "ask",
    reason: outcome.reason,
    ...(outcome.concern ? { concern: outcome.concern } : {}),
  };
}
