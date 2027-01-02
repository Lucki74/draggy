import { registerTools } from "./registry";
import type { ToolContext, ToolSpec } from "./registry";
import { loadProjectMemory } from "../project/load";
import { renderFolderRules } from "../project/memory";
import { logRendererEvent } from "../logger";
import { sandboxOptions } from "./commands";
import { toolFlags } from "../agent/permissions";

/** The file tools. Each hands a path to the main process, the only side that knows which folders
 * this conversation was given. */

const api = () => window.draggy?.files;

const NO_BRIDGE = "The file tools are not available in this build.";

/** What the timeline shows: the file, not the whole path to it. */
function nameOf(filePath: string): string {
  const parts = String(filePath).split(/[\\/]+/).filter(Boolean);
  return parts[parts.length - 1] || filePath;
}

/** A line number or a number of lines, or undefined for anything that is not one. */
function lineCount(value: unknown): number | undefined {
  const number = Math.floor(Number(value ?? 0));
  return number >= 1 && Number.isFinite(number) ? number : undefined;
}

/** Why a file tool came back without success: the bridge is missing, or the main process refused. */
function reasonOf(result: { success?: boolean } | undefined): string {
  return result ? "refused" : "no_bridge";
}

function bytesOf(text: string): number {
  return new TextEncoder().encode(text).length;
}

/** A chat with no project reaches its own folder, which the main process names `chat:<id>`. */
function workspaceOf(ctx: ToolContext): string {
  if (ctx.environment?.chatFolder && ctx.chatId) return `chat:${ctx.chatId}`;
  return ctx.workspaceId || "default";
}

/** What the main process heads diagnostics with after an edit, as `EDIT_HEADING` in the lsp crate. */
export const LSP_EDIT_HEADING = "Language server diagnostics for the files just changed:";
/** Said when the server gave no answer, since silence reads as "no errors"; `EDIT_NOT_CHECKED` in the lsp crate. */
const LSP_EDIT_NOT_CHECKED = "Not checked for errors: the language server did not answer in time.";

/** Language servers run only for a project, and those that run its own code stay off this computer while commands
 * go to the sandbox. */
const lspApi = () => (typeof window === "undefined" ? undefined : window.draggy?.lsp);

async function lspCheck(ctx: ToolContext, paths: string[], tool: boolean) {
  const lsp = lspApi();
  if (!lsp || ctx.environment?.chatFolder) return undefined;
  const sandboxed = "sandbox" in sandboxOptions(ctx.permissionMode, ctx.environment?.commandSandbox, false);
  try {
    return await lsp.check(workspaceOf(ctx), paths, { sandboxed, tool });
  } catch {
    return undefined;
  }
}

/** The report a just-changed file gains, or that it was not checked, as `edit_suffix` in agent-tools. */
async function lspSuffix(ctx: ToolContext, target: string): Promise<string> {
  const found = await lspCheck(ctx, [target], false);
  if (found?.report) return `\n\n${LSP_EDIT_HEADING}\n${found.report}`;
  return found?.covered && !found.answered ? `\n\n${LSP_EDIT_NOT_CHECKED}` : "";
}

/** A deeper folder's rules, given the first time something in it is touched. The root file is
 * already in the prompt, so only closer ones, once per turn. */
async function folderRules(ctx: ToolContext, target: string): Promise<string> {
  if (!ctx.projectRoot) return "";

  const folder = target.replace(/[^\\/]*$/, "");
  const key = `rules:${folder.toLowerCase()}`;
  if (ctx.memo.has(key)) return "";
  ctx.memo.set(key, true);

  const memory = await loadProjectMemory(
    workspaceOf(ctx),
    ctx.projectRoot,
    target,
  );

  // A path with no separator in it is the root file, already in the prompt.
  if (!memory || !memory.path.includes("/")) return "";

  return renderFolderRules(memory);
}

const readFile: ToolSpec = {
  name: "read_file",
  group: "files",
  description:
    "Read a text file from the project folder. Use it before changing anything, and copy from what it returns when you edit.",
  parameters: {
    path: {
      type: "string",
      description:
        "Path to the file, relative to the project folder, for example src/App.tsx.",
    },
    start: { type: "integer", description: "First line to read, counted from 1." },
    count: { type: "integer", description: "How many lines to read." },
  },
  required: ["path"],
  usage: '{"path": "src/App.tsx"} → the text of the file; add "start" and "count" for only some lines',
  annotations: toolFlags({ readOnly: true, idempotent: true }),
  available: (environment) => Boolean(environment.hasFolder || environment.chatFolder),
  run: async (args, ctx) => {
    const target = String(args.path);
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "reading",
      content: `${ctx.t("readingFile")} **${nameOf(target)}**`,
      isComplete: false,
      filename: nameOf(target),
    });

    const start = lineCount(args.start);
    const count = lineCount(args.count);
    const part = start || count ? await api()?.readLines(workspaceOf(ctx), target, start ?? 1, count) : null;
    const result = part === null ? await api()?.read(workspaceOf(ctx), target) : part;

    if (!result?.success) {
      ctx.patchStep(stepId, { isComplete: true, type: "error", reason: result?.error });
      ctx.syncSteps();
      logRendererEvent("tools.files", "WARN", "file tool failed", { tool: "read_file", reason: reasonOf(result) });
      return `TOOL RESULT (read_file): ${result?.error || NO_BRIDGE}`;
    }

    const { first = 1, last = 0, more } = part ?? {};
    const lines = part ? last - first + 1 : result.text?.split("\n").length;
    ctx.patchStep(stepId, {
      isComplete: true,
      filepath: result.path,
      content: `${ctx.t("readFile")} **${nameOf(target)}**`,
      ...(lines === undefined ? {} : { lines }),
    });
    ctx.syncSteps();
    logRendererEvent("tools.files", "DEBUG", "file tool ok", {
      tool: "read_file",
      bytes: typeof result.text === "string" ? bytesOf(result.text) : 0,
      lines: lines ?? 0,
    });

    const rules = await folderRules(ctx, result.path || target);
    const shown = part ? `, lines ${first} to ${last}${more ? ", more follow" : ""}` : "";

    return `TOOL RESULT (read_file) ${result.path}${shown}:\n${result.text}${rules}`;
  },
};

const editFile: ToolSpec = {
  name: "edit_file",
  group: "files",
  description:
    "Replace an exact piece of text in a file. Read the file first and copy the lines you are replacing, whitespace included. The text has to appear exactly once unless you say how many times.",
  parameters: {
    path: { type: "string", description: "Path to the file." },
    find: {
      type: "string",
      description:
        "The text to replace, copied exactly from the file, with enough of the surrounding lines to appear only once.",
    },
    replace: { type: "string", description: "What to put in its place. Empty deletes it." },
    expected: {
      type: "integer",
      description:
        "How many times the text should appear. Defaults to one; the edit is refused if the count does not match.",
    },
  },
  required: ["path", "find", "replace"],
  mayBeEmpty: ["replace"],
  usage:
    '{"path": "src/App.tsx", "find": "const x = 1;", "replace": "const x = 2;"} → edits the file in place',
  annotations: toolFlags({}),
  available: (environment) => Boolean(environment.hasFolder || environment.chatFolder),
  change: (args, ctx) => ({
    workspaceId: workspaceOf(ctx),
    find: String(args.find),
    text: String(args.replace ?? ""),
    times: Number(args.expected) || 1,
  }),
  run: async (args, ctx) => {
    const target = String(args.path);
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "edit_file",
      content: `${ctx.t("savingFile")} **${nameOf(target)}**...`,
      isComplete: false,
      filename: nameOf(target),
    });

    const result = await api()?.edit(
      workspaceOf(ctx),
      target,
      String(args.find),
      String(args.replace ?? ""),
      Number(args.expected) || 1,
      ctx.chatId,
    );

    if (!result?.success) {
      ctx.patchStep(stepId, {
        isComplete: true,
        type: "error",
        reason: result?.error,
        content: `${ctx.t("savingFile")} **${nameOf(target)}**`,
      });
      ctx.syncSteps();
      logRendererEvent("tools.files", "WARN", "file tool failed", { tool: "edit_file", reason: reasonOf(result) });
      return `TOOL RESULT (edit_file): ${result?.error || NO_BRIDGE}`;
    }

    ctx.patchStep(stepId, {
      isComplete: true,
      content: `${ctx.t("wroteFile")} **${nameOf(target)}**`,
      filepath: result.path,
      checkpointId: result.checkpointId,
      before: result.before,
      after: result.after,
    });
    ctx.syncSteps();
    logRendererEvent("tools.files", "DEBUG", "file tool ok", { tool: "edit_file", replaced: result.replaced ?? 0 });

    const rules = await folderRules(ctx, result.path || target);
    const checked = await lspSuffix(ctx, result.path || target);

    return `TOOL RESULT (edit_file): Replaced ${result.replaced} occurrence(s) in ${result.path}.${rules}${checked}`;
  },
};

const writeFile: ToolSpec = {
  name: "write_file",
  group: "files",
  description:
    "Write a file in the project folder, replacing everything in it. Use edit_file for a change to part of a file; this one is for new files and for rewrites.",
  parameters: {
    path: { type: "string", description: "Path to the file." },
    content: { type: "string", description: "The whole contents of the file." },
  },
  required: ["path", "content"],
  mayBeEmpty: ["content"],
  usage: '{"path": "src/new.ts", "content": "export const x = 1;\\n"} → writes the file',
  annotations: toolFlags({ idempotent: true }),
  available: (environment) => Boolean(environment.hasFolder || environment.chatFolder),
  change: (args, ctx) => ({ workspaceId: workspaceOf(ctx), text: String(args.content ?? "") }),
  run: async (args, ctx) => {
    const target = String(args.path);
    const contents = String(args.content ?? "");
    const stepId = ctx.newId();
    ctx.pushStep({
      id: stepId,
      type: "edit_file",
      content: `${ctx.t("savingFile")} **${nameOf(target)}**...`,
      isComplete: false,
      filename: nameOf(target),
      fileContent: contents,
    });

    const result = await api()?.write(
      workspaceOf(ctx),
      target,
      contents,
      ctx.chatId,
    );

    if (!result?.success) {
      ctx.patchStep(stepId, { isComplete: true, type: "error", reason: result?.error });
      ctx.syncSteps();
      logRendererEvent("tools.files", "WARN", "file tool failed", { tool: "write_file", reason: reasonOf(result) });
      return `TOOL RESULT (write_file): ${result?.error || NO_BRIDGE}`;
    }

    ctx.patchStep(stepId, {
      isComplete: true,
      content: `${ctx.t(result.created ? "createdFile" : "wroteFile")} **${nameOf(target)}**`,
      filepath: result.path,
      checkpointId: result.checkpointId,
      change: result.created ? "created" : undefined,
      before: result.before,
      after: result.after,
    });
    ctx.syncSteps();
    logRendererEvent("tools.files", "DEBUG", "file tool ok", {
      tool: "write_file",
      bytes: bytesOf(contents),
      lines: contents.split("\n").length,
      created: Boolean(result.created),
    });

    const rules = await folderRules(ctx, result.path || target);
    const checked = await lspSuffix(ctx, result.path || target);

    return `TOOL RESULT (write_file): ${result.created ? "Created" : "Replaced"} ${result.path}.${rules}${checked}`;
  },
};

const repoMapApi = () => (typeof window === "undefined" ? undefined : window.draggy?.repomap);

const READ_ONLY = toolFlags({ readOnly: true, idempotent: true });

async function runRepoMap(name: string, args: Record<string, unknown>, ctx: ToolContext): Promise<string> {
  const api = repoMapApi();
  if (!api) return `TOOL ERROR (${name}): The repo map needs the desktop app.`;
  try {
    const result = await api.tool(workspaceOf(ctx), name, args);
    logRendererEvent("tools.files", "DEBUG", "file tool ok", { tool: name });
    return result;
  } catch (error) {
    return `TOOL ERROR (${name}): ${error instanceof Error ? error.message : String(error)}`;
  }
}

const repoMap: ToolSpec = {
  name: "repo_map",
  group: "files",
  description:
    "Map the project folder. Without a query it lists the functions, classes and types the rest of the code uses most, file by file, ranked to fit a token budget. With a query it finds where a symbol or file lives: path, line and kind for each match. Use it before read_file when you do not know the file.",
  parameters: {
    query: {
      type: "string",
      description: "Part of a symbol or file name to match, for example useSession. Leave empty for the ranked map.",
    },
    tokens: {
      type: "integer",
      description: "About how many tokens the ranked map may take. 1024 if left out.",
    },
  },
  required: [],
  usage: '{"query": "useSession"} → src/app/useSession.ts:12 function useSession',
  annotations: READ_ONLY,
  available: (environment) => Boolean(environment.hasFolder || environment.chatFolder),
  run: (args, ctx) => runRepoMap("repo_map", args, ctx),
};

const codeSearch: ToolSpec = {
  name: "code_search",
  group: "files",
  description:
    "Search the project's code by words: definitions whose names match and lines of text that do, best first, with path and line. Use it when you know what the code does but not what it is called.",
  parameters: {
    query: {
      type: "string",
      description: "What to look for, for example refresh token expiry or parseHeader.",
    },
    limit: {
      type: "integer",
      description: "How many results at most. 20 if left out.",
    },
  },
  required: ["query"],
  usage: '{"query": "refresh token expiry"} → src/auth/session.ts:40 function refreshToken',
  annotations: READ_ONLY,
  available: (environment) => Boolean(environment.hasFolder || environment.chatFolder),
  run: (args, ctx) => runRepoMap("code_search", args, ctx),
};

const lspDiagnostics: ToolSpec = {
  name: "lsp_diagnostics",
  group: "files",
  description:
    "Ask the project's language server what errors it finds in a file: type errors, unknown names, syntax errors. Errors in a file you just changed already come back with the edit; use this one for a file you did not change or to check again. Read-only.",
  parameters: {
    path: { type: "string", description: "Path to the file." },
  },
  required: ["path"],
  usage: '{"path": "src/App.tsx"} → the errors the language server reports',
  annotations: toolFlags({ readOnly: true, idempotent: true }),
  available: (environment) => Boolean(environment.hasFolder && !environment.chatFolder && lspApi()),
  run: async (args, ctx) => {
    const target = String(args.path);
    const found = await lspCheck(ctx, [target], true);
    if (!found) return "TOOL RESULT (lsp_diagnostics): Language servers are not available here.";
    if (found.error) return `TOOL RESULT (lsp_diagnostics): ${found.error}`;
    const path = found.path || target;
    if (found.report) return `TOOL RESULT (lsp_diagnostics):\n${found.report}`;
    if (found.covered && !found.answered)
      return `TOOL RESULT (lsp_diagnostics): Not checked. The language server did not answer for ${path}, so it may still have problems.`;
    if (found.covered) return `TOOL RESULT (lsp_diagnostics): No problems reported in ${path}.`;
    return `TOOL RESULT (lsp_diagnostics): No language server checks ${path} on this computer.`;
  },
};

export const FILE_TOOLS: ToolSpec[] = [
  readFile,
  editFile,
  writeFile,
  repoMap,
  codeSearch,
  lspDiagnostics,
];

export function registerFileTools(): void {
  registerTools(FILE_TOOLS);
}
