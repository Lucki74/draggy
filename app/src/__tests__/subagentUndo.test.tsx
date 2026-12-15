// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { CoreAgentEvent } from "../agent/coreBridge";
import { createCoreTaskManager } from "../agent/coreTaskManager";
import { createTaskManager, type TaskHost, type TaskManager } from "../agent/taskManager";
import type { AppSettings, ChatSession, MessageVersion, SearchStep } from "../types";
import AssistantTurn from "../chat/AssistantTurn";
import { forgetContextSize, forgetModelInfo } from "../llama";
import { registerTools, resetRegistry } from "../tools/registry";
import { registerSubagentTools } from "../tools/subagent";
import { FILE_TOOLS } from "../tools/files";
import { resetTailNotesForTests } from "../agent/agentLoop";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

/** Undo on a file a subagent wrote works from the child's own view, as it does on a file the main chat wrote. */

const MODEL = "subagent-undo-model";
const TASK = "Write the notes";
const CHECKPOINT = 42;
const SETTINGS = { subagents: true, subagentConcurrency: 2, customInstructions: [], hooks: [], hookTrust: {}, effort: "medium", webMode: "off", fitContext: 8192, compactLimit: null, fixedContextSize: null, agentRuntime: "web" } as unknown as AppSettings;
const translate = (key: string) => key;

/** Written by `a_subagent_s_write_reads_as_the_window_expects` in `src-tauri/src/agent/tests.rs`. */
const RECORDING = path.resolve(import.meta.dirname, "../../../shared/fixtures/agentevents/subagent-write.json");
const recorded = (JSON.parse(fs.readFileSync(RECORDING, "utf8")) as { cases: { expected: CoreAgentEvent[] }[] }).cases[0].expected;
/** Written by `a_subagent_s_write_is_saved_with_its_checkpoint` in `src-tauri/src/agent/chats/tests.rs`. */
const SAVED = path.resolve(import.meta.dirname, "../../../shared/fixtures/agentevents/subagent-write-saved.json");
const saved = (JSON.parse(fs.readFileSync(SAVED, "utf8")) as { cases: { expected: MessageVersion & { id: string; role: "assistant" } }[] }).cases[0].expected;

let fake: FakeApi;
let manager: TaskManager | null = null;
let stopListening: (() => void) | undefined;
let revert: ReturnType<typeof vi.fn>;

beforeEach(() => {
  fake = installFakeDraggyApi();
  resetTailNotesForTests();
  resetRegistry();
  registerSubagentTools();
  registerTools(FILE_TOOLS);
  forgetModelInfo(MODEL);
  forgetContextSize(MODEL);
  const draggy = (window as unknown as { draggy: Record<string, Record<string, unknown>> }).draggy;
  draggy.gguf = {
    status: async () => ({ running: true, model: MODEL, contextSize: 32768 }),
    start: async () => ({ success: true }),
    listModels: async () => [{ filename: MODEL, contextLength: 32768, blockCount: 32, architecture: "gguf", fileType: 0, capabilities: ["tools"] }],
    onProgress: () => () => undefined,
  };
  revert = vi.fn(async () => ({ success: true }));
  draggy.files.write = async (_workspace: string, path: string) => ({ success: true, path: `/project/${path}`, created: true, checkpointId: CHECKPOINT });
  draggy.files.revert = revert;
  draggy.files.read = async () => ({ success: false, error: "not found" });
});

afterEach(async () => {
  manager?.stopAll();
  await vi.waitFor(() => expect(manager?.running() ?? []).toEqual([]));
  manager = null;
  stopListening?.();
  stopListening = undefined;
  cleanup();
  clearFakeDraggyApi();
  vi.unstubAllGlobals();
});

/** The scripted model: `writer` writes notes.md and then reports; the parent hands the work to a child when asked. */
function scriptModel(writer: "parent" | "child") {
  const passes = { parent: 0, child: 0 };
  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string, init?: RequestInit) => {
      // Token counts fall back to an estimate.
      if (url !== "draggy-ai://chat") return new Response("", { status: 404 });
      const body = JSON.parse(String(init?.body)) as { messages: { role: string; content: string }[] };
      const child = body.messages.some((message) => message.role === "user" && message.content.startsWith(TASK));
      const pass = child ? passes.child++ : passes.parent++;
      const call = (name: string, args: Record<string, unknown>) => sse({ toolCall: { name, arguments: args } });
      if (pass === 0 && (child || writer === "parent")) return call("write_file", { path: "notes.md", content: "notes\n" });
      if (pass === 0) return call("run_subagent", { task: TASK, label: TASK, tools: "files", allow_edits: true });
      return sse({ content: child ? "Child: wrote it." : "Parent done." });
    }),
  );
}

/** A chat the real task manager of each runtime runs, its last reply drawn by the chat's own turn component with the
 * app's undo. Under "core" Rust writes the chat, so the window shows each write as it arrives. */
function startChat(agentRuntime: "web" | "core") {
  const settings = { ...SETTINGS, agentRuntime };
  const sessions = new Map<string, ChatSession>();
  const listeners = new Set<() => void>();
  const changed = () => listeners.forEach((listener) => listener());
  const host: TaskHost = {
    getModel: () => MODEL,
    getSettings: () => settings,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false, hasFolder: true, canRunCommands: true, commandSandbox: "vm", projectRoot: "/project" }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "ask" as const, grants: [{ tool: "run_subagent" }, { tool: "write_file" }] }),
    onGrant: () => undefined,
    getSession: (chatId) => sessions.get(chatId),
    addSession: (session) => {
      sessions.set(session.id, session);
      changed();
    },
    updateSession: (chatId, updater) => {
      const session = sessions.get(chatId);
      if (session) sessions.set(chatId, updater(session));
      changed();
    },
    patchActiveMessage: (chatId, patch: Partial<MessageVersion>) => {
      const session = sessions.get(chatId);
      if (!session || session.messages.length === 0) return;
      const messages = session.messages.slice();
      messages[messages.length - 1] = { ...messages[messages.length - 1], ...patch };
      sessions.set(chatId, { ...session, messages });
      changed();
    },
    t: translate,
  };
  sessions.set("chat-1", { id: "chat-1", title: "chat-1", messages: [], updatedAt: 0, isGenerating: false });
  const chat = agentRuntime === "web" ? createTaskManager(host) : coreManager(host, sessions, changed);
  manager = chat;
  // As the app's own undo does: the file goes back, and only a success marks the row.
  const onRevert = async (checkpointId: number) => Boolean((await window.draggy?.files?.revert(checkpointId))?.success);

  function Reply() {
    const session = useSyncExternalStore(
      (listener) => {
        listeners.add(listener);
        return () => void listeners.delete(listener);
      },
      () => sessions.get("chat-1"),
    );
    const reply = session?.messages.at(-1);
    if (!reply || reply.role !== "assistant") return null;
    return (
      <AssistantTurn
        msg={reply}
        displayMsg={reply}
        idx={1}
        text={reply.content}
        steps={reply.steps ?? []}
        live={Boolean(session?.isGenerating)}
        isGenerating={Boolean(session?.isGenerating)}
        isLast
        onRegenerate={() => undefined}
        onSwitchVersion={() => undefined}
        copiedIndex={null}
        copyToClipboard={() => undefined}
        settings={settings}
        onRevert={onRevert}
        totalVersions={1}
        currentVersionIndex={0}
        t={translate}
      />
    );
  }
  render(<Reply />);
  chat.send("chat-1", "Get the notes done");
  return { sessions };
}

/** A chat the web runtime runs to its end. */
async function runChat() {
  const { sessions } = startChat("web");
  await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false), { timeout: 5000 });
}

function coreManager(host: TaskHost, sessions: Map<string, ChatSession>, changed: () => void) {
  const chat = createCoreTaskManager(host, {
    applyStored: (event) => {
      if (event.session) sessions.set(event.chatId, event.session);
      changed();
    },
    applyTurnPatch: (event) => {
      const session = sessions.get(event.chatId);
      if (!session || (event.type !== "steps" && event.type !== "patch")) return;
      const messages = session.messages.map((message) => (message.id === event.messageId ? { ...message, steps: event.steps } : message));
      sessions.set(event.chatId, { ...session, messages });
      changed();
    },
    onSaveFailed: () => undefined,
    onNotRead: () => undefined,
  });
  stopListening = chat.start?.();
  chat.configure(host);
  return chat;
}

/** The recorded run played as Rust sends it: the chat it saved, then each event, a write into the reply carrying the
 * chat's revision and the reply's id as the owner sends it. Returns the checkpoint on the child's row as Rust wrote it. */
async function playRecordedRun() {
  await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "task" && call.payload.type === "send")).toBe(true));
  const reply = { id: "r1", role: "assistant" as const, content: "" };
  const user = { id: "u1", role: "user" as const, content: "Get the notes done" };
  act(() => fake.chatState.emit({ chatId: "chat-1", revision: 1, session: { id: "chat-1", title: "chat-1", messages: [user, reply], updatedAt: 0, isGenerating: true } }));
  let revision = 1;
  for (const event of recorded) {
    const write = event.type === "steps" ? { revision: ++revision, messageId: reply.id } : {};
    act(() => fake.agentEvents.emit({ ...event, ...write } as CoreAgentEvent));
  }
  const steps = (recorded.filter((event) => event.type === "steps").at(-1) as { steps: SearchStep[] }).steps;
  return steps.find((step) => step.type === "subagent")?.subagent?.steps.find((step) => step.type === "edit_file")?.checkpointId;
}

/** Opens the finished reply's folded work in `scope`. */
function unfold(scope: HTMLElement) {
  fireEvent.click(within(within(scope).getByTestId("process-fold")).getAllByRole("button")[0]);
}

/** Clicks Undo in `scope` and waits for the row to read as undone. */
async function undoIn(scope: HTMLElement) {
  unfold(scope);
  fireEvent.click(await within(scope).findByRole("button", { name: "undoChange" }));
  await within(scope).findByRole("button", { name: "changeUndone" });
}

describe("undo on a file write", () => {
  it("puts back a subagent's write from the child's own view", async () => {
    scriptModel("child");
    await runChat();
    unfold(document.body);
    fireEvent.click(await screen.findByRole("button", { name: "subagentOpenChat" }));
    await undoIn(screen.getByRole("dialog", { name: TASK }));
    expect(revert.mock.calls).toEqual([[CHECKPOINT]]);
  });

  it("puts back a subagent's write from the child's own view after the turn under the core runtime", async () => {
    startChat("core");
    await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "task" && call.payload.type === "send")).toBe(true));
    // The chat as the Rust owner saved it once the turn ended.
    const user = { id: "u1", role: "user" as const, content: "Get the notes done" };
    act(() => fake.chatState.emit({ chatId: "chat-1", revision: 1, session: { id: "chat-1", title: "chat-1", messages: [user, saved], updatedAt: 0, isGenerating: false } }));
    const checkpoint = saved.steps?.find((step) => step.type === "subagent")?.subagent?.steps.find((step) => step.type === "edit_file")?.checkpointId;
    expect(checkpoint).toEqual(expect.any(Number));
    unfold(document.body);
    fireEvent.click(await screen.findByRole("button", { name: "subagentOpenChat" }));
    await undoIn(screen.getByRole("dialog", { name: TASK }));
    expect(revert.mock.calls).toEqual([[checkpoint]]);
  });

  it("shows a subagent's write as undone in the child's own view once its checkpoint is gone", async () => {
    const draggy = (window as unknown as { draggy: Record<string, Record<string, unknown>> }).draggy;
    draggy.files.checkpointStatus = async () => ({ success: true, states: [] });
    startChat("core");
    await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "task" && call.payload.type === "send")).toBe(true));
    const user = { id: "u1", role: "user" as const, content: "Get the notes done" };
    act(() => fake.chatState.emit({ chatId: "chat-1", revision: 1, session: { id: "chat-1", title: "chat-1", messages: [user, saved], updatedAt: 0, isGenerating: false } }));
    unfold(document.body);
    fireEvent.click(await screen.findByRole("button", { name: "subagentOpenChat" }));
    const child = screen.getByRole("dialog", { name: TASK });
    unfold(child);
    expect((await within(child).findByRole("button", { name: "changeUndone" }) as HTMLButtonElement).disabled).toBe(true);
    expect(revert).not.toHaveBeenCalled();
  });

  it("puts back a subagent's write from the child's own view while the turn runs under the core runtime", async () => {
    startChat("core");
    const checkpoint = await playRecordedRun();
    expect(checkpoint).toEqual(expect.any(Number));
    // The reply is still Rust's to finish, so its work shows unfolded, as in the approval card's test.
    fireEvent.click(await screen.findByRole("button", { name: "subagentOpenChat" }));
    await undoIn(screen.getByRole("dialog", { name: TASK }));
    expect(revert.mock.calls).toEqual([[checkpoint]]);
  });

  it("puts back the main chat's own write", async () => {
    scriptModel("parent");
    await runChat();
    await undoIn(document.body);
    expect(revert.mock.calls).toEqual([[CHECKPOINT]]);
  });
});

interface Pass {
  content?: string;
  toolCall?: { name: string; arguments: Record<string, unknown> };
}

/** One scripted pass in llama-server's SSE shape. */
function sse(pass: Pass): Response {
  const usage = { usage: { prompt_tokens: 10, completion_tokens: 5 }, timings: { predicted_ms: 100, predicted_n: 5, prompt_ms: 10, prompt_n: 10 } };
  const chunks: unknown[] = pass.toolCall
    ? [{ choices: [{ delta: { tool_calls: [{ index: 0, id: "call_0", function: { name: pass.toolCall.name, arguments: JSON.stringify(pass.toolCall.arguments) } }] }, finish_reason: "tool_calls" }], ...usage }]
    : [{ choices: [{ delta: { content: pass.content ?? "" }, finish_reason: null }] }, { choices: [{ delta: {}, finish_reason: "stop" }], ...usage }];
  const text = [...chunks.map((chunk) => `data: ${JSON.stringify(chunk)}\n\n`), "data: [DONE]\n\n"].join("");
  return new Response(text, { status: 200 });
}
