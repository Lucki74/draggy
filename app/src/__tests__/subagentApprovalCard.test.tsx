// @vitest-environment jsdom
import { useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { CoreAgentEvent, CoreEventBody } from "../agent/coreBridge";
import { createTaskManager, type TaskHost, type TaskManager } from "../agent/taskManager";
import { createCoreTaskManager } from "../agent/coreTaskManager";
import type { AppSettings, ApprovalAnswer, ChatSession, MessageVersion, SearchStep } from "../types";
import AssistantTurn from "../chat/AssistantTurn";
import { forgetContextSize, forgetModelInfo } from "../llama";
import { registerTools, resetRegistry } from "../tools/registry";
import { registerSubagentTools } from "../tools/subagent";
import { resetTailNotesForTests } from "../agent/agentLoop";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

/** A subagent's approval card is answered from the child's own view, as the main chat answers its own, and the
 * child's turn goes on with that answer, under both agent runtimes. */

const MODEL = "subagent-approval-model";
const TASK = "Build it";
const SETTINGS = { subagents: true, subagentConcurrency: 2, customInstructions: [], hooks: [], hookTrust: {}, effort: "medium", webMode: "off", fitContext: 8192, compactLimit: null, fixedContextSize: null } as unknown as AppSettings;
const translate = (key: string) => key;

let fake: FakeApi;
/** The chat's task manager, stopped after each test so a child left waiting does not hold the subagent slot. */
let manager: TaskManager | null = null;
let stopListening: (() => void) | undefined;

beforeEach(() => {
  fake = installFakeDraggyApi();
  resetTailNotesForTests();
  resetRegistry();
  registerSubagentTools();
  forgetModelInfo(MODEL);
  forgetContextSize(MODEL);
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

/** A chat the real task manager of each runtime runs, with its last reply drawn by the chat's own turn component.
 * Under "core" Rust writes the chat, so the window shows each write as it arrives. */
function startChat(agentRuntime: "web" | "core") {
  const sessions = new Map<string, ChatSession>();
  const listeners = new Set<() => void>();
  const changed = () => listeners.forEach((listener) => listener());
  const settings = { ...SETTINGS, agentRuntime };
  const host: TaskHost = {
    getModel: () => MODEL,
    getSettings: () => settings,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false, hasFolder: true, canRunCommands: true, commandSandbox: "vm" }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "ask" as const, grants: [{ tool: "run_subagent" }] }),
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
        onApproval={chat.answerApproval}
        totalVersions={1}
        currentVersionIndex={0}
        t={translate}
      />
    );
  }
  render(<Reply />);
  chat.send("chat-1", "Build the project");
  return { sessions };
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

/** Opens the child's own view from its row and answers the card waiting there, by click or by its number key. */
async function answerInChildView(answer: ApprovalAnswer, by: "click" | "key") {
  fireEvent.click(await screen.findByRole("button", { name: "subagentOpenChat" }));
  const dialog = screen.getByRole("dialog", { name: TASK });
  const card = await within(dialog).findByRole("group", { name: "approvalNeeded" });
  const choices = within(card).getAllByRole("button");
  const choice = answer === "no" ? choices.at(-1)! : within(card).getByRole("button", { name: "allowOnce" });
  if (by === "click") fireEvent.click(choice);
  // The key goes where the person's focus is, inside the dialog, and has to get past it.
  else fireEvent.keyDown(document.activeElement ?? document.body, { key: choice.getAttribute("aria-keyshortcuts") });
}

/** The child's step as the chat keeps it. */
const childRun = (sessions: Map<string, ChatSession>) =>
  sessions.get("chat-1")?.messages.at(-1)?.steps?.find((step: SearchStep) => step.type === "subagent")?.subagent;

describe("a subagent's approval card under the web runtime", () => {
  /** The scripted model: the parent hands the build to a child, the child asks to run it, then each reports back. */
  function scriptModel(ran: string[]) {
    (window as unknown as { draggy: Record<string, unknown> }).draggy.gguf = {
      status: async () => ({ running: true, model: MODEL, contextSize: 32768 }),
      start: async () => ({ success: true }),
      listModels: async () => [{ filename: MODEL, contextLength: 32768, blockCount: 32, architecture: "gguf", fileType: 0, capabilities: ["tools"] }],
      onProgress: () => () => undefined,
    };
    registerTools([
      {
        name: "run_command",
        group: "shell",
        description: "Runs a command.",
        parameters: { command: { type: "string", description: "command" } },
        required: ["command"],
        usage: "run_command(command)",
        annotations: { executes: true },
        run: async (args) => {
          ran.push(String(args.command));
          return "TOOL RESULT (run_command): built";
        },
      },
    ]);
    const passes = { parent: 0, child: 0 };
    vi.stubGlobal(
      "fetch",
      vi.fn(async (url: string, init?: RequestInit) => {
        // Token counts fall back to an estimate.
        if (url !== "draggy-ai://chat") return new Response("", { status: 404 });
        const body = JSON.parse(String(init?.body)) as { messages: { role: string; content: string }[] };
        const child = body.messages.some((message) => message.role === "user" && message.content.startsWith(TASK));
        const pass = child ? passes.child++ : passes.parent++;
        const call = (name: string, args: Record<string, unknown>) => ({ toolCall: { name, arguments: args } });
        if (child) {
          if (pass === 0) return sse(call("run_command", { command: "make build" }));
          const told = JSON.stringify(body.messages);
          return sse({ content: told.includes("built") ? "Child: it built." : "Child: not run." });
        }
        if (pass === 0) return sse(call("run_subagent", { task: TASK, label: TASK, tools: "shell", allow_edits: true }));
        return sse({ content: "Parent done." });
      }),
    );
  }

  it.each([
    ["once", "click", ["make build"], "Child: it built."],
    ["no", "click", [], "Child: not run."],
    ["once", "key", ["make build"], "Child: it built."],
    ["no", "key", [], "Child: not run."],
  ] as const)("answers %s by %s from the child's view and the child goes on with it", async (answer, by, expected, reply) => {
    const ran: string[] = [];
    scriptModel(ran);
    const { sessions } = startChat("web");
    await answerInChildView(answer, by);
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false), { timeout: 5000 });
    expect(ran).toEqual(expected);
    const run = childRun(sessions);
    expect(run?.steps.find((step) => step.type === "approval")?.answer).toBe(answer);
    expect(run?.reply ?? run?.summary).toContain(reply);
    expect(sessions.get("chat-1")?.messages.at(-1)?.content.trim()).toBe("Parent done.");
  });
});

describe("a subagent's approval card under the core runtime", () => {
  const STEP = "run-1-3";
  const APPROVAL = "run-1-sub-run-1-2";
  const pending: SearchStep = {
    id: APPROVAL,
    type: "approval",
    content: "approvalNeeded",
    isComplete: false,
    approval: { id: APPROVAL, tool: "run_command", target: "make build", reason: "It runs a command.", kind: "command", allows: ["make"] },
  } as SearchStep;
  const card = {
    type: "steps",
    steps: [{ id: STEP, type: "subagent", content: TASK, isComplete: false, subagent: { task: TASK, label: TASK, status: "running", readOnly: false, toolCount: 1, steps: [pending] } }],
  } as CoreEventBody;

  it.each([
    ["once", "click"],
    ["no", "click"],
    ["once", "key"],
    ["no", "key"],
  ] as const)("answers %s by %s from the child's view, and the answer reaches the Rust turn under the child's id", async (answer, by) => {
    startChat("core");
    await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "task" && call.payload.type === "send")).toBe(true));
    // Rust's task manager writes the person's message and the reply it runs, then each write of the turn.
    const reply = { id: "r1", role: "assistant" as const, content: "" };
    const stored = { id: "chat-1", title: "chat-1", messages: [{ id: "u1", role: "user" as const, content: "Build the project" }, reply], updatedAt: 0, isGenerating: true };
    act(() => fake.chatState.emit({ chatId: "chat-1", revision: 1, session: stored }));
    const emit = (event: CoreEventBody, revision?: number) =>
      act(() => fake.agentEvents.emit({ ...event, runId: "run-1", chatId: "chat-1", ...(revision ? { revision, messageId: reply.id } : {}) } as CoreAgentEvent));
    // Rust shows the child's card on the parent's step, then asks under the child's own step id.
    emit(card, 2);
    emit({ type: "approval", id: APPROVAL, tool: "run_command", target: "make build", reason: "It runs a command." } as CoreEventBody);
    await answerInChildView(answer, by);
    await vi.waitFor(() => expect(fake.agentCalls.filter((call) => call.channel === "approve").map((call) => call.payload)).toEqual([{ approvalId: APPROVAL, kind: "tool", answer }]));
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
