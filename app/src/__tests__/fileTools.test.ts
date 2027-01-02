import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { registerFileTools } from "../tools/files";
import {
  annotationsFor,
  availableTools,
  resetRegistry,
  runTool,
} from "../tools/registry";
import type { ToolContext, ToolEnvironment } from "../tools/registry";
import type { SearchStep } from "../types";
import fileSteps from "../../../shared/fixtures/tools/file-steps.json";
import lspDiagnostics from "../../../shared/fixtures/tools/lsp-diagnostics.json";
import filePlaces from "../../../shared/fixtures/tools/file-tools-place.json";

/** File tools as the model meets them: calls carry the workspace, refusals come back readable, and
 * every change is offered back with an undo. */

const WITH_FOLDER: ToolEnvironment = {
  webMode: "on",
  codeExecution: false,
  libraryReady: false,
  hasFolder: true,
  projectRoot: "C:\\projects\\thing",
};

const WITHOUT_FOLDER: ToolEnvironment = {
  webMode: "on",
  codeExecution: false,
  libraryReady: false,
};

const IN_CHAT_FOLDER: ToolEnvironment = { ...WITHOUT_FOLDER, chatFolder: true };

function harness() {
  const steps: SearchStep[] = [];

  const context: ToolContext = {
    t: (key) => key,
    settings: {} as never,
    workspaceId: "project-7",
    chatId: "chat-1",
    pushStep: (step) => steps.push(step),
    patchStep: (id, patch) => {
      const index = steps.findIndex((entry) => entry.id === id);
      if (index !== -1) steps[index] = { ...steps[index], ...patch };
    },
    syncSteps: () => {},
    findStep: (predicate) => steps.find(predicate),
    newId: () => `step-${steps.length}`,
    signal: new AbortController().signal,
    memo: new Map<string, unknown>(),
  };

  return { context, steps };
}

type Call = { method: string; args: unknown[] };

function stubFiles(responses: Record<string, unknown>) {
  const calls: Call[] = [];

  const record =
    (method: string) =>
    async (...args: unknown[]) => {
      calls.push({ method, args });
      return responses[method];
    };

  vi.stubGlobal("window", {
    draggy: {
      files: {
        list: record("list"),
        read: record("read"),
        readLines: record("readLines"),
        write: record("write"),
        edit: record("edit"),
        move: record("move"),
        remove: record("remove"),
        search: record("search"),
        checkpoints: record("checkpoints"),
        revert: record("revert"),
      },
    },
  });

  return calls;
}

beforeEach(() => {
  resetRegistry();
  registerFileTools();
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("when a conversation has no folder", () => {
  it("offers no file tools at all", () => {
    const names = availableTools(WITHOUT_FOLDER).map((tool) => tool.name);

    expect(names).toEqual([]);
  });

  it("offers all of them once there is one", () => {
    const names = availableTools(WITH_FOLDER).map((tool) => tool.name).sort();

    expect(names).toEqual([
      "code_search",
      "edit_file",
      "read_file",
      "repo_map",
      "write_file",
    ]);
  });
});

describe("what each tool says it does", () => {
  it("marks the ones that only look", () => {
    for (const name of ["read_file"]) {
      expect(annotationsFor(name).readOnly, name).toBe(true);
    }
  });


  it("leaves an edit as neither, since every one is checkpointed", () => {
    expect(annotationsFor("edit_file").readOnly).toBeFalsy();
    expect(annotationsFor("edit_file").destructive).toBeFalsy();
  });
});

describe("reading", () => {
  it("asks about the workspace the conversation is in", async () => {
    const calls = stubFiles({
      read: { success: true, path: "C:\\projects\\thing\\notes.md", text: "hello" },
    });

    const { context } = harness();
    const result = await runTool(
      "read_file",
      { path: "notes.md" },
      context,
      WITH_FOLDER,
    );

    expect(calls[0]).toEqual({ method: "read", args: ["project-7", "notes.md"] });
    expect(result).toContain("hello");
  });

  it("hands a refusal back as a tool result the model can read", async () => {
    stubFiles({
      read: {
        success: false,
        error: "That path is outside the folder this conversation can reach.",
      },
    });

    const { context, steps } = harness();
    const result = await runTool(
      "read_file",
      { path: "../../secrets.txt" },
      context,
      WITH_FOLDER,
    );

    expect(result).toMatch(/outside the folder/);
    expect(steps[0].type).toBe("error");
    // One call is one row, never a read row and a failure row.
    expect(steps).toHaveLength(1);
  });
});

describe("a chat folder", () => {
  it("offers the file tools but not the git tools", () => {
    expect(availableTools(IN_CHAT_FOLDER).map((tool) => tool.name).sort()).toEqual(["code_search", "edit_file", "read_file", "repo_map", "write_file"]);
  });

  it("names the folder after the chat, not the workspace", async () => {
    const calls = stubFiles({ edit: { success: true, path: "p", checkpointId: 3, replaced: 1 } });

    const { context } = harness();
    context.environment = IN_CHAT_FOLDER;
    await runTool("edit_file", { path: "notes.md", find: "a", replace: "b" }, context, IN_CHAT_FOLDER);

    expect(calls[0].args[0]).toBe("chat:chat-1");
  });
});

describe("editing", () => {
  it("expects the text once unless told otherwise", async () => {
    const calls = stubFiles({
      edit: { success: true, path: "p", checkpointId: 3, replaced: 1 },
    });

    const { context } = harness();
    await runTool(
      "edit_file",
      { path: "src/App.tsx", find: "a", replace: "b" },
      context,
      WITH_FOLDER,
    );

    expect(calls[0].args).toEqual([
      "project-7",
      "src/App.tsx",
      "a",
      "b",
      1,
      "chat-1",
    ]);
  });

  it("passes on a count the model asked for", async () => {
    const calls = stubFiles({ edit: { success: true, path: "p", checkpointId: 4 } });

    const { context } = harness();
    await runTool(
      "edit_file",
      { path: "x", find: "a", replace: "b", expected: 3 },
      context,
      WITH_FOLDER,
    );

    expect(calls[0].args[4]).toBe(3);
  });

  it("leaves the timeline something to undo", async () => {
    stubFiles({
      edit: {
        success: true,
        path: "C:\\projects\\thing\\src\\App.tsx",
        checkpointId: 7,
        replaced: 1,
        before: "old",
        after: "new",
      },
    });

    const { context, steps } = harness();
    await runTool(
      "edit_file",
      { path: "src/App.tsx", find: "old", replace: "new" },
      context,
      WITH_FOLDER,
    );

    expect(steps[0].type).toBe("edit_file");
    expect(steps[0].checkpointId).toBe(7);
    expect(steps[0].before).toBe("old");
    expect(steps[0].after).toBe("new");
    expect(steps[0].isComplete).toBe(true);
  });

  it("tells the model what to do about text it could not find", async () => {
    stubFiles({
      edit: {
        success: false,
        error:
          "That text is not in the file. Read it again and copy the lines exactly, whitespace included.",
      },
    });

    const { context } = harness();
    const result = await runTool(
      "edit_file",
      { path: "x", find: "a", replace: "b" },
      context,
      WITH_FOLDER,
    );

    expect(result).toMatch(/copy the lines exactly/);
  });
});

describe("writing, moving and deleting", () => {
  it("writes the whole file and keeps the checkpoint", async () => {
    const calls = stubFiles({
      write: { success: true, path: "p", checkpointId: 9, created: true },
    });

    const { context, steps } = harness();
    const result = await runTool(
      "write_file",
      { path: "new.ts", content: "export const x = 1;" },
      context,
      WITH_FOLDER,
    );

    expect(calls[0].args).toEqual([
      "project-7",
      "new.ts",
      "export const x = 1;",
      "chat-1",
    ]);
    expect(steps[0].checkpointId).toBe(9);
    expect(result).toMatch(/Created/);
  });

  // A project write is one compact row with its diff, never a preview card.
  it("writes a new project file as one created row with its diff", async () => {
    stubFiles({
      write: { success: true, path: "p", checkpointId: 9, created: true, before: "", after: "a\nb" },
    });

    const { context, steps } = harness();
    await runTool("write_file", { path: "new.ts", content: "a\nb" }, context, WITH_FOLDER);

    expect(steps).toHaveLength(1);
    expect(steps[0]).toMatchObject({ type: "edit_file", isComplete: true, change: "created", before: "", after: "a\nb" });
    expect(steps[0].content).toContain("createdFile");
  });

  it("survives a build with no file bridge at all", async () => {
    vi.stubGlobal("window", { draggy: {} });

    const { context } = harness();
    const result = await runTool(
      "read_file",
      { path: "notes.md" },
      context,
      WITH_FOLDER,
    );

    expect(result).toMatch(/not available/);
  });

  it("asks the main process for repo_map and code_search in the turn's workspace", async () => {
    const calls: unknown[][] = [];
    vi.stubGlobal("window", {
      draggy: {
        repomap: {
          tool: async (...args: unknown[]) => {
            calls.push(args);
            return `TOOL RESULT (${String(args[1])}):\nsrc/a.ts:1 function useSession`;
          },
        },
      },
    });

    const { context } = harness();
    const map = await runTool("repo_map", { query: "session" }, context, WITH_FOLDER);
    const found = await runTool("code_search", { query: "session expiry" }, context, WITH_FOLDER);

    expect(map).toContain("src/a.ts:1 function useSession");
    expect(found).toContain("TOOL RESULT (code_search)");
    expect(calls).toEqual([
      ["project-7", "repo_map", { query: "session" }],
      ["project-7", "code_search", { query: "session expiry" }],
    ]);
  });

  it("says the repo map needs the desktop app without its bridge", async () => {
    vi.stubGlobal("window", { draggy: {} });

    const { context } = harness();
    const result = await runTool("repo_map", {}, context, WITH_FOLDER);

    expect(result).toBe("TOOL ERROR (repo_map): The repo map needs the desktop app.");
  });
});

const ROOT = "/project";

/** A file tool's step and result for the main process's answer, as `shared/fixtures/tools/file-steps.json` pins them;
 * core/crates/agent-tools/tests/file_steps.rs runs the same cases through the Rust file tools. */
export async function driveFileStep(input: {
  tool: string;
  args: Record<string, unknown>;
  reply: unknown;
  diagnostics?: string;
}) {
  const reply = JSON.parse(JSON.stringify(input.reply).replaceAll("{root}", ROOT));
  const calls = stubFiles({ read: reply, readLines: reply, write: reply, edit: reply });
  const report = input.diagnostics;
  if (report) window.draggy!.lsp = { check: async () => ({ report, covered: true, answered: true }) } as never;
  const { context, steps } = harness();
  const text = await runTool(input.tool, input.args, context, WITH_FOLDER);
  // What the tool asked the main process, without the workspace and chat it always sends.
  const [call] = calls;
  const asked = call?.args ?? [];
  const request = !call
    ? null
    : call.method === "read"
      ? { path: asked[1] }
      : call.method === "readLines"
        ? { path: asked[1], start: asked[2], count: asked[3] }
        : call.method === "write"
          ? { path: asked[1], contents: asked[2] }
          : { path: asked[1], find: asked[2], replace: asked[3], expected: asked[4] };
  const shown = steps.map((step) =>
    Object.fromEntries(
      Object.entries({
        type: step.type,
        content: step.content,
        isComplete: step.isComplete,
        filename: step.filename,
        filepath: step.filepath,
        lines: step.lines,
        fileContent: step.fileContent,
        change: step.change,
        checkpointId: step.checkpointId,
        before: step.before,
        after: step.after,
        reason: step.reason,
      }).filter(([, value]) => value !== undefined),
    ),
  );
  return JSON.parse(JSON.stringify({ request, steps: shown, text }).replaceAll(ROOT, "{root}"));
}

describe("file steps shared with the Rust tools", () => {
  it.each(fileSteps.cases.map((entry) => [entry.name, entry] as const))("%s", async (_name, entry) => {
    expect(await driveFileStep(entry.input as never)).toEqual(entry.expected);
  });
});

describe("language server answers shared with the Rust tools", () => {
  it.each(lspDiagnostics.cases.map((entry) => [entry.name, entry] as const))("%s", async (_name, entry) => {
    const { path, found } = entry.input;
    stubFiles({ edit: { success: true, path, checkpointId: 1, replaced: 1, before: "1", after: "2", bytes: 1 } });
    window.draggy!.lsp = { check: async () => ({ ...found, path }) } as never;
    const run = (tool: string, args: Record<string, unknown>) => runTool(tool, args, harness().context, WITH_FOLDER);
    const edited = await run("edit_file", { path, find: "1", replace: "2" });
    expect({
      tool: await run("lsp_diagnostics", { path }),
      edit: edited.replace(`TOOL RESULT (edit_file): Replaced 1 occurrence(s) in ${path}.`, ""),
    }).toEqual(entry.expected);
  });
});

describe("where the file tools act, shared with the Rust tools", () => {
  it.each(filePlaces.cases.map((entry) => [entry.name, entry] as const))("%s", async (_name, entry) => {
    const environment = entry.input.environment as ToolEnvironment;
    const offered = availableTools(environment).map((tool) => tool.name);
    const calls = stubFiles({ read: { success: true, path: "p", text: "" } });
    const { context } = harness();
    context.workspaceId = entry.input.workspaceId;
    context.chatId = entry.input.chatId;
    context.environment = environment;
    if (offered.length) await runTool("read_file", { path: "notes.txt" }, context, environment);
    const { tools, webOnly, workspace } = entry.expected;
    expect({ offered: offered.sort(), workspace: calls[0]?.args[0] ?? null }).toEqual({ offered: [...tools, ...webOnly].sort(), workspace });
  });
});
