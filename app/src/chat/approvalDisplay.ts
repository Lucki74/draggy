import type { SearchStep } from "../types";

/** Characters that change how the rest reads, or that nobody sees: control codes, text direction, zero width, blanks. */
// eslint-disable-next-line no-control-regex
const UNSEEN = /[\x00-\x08\x0b-\x1f\x7f-\xa0\u1680\u2000-\u200a\u2028-\u202f\u205f\u2800\u3000\ufff9-\ufffb]|(?!\ufe0f)\p{Default_Ignorable_Code_Point}|(?<!\p{Extended_Pictographic})\ufe0f/gu;
export const MANY_LINES = 7;

/** Text with its unseen characters written as their codes. */
export function visibly(text: string): string {
  return text
    .replace(/\r\n/g, "\n")
    .replace(UNSEEN, (char) => `⟨U+${char.codePointAt(0)!.toString(16).toUpperCase().padStart(4, "0")}⟩`);
}

/** The call as it will run, with nothing hidden: unseen characters by their code, and a run of blank lines as a count. */
export function plainly(text: string): string {
  // A press of Tab on its own would leave the card empty.
  if (/^\t+$/.test(text)) return "⟨U+0009⟩".repeat(text.length);
  return visibly(text)
    .replace(/\n(?:[^\S\n]*\n){3,}/g, (blank) => `\n⟨⏎ × ${blank.split("\n").length - 2}⟩\n`);
}

/** Where the remembered starts stand in the command, or null when one can't be pointed at: then nothing is shown,
 * because a picture of half of what is allowed would be wrong. */
export function coveredParts(command: string, starts: string[]): [number, number][] | null {
  const parts: [number, number][] = [];
  for (const start of starts) {
    const escaped = start.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const found = [...command.matchAll(new RegExp(`(?<=^|[;&|(\\n])(\\s*)${escaped}(?=$|[\\s;&|)])`, "g"))];
    if (found.length === 0) return null;
    for (const match of found) parts.push([match.index + match[1].length, match.index + match[0].length]);
  }
  return parts.sort((a, b) => a[0] - b[0]);
}

type Approval = NonNullable<SearchStep["approval"]>;

/** What each tool would do, asked in plain words. Any other tool is asked about by its name. */
const QUESTIONS: Record<string, string> = {
  run_command: "askCommand",
  request_outside_sandbox: "askCommand",
  run_as_admin: "askAdmin",
  task_input: "askType",
  write_file: "askWrite",
  create_file: "askWrite",
  edit_file: "askChange",
  read_file: "askRead",
  view_image: "askRead",
  read_url: "askPage",
  browser_navigate: "askPage",
  run_subagent: "askSubagent",
  git_commit: "askCommit",
  git_stage: "askStage",
  git_unstage: "askUnstage",
  git_checkout: "askCheckout",
  pr_create: "askPullRequest",
  pr_comment: "askComment",
};

/** The question over a call, in the same words on the computer and on the phone. */
export function questionFor(approval: Approval, t: (key: string) => string): string {
  const about = QUESTIONS[approval.tool];
  return about && (approval.kind === "command" || approval.target || approval.given)
    ? t(about)
    : t("askTool").replace("{tool}", () => approval.tool);
}

/** All a call was given, or the tool's name for a command that came without one. */
export function callInFull(approval: Approval): string | null {
  const parts = [approval.target, approval.given].flatMap((part) => (part ? [plainly(part)] : []));
  return parts.join("\n") || (approval.kind === "command" ? approval.tool : null);
}
