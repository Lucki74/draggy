#!/usr/bin/env node
// Checks a pull request against the agent rules in AGENTS.md. New one-letter names are warnings, the rest fail.
// CI runs it from .github/workflows/pr-rules.yml with PR_TITLE, PR_BODY, HEAD_REF, HEAD_REPO, BASE_SHA and HEAD_SHA set.
import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const BRAND_WORDS = /\b(claude|anthropic|codex|openai|chatgpt|copilot|gemini|aider)\b/i;
// These are also first names, so a co-author only counts when the whole name is the tool or the email is the vendor's.
const NAME_LIKE_TOOLS = /^(devin|devin ai|jules|cursor|cursor agent)$/i;
const NAME_LIKE_DOMAINS = /@(cursor\.com|cursor\.sh|devin\.ai|cognition\.ai|jules\.google)$/i;
const BADGE_PATTERNS = [
  { pattern: /^\s*(made-with|claude-session)\s*:/i, what: "AI trailer" },
  { pattern: /\bgenerated\s+(with|by)\s+(\[|claude|codex|chatgpt|gemini|copilot|cursor)/i, what: "\"Generated with\" footer" },
  { pattern: /claude\.ai\/code|claude\.com\/claude-code|chatgpt\.com\/codex/i, what: "AI session link" },
  { pattern: /\u{1F916}/u, what: "robot emoji" },
];

const BOT_EMAILS = new Set(["noreply@anthropic.com", "cursoragent@cursor.com"]);
const TOOL_NAMES = new Set(["claude", "claude code", "codex", "chatgpt", "gemini", "gemini cli", "copilot", "cursor", "cursor agent", "devin", "jules"]);
const ALLOWED_BOTS = new Set(["dependabot[bot]", "github-actions[bot]"]);
const TOOL_BRANCH = /^(claude|codex|copilot|cursor|gemini|devin|jules)\//i;

const SKIPPED_PATHS = [/^app\/skills-library\//, /^shared\/skills\//, /^shared\/fixtures\//, /\.generated\./, /\.d\.ts$/, /^scripts\/check-pr-rules(\.test)?\.mjs$/];
const SCRIPT_EXTENSIONS = /\.(ts|tsx|js|mjs|cjs)$/;
const HASH_COMMENT_EXTENSIONS = /\.(sh|ps1|py|toml|yml|yaml)$/;
const CODE_EXTENSIONS = /\.(ts|tsx|js|mjs|cjs|rs|css|html|sh|ps1|py|toml|yml|yaml)$/;
const AI_NOTE = /\b(generated|written|created|added|authored|made)\s+(by|with|using)\s+(an?\s+)?(ai|llm|claude|chatgpt|gpt|codex|gemini|copilot|cursor)\b|\bai[- ]generated\b/i;
const ALLOWED_SHORT_NAME = /^([ijkxyzab_]|[A-Z].*)$/;

/** Splits `Name <email>` into its parts. */
export function parseIdentity(text) {
  const match = /^\s*(.*?)\s*<([^>]*)>\s*$/.exec(text);
  return match ? { name: match[1], email: match[2] } : { name: text.trim(), email: "" };
}

function isAiCoAuthor(value) {
  const { name, email } = parseIdentity(value);
  if (BRAND_WORDS.test(name) || BRAND_WORDS.test(email)) return true;
  if (NAME_LIKE_TOOLS.test(name) || NAME_LIKE_DOMAINS.test(email)) return true;
  return /\[bot\]/i.test(name) || /\[bot\]@/i.test(email);
}

/** Returns the attribution lines in a PR title, PR description or commit message, ignoring HTML comments. */
export function findBadges(text) {
  let visible = text ?? "";
  let previous;
  do {
    previous = visible;
    visible = visible.replace(/<!--[\s\S]*?-->/g, "");
  } while (visible !== previous);

  const badges = [];
  for (const rawLine of visible.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line) continue;
    const coAuthor = /^co-authored-by\s*:\s*(.*)$/i.exec(line);
    if (coAuthor && isAiCoAuthor(coAuthor[1])) {
      badges.push({ line, what: "AI co-author" });
      continue;
    }
    const badge = BADGE_PATTERNS.find(({ pattern }) => pattern.test(line));
    if (badge) badges.push({ line, what: badge.what });
  }
  return badges;
}

/** Returns why a commit author or committer is an AI or bot identity, or null when it is a person. */
export function checkIdentity({ name, email }) {
  const cleanName = (name ?? "").trim().toLowerCase();
  const cleanEmail = (email ?? "").trim().toLowerCase();
  if (BOT_EMAILS.has(cleanEmail)) return `AI email ${email}`;
  if (TOOL_NAMES.has(cleanName)) return `AI tool name ${name}`;
  const isBot = cleanName.endsWith("[bot]") || cleanEmail.endsWith("[bot]@users.noreply.github.com");
  if (isBot && !ALLOWED_BOTS.has(cleanName) && ![...ALLOWED_BOTS].some((bot) => cleanEmail.includes(bot))) return `bot identity ${name} <${email}>`;
  return null;
}

/** True when the branch carries an AI tool prefix such as `claude/`. */
export function isToolBranch(ref) {
  return TOOL_BRANCH.test(ref ?? "");
}

/** Reads the added lines out of `git diff --unified=0`, with the file and the new line number. */
export function parseAddedLines(diff) {
  const added = [];
  let file = null;
  let lineNumber = 0;
  for (const line of diff.split("\n")) {
    if (line.startsWith("+++ ")) {
      const target = line.slice(4).replace(/\r$/, "");
      file = target === "/dev/null" ? null : target.replace(/^"?b\//, "").replace(/"$/, "");
      continue;
    }
    const hunk = /^@@ -\d+(?:,\d+)? \+(\d+)(?:,\d+)? @@/.exec(line);
    if (hunk) {
      lineNumber = Number(hunk[1]);
      continue;
    }
    if (file && line.startsWith("+")) {
      added.push({ file, line: lineNumber, text: line.slice(1).replace(/\r$/, "") });
      lineNumber += 1;
    }
  }
  return added;
}

/** Files the line checks leave alone: vendored skills, fixtures, generated code and this check itself. */
export function isSkippedFile(file) {
  return SKIPPED_PATHS.some((pattern) => pattern.test(file));
}

function commentPart(file, text) {
  const markers = HASH_COMMENT_EXTENSIONS.test(file) ? ["#"] : file.endsWith(".html") ? ["<!--", "//", "/*"] : ["//", "/*"];
  if (!HASH_COMMENT_EXTENSIONS.test(file) && /^\s*\*/.test(text)) return text;
  const positions = markers.map((marker) => text.indexOf(marker)).filter((position) => position >= 0);
  return positions.length ? text.slice(Math.min(...positions)) : null;
}

/** True when an added line holds a comment saying the code came from an AI tool. */
export function hasAiNote(file, text) {
  if (!CODE_EXTENSIONS.test(file)) return false;
  const comment = commentPart(file, text);
  return comment !== null && AI_NOTE.test(comment);
}

function namesFromParameters(list) {
  const names = [];
  for (const piece of list.split(",")) {
    const match = /^\s*(?:\.\.\.|&\s*)?(?:mut\s+)?([A-Za-z_$][\w$]*)\s*(?:[:?=)]|$)/.exec(piece.replace(/^\s*\(/, ""));
    if (match && !["self", "mut"].includes(match[1])) names.push(match[1]);
  }
  return names;
}

function scriptDeclarations(text) {
  const names = [];
  for (const match of text.matchAll(/\b(?:const|let|var)\s+([A-Za-z_$][\w$]*)(?=\s*[=:;,)]|\s+(?:of|in)\b|\s*$)/g)) names.push(match[1]);
  for (const match of text.matchAll(/(?:^|[^\w$.)\]])([A-Za-z_$][\w$]*)\s*=>/g)) names.push(match[1]);
  for (const match of text.matchAll(/\(([^()]*)\)\s*(?::[^=()]*)?=>/g)) names.push(...namesFromParameters(match[1]));
  for (const match of text.matchAll(/\bfunction\s*\*?\s*([A-Za-z_$][\w$]*)?\s*(?:<[^>]*>)?\s*\(([^()]*)\)/g)) {
    if (match[1]) names.push(match[1]);
    names.push(...namesFromParameters(match[2]));
  }
  for (const match of text.matchAll(/\bcatch\s*\(\s*([A-Za-z_$][\w$]*)\s*[):]/g)) names.push(match[1]);
  return names;
}

function rustDeclarations(text) {
  const names = [];
  for (const match of text.matchAll(/\blet\s+(?:mut\s+)?([A-Za-z_]\w*)\b/g)) names.push(match[1]);
  for (const match of text.matchAll(/\blet\s+(?:mut\s+)?\(([^()]*)\)/g)) names.push(...namesFromParameters(match[1]));
  for (const match of text.matchAll(/\blet\s+[A-Z]\w*(?:::\w+)*\s*\(([^()]*)\)/g)) names.push(...namesFromParameters(match[1]));
  for (const match of text.matchAll(/(?:^|[(,=]|\bmove)\s*\|([^|]*)\|/g)) names.push(...namesFromParameters(match[1].replace(/[()]/g, "")));
  for (const match of text.matchAll(/\bfn\s+([A-Za-z_]\w*)\s*(?:<[^>]*>)?\s*\(([^)]*)/g)) {
    names.push(match[1]);
    names.push(...namesFromParameters(match[2]));
  }
  for (const match of text.matchAll(/\bfor\s+(?:\(([^)]*)\)|&?([A-Za-z_]\w*))\s+in\b/g)) names.push(...(match[1] ? namesFromParameters(match[1]) : [match[2]]));
  return names;
}

/** Returns the new one-letter names an added line declares, outside the allowed `i j k x y z a b _` and uppercase generics. */
export function findShortNames(file, text) {
  if (/^\s*(\/\/|\/\*|\*)/.test(text)) return [];
  const declared = SCRIPT_EXTENSIONS.test(file) ? scriptDeclarations(text) : file.endsWith(".rs") ? rustDeclarations(text) : [];
  return [...new Set(declared.filter((name) => name.length === 1 && !ALLOWED_SHORT_NAME.test(name)))];
}

/** Runs every check over the collected PR data and returns the findings, each with a kind, a place and a fix. */
export function checkPullRequest({ title, body, branch, headRepo, commits, addedLines }) {
  const findings = [];
  for (const badge of findBadges(title)) {
    findings.push({ kind: "Attribution in the PR title", where: "PR title", detail: badge.line, fix: "Edit the PR title and remove it." });
  }
  for (const badge of findBadges(body)) {
    findings.push({ kind: "Attribution in the PR description", where: "PR description", detail: badge.line, fix: "Edit the PR description and delete this line." });
  }
  for (const commit of commits) {
    const short = commit.sha.slice(0, 7);
    const subject = commit.message.split(/\r?\n/)[0];
    for (const badge of findBadges(commit.message)) {
      findings.push({
        kind: "Attribution in a commit message",
        where: `commit ${short}`,
        detail: badge.line,
        fix: `Rewrite the commit without this line: \`git commit --amend -m "${subject}"\` for the last commit, or squash with \`git reset --soft $(git merge-base origin/main HEAD) && git commit -m "${subject}"\`, then \`git push --force-with-lease\`.`,
      });
    }
    for (const role of ["author", "committer"]) {
      const problem = checkIdentity(commit[role]);
      if (problem) {
        findings.push({
          kind: "AI or bot commit identity",
          where: `commit ${short} (${role})`,
          detail: problem,
          fix: "Set your own identity (`git config user.name ...` and `git config user.email ...`), then run `git rebase --exec 'git commit --amend --no-edit --reset-author' origin/main` and `git push --force-with-lease`.",
        });
      }
    }
  }
  if (isToolBranch(branch)) {
    const newName = branch.replace(TOOL_BRANCH, "");
    findings.push({
      kind: "AI tool branch name",
      where: "branch",
      detail: branch,
      fix: `Rename the branch on GitHub and the PR follows it: \`gh api -X POST repos/${headRepo || "<owner>/<repo>"}/branches/${branch}/rename -f new_name=${newName}\`.`,
    });
  }
  for (const added of addedLines) {
    if (isSkippedFile(added.file)) continue;
    const where = `${added.file}:${added.line}`;
    if (hasAiNote(added.file, added.text)) {
      findings.push({ kind: "AI note in a comment", where, detail: added.text.trim(), fix: "Delete this comment. AI use goes in the PR's AI box." });
    }
    for (const name of findShortNames(added.file, added.text)) {
      findings.push({
        kind: "New one-letter name",
        warning: true,
        where,
        detail: `new one-letter name \`${name}\``,
        fix: "Use a word that says what it holds. Allowed: i j k (loop counters), x y z (coordinates), a b (comparators), _.",
      });
    }
  }
  return findings;
}

/** Groups findings by kind into a plain report. */
export function formatReport(findings) {
  if (!findings.length) return "PR rules: no problems found.";
  const groups = new Map();
  for (const finding of findings) {
    if (!groups.has(finding.kind)) groups.set(finding.kind, []);
    groups.get(finding.kind).push(finding);
  }
  const lines = [];
  for (const [kind, group] of groups) {
    lines.push(`## ${kind}${group[0].warning ? " (warning)" : ""}`, "");
    for (const finding of group) lines.push(`- ${finding.where}: ${finding.detail}`, `  ${finding.fix}`);
    lines.push("");
  }
  return lines.join("\n");
}

function git(args) {
  return execFileSync("git", ["-c", "core.quotepath=off", ...args], { encoding: "utf8", maxBuffer: 256 * 1024 * 1024 });
}

/** Reads the commits in `base..head` with their authors, committers and full messages. */
export function readCommits(base, head) {
  const separator = "\x1f";
  const output = git(["log", `--format=%H${separator}%an${separator}%ae${separator}%cn${separator}%ce${separator}%B\x1e`, `${base}..${head}`]);
  return output
    .split("\x1e")
    .map((record) => record.replace(/^\s+/, ""))
    .filter(Boolean)
    .map((record) => {
      const [sha, authorName, authorEmail, committerName, committerEmail, message] = record.split(separator);
      return { sha, author: { name: authorName, email: authorEmail }, committer: { name: committerName, email: committerEmail }, message: message.trim() };
    });
}

function main() {
  const { PR_TITLE, PR_BODY, HEAD_REF, HEAD_REPO, BASE_SHA, HEAD_SHA, GITHUB_STEP_SUMMARY } = process.env;
  if (!BASE_SHA || !HEAD_SHA) {
    console.error("BASE_SHA and HEAD_SHA must be set.");
    process.exit(2);
  }
  const findings = checkPullRequest({
    title: PR_TITLE ?? "",
    body: PR_BODY ?? "",
    branch: HEAD_REF ?? "",
    headRepo: HEAD_REPO ?? "",
    commits: readCommits(BASE_SHA, HEAD_SHA),
    addedLines: parseAddedLines(git(["diff", "--unified=0", "--no-color", "--no-ext-diff", `${BASE_SHA}...${HEAD_SHA}`])),
  });
  const report = formatReport(findings);
  console.log(report);
  if (GITHUB_STEP_SUMMARY) appendFileSync(GITHUB_STEP_SUMMARY, `# PR rules\n\n${report}\n`);
  process.exit(findings.some((finding) => !finding.warning) ? 1 : 0);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) main();
