import { registerTools } from "./registry";
import type { ToolAnnotations } from "../agent/permissions";
import type { ToolContext, ToolSpec } from "./registry";

/** GitHub for the model. The Rust tool group does the work over IPC, so both loops and `draggy acp` read the same
 * results. Opening a pull request or posting a comment leaves the computer and is asked for every time but in YOLO. */

const api = () => window.draggy?.github;

const NO_BRIDGE = "GitHub is not available in this build.";

const workspaceOf = (ctx: ToolContext) => ctx.workspaceId || "default";

const inRepository = (environment: { hasFolder?: boolean; hasGit?: boolean }) =>
  Boolean(environment.hasFolder && environment.hasGit);

const run =
  (name: string) => async (args: Record<string, unknown>, ctx: ToolContext) =>
    (await api()?.tool(workspaceOf(ctx), name, args)) ??
    `TOOL ERROR (${name}): ${NO_BRIDGE}`;

const prCreate: ToolSpec = {
  name: "pr_create",
  group: "git",
  description:
    "Open a pull request on GitHub for this project's repository. The branch must already be pushed. The user is asked before every pull request.",
  parameters: {
    title: { type: "string", description: "The pull request title." },
    body: {
      type: "string",
      description: "The description. Leave out for none.",
    },
    head: {
      type: "string",
      description: "The branch to merge. Leave out for the current branch.",
    },
    base: {
      type: "string",
      description:
        "The branch to merge into. Leave out for the repository's default branch.",
    },
    draft: { type: "boolean", description: "Open it as a draft." },
  },
  required: ["title"],
  usage:
    '{"title": "Fix the login redirect", "body": "Closes #12"} → opens a pull request for the current branch',
  annotations: {
    destructive: true,
    openWorld: true,
    outsideSandbox: true,
  } satisfies ToolAnnotations,
  available: inRepository,
  run: run("pr_create"),
};

const prComment: ToolSpec = {
  name: "pr_comment",
  group: "git",
  description:
    "Post a comment on a GitHub pull request or issue of this project's repository. The user is asked before every comment.",
  parameters: {
    number: {
      type: "number",
      description: "The pull request or issue number.",
    },
    body: { type: "string", description: "The comment, in Markdown." },
  },
  required: ["number", "body"],
  usage:
    '{"number": 42, "body": "Fixed in the last commit."} → posts a comment on pull request 42',
  annotations: {
    destructive: true,
    openWorld: true,
    outsideSandbox: true,
  } satisfies ToolAnnotations,
  available: inRepository,
  run: run("pr_comment"),
};

const prComments: ToolSpec = {
  name: "pr_comments",
  group: "git",
  description:
    "Read a GitHub pull request of this project's repository: its state, description, comments and review comments. Read-only.",
  parameters: {
    number: {
      type: "number",
      description:
        "The pull request number. Leave out for the open pull request of the current branch.",
    },
  },
  required: [],
  usage: '{"number": 42} → the pull request with its comments and reviews',
  annotations: {
    readOnly: true,
    idempotent: true,
    openWorld: true,
  } satisfies ToolAnnotations,
  available: inRepository,
  run: run("pr_comments"),
};

const ciLogs: ToolSpec = {
  name: "ci_logs",
  group: "git",
  description:
    "Read why GitHub Actions failed on a pull request: the failing checks and the log of each failing step, cut to that step. Read-only.",
  parameters: {
    number: {
      type: "number",
      description:
        "The pull request number. Leave out for the open pull request of the current branch.",
    },
  },
  required: [],
  usage: '{"number": 42} → the failing steps of the checks on pull request 42',
  annotations: {
    readOnly: true,
    idempotent: true,
    openWorld: true,
  } satisfies ToolAnnotations,
  available: inRepository,
  run: run("ci_logs"),
};

const issueRead: ToolSpec = {
  name: "issue_read",
  group: "git",
  description:
    "Read a GitHub issue of this project's repository with its comments. Read-only.",
  parameters: { number: { type: "number", description: "The issue number." } },
  required: ["number"],
  usage: '{"number": 12} → the issue with its comments',
  annotations: {
    readOnly: true,
    idempotent: true,
    openWorld: true,
  } satisfies ToolAnnotations,
  available: inRepository,
  run: run("issue_read"),
};

export const GITHUB_TOOLS: ToolSpec[] = [
  prCreate,
  prComment,
  prComments,
  ciLogs,
  issueRead,
];

export function registerGithubTools(): void {
  registerTools(GITHUB_TOOLS);
}
