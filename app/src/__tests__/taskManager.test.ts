import { beforeEach, describe, expect, it, vi } from "vitest";
import { contextSizeFor, forgetContextSize } from "../llama";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { AppSettings, ChatSession, MessageVersion } from "../types";
import type { Grant } from "../agent/permissions";
import type { AgentTurn } from "../chat/agentPolicy";

/** Turns belong to conversations, not the screen: two chats can generate at once, a turn survives
 * looking away, and stopping one spares the other. */

const pending = vi.hoisted(() => {
  const turns: {
    request: AgentRequest;
    host: AgentHost;
    resolve: (result: AgentResult) => void;
    reject: (error: Error) => void;
  }[] = [];
  return turns;
});

vi.mock("../agent/agentLoop", () => ({
  KEEP_ALIVE: "30m",
  runAgentTurn: (request: AgentRequest, host: AgentHost) =>
    new Promise<AgentResult>((resolve, reject) => {
      pending.push({ request, host, resolve, reject });
    }),
}));

const sent = vi.hoisted(() => [] as { data: Record<string, unknown>; cid?: string }[]);

vi.mock("../logger", async (original) => {
  const real = await original<typeof import("../logger")>();
  return {
    ...real,
    logRendererEvent: (scope: string, level: string, msg: string, data?: Record<string, unknown>, cid?: string) => {
      if (msg === "turn sent") sent.push({ data: data ?? {}, cid });
      return (real.logRendererEvent as (...args: unknown[]) => unknown)(scope, level, msg, data, cid);
    },
  };
});

const { createTaskManager } = await import("../agent/taskManager");
import { MAX_VERSIONS } from "../agent/turnHistory";
import type { MetricRow, ProviderInstance } from "../types";
import type { PriceTable } from "../stats/cost";
import { createTurnPricer } from "../stats/pricing";
import { NO_LIMITS, checkBudget } from "../stats/budget";
import { budgetStop, budgetVerdict, type BudgetStop } from "../stats/budgetGuard";
import { translate } from "../i18n";
import type { TaskHost } from "../agent/taskManager";
import type { CommandSandbox } from "../tools/registry";

const settings = { customInstructions: [] } as unknown as AppSettings;

function finished(): AgentResult {
  return {
    steps: [],
    textContent: "done",
    content: "done",
    exhausted: false,
    outOfContext: false,
  } as unknown as AgentResult;
}

function createHost(workspaceId = "default") {
  const sessions = new Map<string, ChatSession>();
  const granted: Grant[] = [];

  const host: TaskHost = {
    getModel: () => "qwen3:8b",
    getSettings: () => settings,
    getEnvironment: () => ({
      webMode: "off",
      codeExecution: false,
      libraryReady: false,
    }),
    getWorkspaceId: () => workspaceId,
    getPermission: () => ({ mode: "auto" as const, grants: [] }),
    onGrant: (grant) => granted.push(grant),
    getSession: (chatId) => sessions.get(chatId),
    addSession: (session) => sessions.set(session.id, session),
    updateSession: (chatId, updater) => {
      const session = sessions.get(chatId);
      if (session) sessions.set(chatId, updater(session));
    },
    patchActiveMessage: (chatId, patch: Partial<MessageVersion>) => {
      const session = sessions.get(chatId);
      if (!session || session.messages.length === 0) return;

      const messages = session.messages.slice();
      const last = messages[messages.length - 1];
      messages[messages.length - 1] = { ...last, ...patch };
      sessions.set(chatId, { ...session, messages });
    },
    t: (key) => key,
  };

  return { sessions, granted, host };
}

function seed(sessions: Map<string, ChatSession>, id: string): ChatSession {
  const session: ChatSession = {
    id,
    title: id,
    messages: [],
    updatedAt: 0,
    isGenerating: false,
  };
  sessions.set(id, session);
  return session;
}

describe("the task manager", () => {
  beforeEach(() => {
    pending.length = 0;
  });

  it("names the turn a retry follows so the log can chain them", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    sent.length = 0;

    manager.send("chat-1", "question");
    pending[0].reject(new Error("boom"));
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    manager.regenerate("chat-1");

    expect(sent).toHaveLength(2);
    expect(sent[0].data.after).toBeUndefined();
    expect(sent[1].data.retry).toBe(true);
    expect(sent[1].data.after).toBe(sent[0].cid);
  });

  it("resumes an interrupted research run in a turn of its own, once", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.resumeResearch("chat-r", "run-7", "Resume the research on: Q");
    manager.resumeResearch("chat-r", "run-7", "Resume the research on: Q");

    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(pending[0].request.resumeResearchRunId).toBe("run-7");
    expect(sessions.get("chat-r")?.messages[0]).toMatchObject({ role: "user", content: "Resume the research on: Q" });
    pending[0].resolve(finished());
  });

  it("lets the host look again at what the next turn depends on when a turn starts", () => {
    const { host } = createHost();
    const started: number[] = [];
    host.onTurnStart = () => started.push(pending.length);
    const manager = createTaskManager(host);

    manager.send("chat-1", "hello");

    expect(started).toEqual([0]);
    expect(pending).toHaveLength(1);
  });

  it("starts a turn only once it knows where commands run, read for the turn's own permission mode", async () => {
    const { host } = createHost();
    const asked: boolean[] = [];
    let answer: (place: CommandSandbox | undefined) => void = () => {};
    host.commandPlace = (yolo) => {
      asked.push(yolo);
      return new Promise((resolve) => {
        answer = resolve;
      });
    };
    const manager = createTaskManager(host);
    // A routine in Ask first, while the chat on screen is in YOLO.
    manager.setChatContext("chat-1", {
      workspaceId: "default",
      environment: { ...host.getEnvironment(), commandSandbox: "host" },
      permission: { mode: "ask", grants: [] },
    });

    manager.send("chat-1", "question");
    await Promise.resolve();
    expect(pending).toHaveLength(0);
    answer("notSetUp");
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(asked).toEqual([false]);
    expect(pending[0].request.environment.commandSandbox).toBe("notSetUp");
  });

  it("reads where commands run for an agent's narrowed mode, not the chat's", async () => {
    const { host } = createHost();
    const asked: boolean[] = [];
    host.commandPlace = async (yolo) => {
      asked.push(yolo);
      return yolo ? "host" : "vm";
    };
    const manager = createTaskManager(host);
    manager.setChatContext("chat-1", { workspaceId: "default", environment: host.getEnvironment(), permission: { mode: "auto", grants: [] } });

    manager.send("chat-1", "question", undefined, undefined, { id: "careful", permissions: "ask", errors: [] });
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(asked).toEqual([false]);
    expect(pending[0].request.environment.commandSandbox).toBe("vm");
  });

  it("tells a running turn the mode of its own project, and leaves a routine in its own", () => {
    let project = "a";
    let mode: "auto" | "plan" | "ask" = "auto";
    const { host } = createHost();
    const live: TaskHost = { ...host, getWorkspaceId: () => project, getPermission: () => ({ mode, grants: [] }) };
    const manager = createTaskManager(live);
    const show = (next: string, to: typeof mode) => {
      [project, mode] = [next, to];
      manager.configure(live);
    };
    show("a", "auto");
    manager.send("chat-1", "question");
    manager.setChatContext("routine", { permission: { mode: "auto", grants: [] } });
    manager.send("routine", "question");

    show("b", "plan");
    expect(pending[0].host.permissionMode?.()).toBe("auto");
    show("a", "ask");
    expect(pending[0].host.permissionMode?.()).toBe("ask");
    expect(pending[1].host.permissionMode).toBeUndefined();
  });

  it("stops a turn still waiting to learn where commands run", async () => {
    const { host } = createHost();
    host.commandPlace = () => new Promise(() => {});
    const manager = createTaskManager(host);

    vi.useFakeTimers();
    try {
      manager.send("chat-1", "first");
      await vi.advanceTimersByTimeAsync(10);
      manager.stop("chat-1");
      host.commandPlace = async () => "vm";
      // The stopped turn has let go, so the next one does not wait out the grace period for it.
      manager.send("chat-1", "second");
      await vi.advanceTimersByTimeAsync(10);
      expect(pending).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("goes on without command tools when the place never arrives, and asks again next turn", async () => {
    const { host } = createHost();
    let asks = 0;
    host.commandPlace = () => {
      asks++;
      return new Promise(() => {});
    };
    const manager = createTaskManager(host);

    vi.useFakeTimers();
    try {
      manager.send("chat-1", "first");
      await vi.advanceTimersByTimeAsync(1000);
      expect(pending).toHaveLength(0);
      await vi.advanceTimersByTimeAsync(5000);
      expect(pending).toHaveLength(1);
      expect(pending[0].request.environment.commandSandbox).toBeUndefined();

      pending[0].resolve(finished());
      await vi.advanceTimersByTimeAsync(10);
      manager.send("chat-1", "second");
      await vi.advanceTimersByTimeAsync(10);
      expect(asks).toBe(2);
    } finally {
      vi.useRealTimers();
    }
  });

  it("starts a conversation the first message arrives for", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "hello");

    expect(sessions.get("chat-1")).toBeTruthy();
    expect(sessions.get("chat-1")?.isGenerating).toBe(true);
    expect(pending).toHaveLength(1);
  });

  it("starts it in the workspace that is open", () => {
    const { sessions, host } = createHost("project-7");
    const manager = createTaskManager(host);

    manager.send("chat-1", "hello");

    expect(sessions.get("chat-1")?.workspaceId).toBe("project-7");
  });

  it("rewinds only while no turn runs, to a blank stopped reply the next send follows", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    manager.send("chat-1", "question");
    expect(manager.rewindTo("chat-1", 0)).toBe(false);
    pending[0].resolve(finished());
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    const answered = sessions.get("chat-1")!.messages[1];
    expect(manager.rewindTo("chat-1", 0)).toBe(true);
    const [question, reply] = sessions.get("chat-1")!.messages;
    expect(question.versions).toBeUndefined();
    expect(reply).toMatchObject({ id: answered.id, role: "assistant", content: "", stopped: true });
    expect(reply.versions).toHaveLength(1);
    expect(reply.versions?.[0]).toMatchObject({ textContent: answered.textContent, steps: answered.steps });

    expect(manager.rewindTo("chat-1", 0)).toBe(true);
    expect(sessions.get("chat-1")!.messages[1].versions).toHaveLength(1);

    manager.send("chat-1", "again");
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].request.messages.map((message) => message.role)).toEqual(["user", "assistant", "user"]);
  });

  it("refuses an edit while a turn runs, since saving an edit rewinds", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    manager.send("chat-1", "question");
    const during = sessions.get("chat-1")!.messages;
    expect(manager.editMessage("chat-1", 0, "better question")).toBe(false);
    expect(sessions.get("chat-1")!.messages).toBe(during);
    expect(pending).toHaveLength(1);
    pending[0].resolve(finished());
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    expect(manager.editMessage("chat-1", 0, "better question")).toBe(true);
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(sessions.get("chat-1")!.messages[0]).toMatchObject({ content: "better question" });
    expect(sessions.get("chat-1")!.messages[0].versions?.[0]).toMatchObject({ content: "question" });
  });

  it("refuses a rewind that would drop the reply's oldest version", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    const session = seed(sessions, "chat-1");
    const versions = Array.from({ length: MAX_VERSIONS }, (_, at) => ({ content: `v${at}` }));
    session.messages = [{ id: "u", role: "user", content: "q" }, { id: "a", role: "assistant", content: "a", versions }];

    expect(manager.rewindTo("chat-1", 0)).toBe(false);
    expect(sessions.get("chat-1")!.messages[1].versions).toHaveLength(MAX_VERSIONS);
  });

  it("holds a second conversation in a chat of its own until the first one's turn ends", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager({ ...host, oneTurnAtATime: true });

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");

    expect(manager.running()).toEqual(["chat-1"]);
    expect(manager.queues()["chat-2"]).toBeUndefined();
    expect(sessions.get("chat-2")?.messages.map((m) => m.role)).toEqual(["user", "assistant"]);

    pending[pending.length - 1].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-2"]));
    expect(sessions.get("chat-2")?.isGenerating).toBe(true);
    expect(sessions.get("chat-2")?.messages.filter((m) => m.role === "user")).toHaveLength(1);
  });

  it("lets the chat that waited go before the finished chat's own queue", async () => {
    const { host } = createHost();
    const manager = createTaskManager({ ...host, oneTurnAtATime: true });

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "follow-up");
    manager.send("chat-2", "second");

    pending[pending.length - 1].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-2"]));

    pending[pending.length - 1].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-1"]));
  });

  it("keeps a follow-up queued while another project is on screen and sends it in its own project", async () => {
    let onScreen = "project-a";
    const { sessions, host } = createHost();
    const live: TaskHost = { ...host, getWorkspaceId: () => onScreen };
    const manager = createTaskManager(live);

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "follow-up");
    onScreen = "project-b";
    pending[0].resolve(finished());
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(pending).toHaveLength(1);
    expect(manager.queues()["chat-1"].map((item) => item.content)).toEqual(["follow-up"]);

    onScreen = "project-a";
    manager.configure(live);
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].request.workspaceId).toBe("project-a");
    expect(manager.queues()["chat-1"] ?? []).toEqual([]);
  });

  it("holds a parked message of a chat whose project is no longer on screen", async () => {
    let onScreen = "project-a";
    const { sessions, host } = createHost();
    const live: TaskHost = { ...host, getWorkspaceId: () => onScreen, oneTurnAtATime: true };
    const manager = createTaskManager(live);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");
    onScreen = "project-b";
    pending[0].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual([]));
    expect(pending).toHaveLength(1);

    onScreen = "project-a";
    manager.configure(live);
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-2"]));
    expect(sessions.get("chat-2")?.messages.filter((m) => m.role === "user")).toHaveLength(1);
  });

  it("takes the instructions of the chat's own project, whatever project is on screen", async () => {
    const { host, sessions } = createHost("on-screen");
    host.getProjectInstructions = (workspaceId) => ({ "on-screen": "Of the one on screen", thesis: "Of the thesis" })[workspaceId];
    const manager = createTaskManager(host);
    manager.setChatContext("routine", { workspaceId: "thesis", unattended: true });
    manager.setChatContext("plain", { workspaceId: "default", unattended: true });
    sessions.set("here", { ...seed(sessions, "here"), workspaceId: "on-screen" });
    for (const id of ["routine", "plain", "here"]) manager.send(id, "hello");

    await vi.waitFor(() => expect(pending).toHaveLength(3));
    const told = Object.fromEntries(pending.map(({ request }) => [request.chatId, request.settings.projectInstructions]));
    expect(told).toEqual({ routine: "Of the thesis", plain: undefined, here: "Of the one on screen" });
  });

  it("does not bring back a deleted chat to send its queued message", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager({ ...host, oneTurnAtATime: true });

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "follow-up");
    manager.send("chat-2", "second");
    pending[0].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-2"]));

    manager.forget("chat-1");
    sessions.delete("chat-1");
    expect(manager.queues()["chat-1"]).toBeUndefined();

    pending[1].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual([]));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(pending).toHaveLength(2);
    expect(sessions.has("chat-1")).toBe(false);
  });

  it("drops the queue of a chat deleted outside the task manager instead of sending into it", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager({ ...host, oneTurnAtATime: true });

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "follow-up");
    manager.send("chat-2", "second");
    pending[0].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-2"]));

    manager.stop("chat-1");
    sessions.delete("chat-1");
    pending[1].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual([]));
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(pending).toHaveLength(2);
    expect(sessions.has("chat-1")).toBe(false);
    expect(manager.queues()["chat-1"]).toBeUndefined();
  });

  it("finishes a turn for a conversation that is no longer the one on screen", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");

    // Whatever the window is showing, the first turn is still its chat's.
    pending[0].resolve(finished());
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    expect(manager.isRunning("chat-1")).toBe(false);
    expect(manager.isRunning("chat-2")).toBe(true);
  });

  it("stops one conversation without touching the other", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");

    manager.stop("chat-1");

    expect(pending[0].request.signal.aborted).toBe(true);
    expect(pending[1].request.signal.aborted).toBe(false);
    expect(sessions.get("chat-1")?.isGenerating).toBe(false);
    expect(sessions.get("chat-2")?.isGenerating).toBe(true);
    expect(manager.running()).toEqual(["chat-2"]);
  });

  it("ignores a stopped turn that lands afterwards", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.stop("chat-1");

    // The loop notices the abort a moment later; nothing it says then counts.
    pending[0].reject(Object.assign(new Error("aborted"), { name: "AbortError" }));
    await vi.waitFor(() => expect(manager.running()).toEqual([]));

    const messages = sessions.get("chat-1")?.messages ?? [];
    expect(messages.some((m) => m.content.includes("aborted"))).toBe(false);
  });

  it("stops everything at once", () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");
    manager.stopAll();

    expect(pending.every((turn) => turn.request.signal.aborted)).toBe(true);
    expect(manager.running()).toEqual([]);
  });

  it("marks every reply it cuts off as stopped, with what it had written", () => {
    const { host, sessions } = createHost();
    const manager = createTaskManager(host);
    manager.send("chat-1", "first");
    manager.send("chat-2", "second");
    pending[0].host.onSteps([{ id: "s", type: "text", content: "One two", isComplete: false }]);

    manager.stopAll();

    for (const chat of ["chat-1", "chat-2"]) {
      expect(sessions.get(chat)).toMatchObject({ isGenerating: false });
      expect(sessions.get(chat)?.messages.at(-1)).toMatchObject({ role: "assistant", stopped: true });
    }
    expect(sessions.get("chat-1")?.messages.at(-1)?.content).toBe("One two");
  });

  it("tells subscribers which conversations are busy", () => {
    const { host } = createHost();
    const manager = createTaskManager(host);
    const seen: string[][] = [];

    const unsubscribe = manager.subscribe((running) => seen.push(running));

    manager.send("chat-1", "first");
    manager.stop("chat-1");
    unsubscribe();
    manager.send("chat-2", "second");

    expect(seen).toEqual([["chat-1"], []]);
  });

  it("hands the turn the conversation as it stands", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    const session = seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...session,
      messages: [{ id: "m1", role: "user", content: "earlier" }],
    });

    manager.send("chat-1", "later");

    const sent = pending[0].request.messages;
    expect(sent.map((m) => m.content)).toEqual(["earlier", "later"]);
  });

  it("replaces the last reply when regenerating, keeping the old one", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "question" },
        { id: "m2", role: "assistant", content: "first answer" },
      ],
    });

    manager.regenerate("chat-1");

    const messages = sessions.get("chat-1")?.messages ?? [];
    expect(messages).toHaveLength(2);
    expect(messages[1].versions?.[0]?.content).toBe("first answer");
    expect(messages[1].content).toBe("");
  });

  it("clears failed status when regenerating a failed reply, saving failed on the old version", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "question" },
        { id: "m2", role: "assistant", content: "The model engine stopped", failed: true },
      ],
    });

    manager.regenerate("chat-1");

    const messages = sessions.get("chat-1")?.messages ?? [];
    expect(messages).toHaveLength(2);
    expect(messages[1].versions?.[0]?.content).toBe("The model engine stopped");
    expect(messages[1].versions?.[0]?.failed).toBe(true);
    expect(messages[1].failed).toBeUndefined();
    expect(messages[1].content).toBe("");
  });

  it("continues a failed reply that kept partial text instead of clearing it", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "question" },
        { id: "m2", role: "assistant", content: "half an answer", textContent: "half an answer", failed: true, error: "context full" },
      ],
    });

    manager.regenerate("chat-1");

    const messages = sessions.get("chat-1")?.messages ?? [];
    expect(messages).toHaveLength(2);
    expect(messages[1].content).toBe("half an answer");
    expect(messages[1].failed).toBeUndefined();
    expect(messages[1].error).toBeUndefined();
    expect(messages[1].versions).toBeUndefined();
  });

  it("resumes a reply the window refused in place, with its steps and tool output kept", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    const steps = [{ id: "s1", type: "results" as const, content: "Found pages", isComplete: true }];
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "first question" },
        { id: "m2", role: "assistant", content: "first answer", textContent: "first answer" },
        { id: "m3", role: "user", content: "second question" },
        { id: "m4", role: "assistant", content: "half", textContent: "half", steps, toolResults: ["read_url s1: page text"], failed: true, error: "the request exceeds the available context size", errorKind: "context" },
      ],
    });

    manager.regenerate("chat-1");

    const request = pending.at(-1)?.request;
    expect(request?.isContinuation).toBe(true);
    expect(request?.seed?.steps).toEqual(steps);
    expect(request?.seed?.toolResults).toEqual(["read_url s1: page text"]);
    expect(request?.messages.map((message) => message.content)).toEqual(["first question", "first answer", "second question", "half"]);
    const messages = sessions.get("chat-1")?.messages ?? [];
    expect(messages).toHaveLength(4);
    expect(messages[3].failed).toBeUndefined();
    expect(messages[3].steps).toEqual(steps);
  });

  it("keeps the tool output a failed turn gathered on the failed reply", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    manager.send("chat-1", "look it up");
    pending.at(-1)?.reject(Object.assign(new Error("the request exceeds the available context size"), { toolResults: ["search_web: results"] }));
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    const reply = sessions.get("chat-1")?.messages.at(-1);
    expect(reply?.failed).toBe(true);
    expect(reply?.toolResults).toEqual(["search_web: results"]);
  });

  it("keeps the carried and new tool output when a resumed reply stops on the budget between passes", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "look it up" },
        { id: "m2", role: "assistant", content: "half", textContent: "half", toolResults: ["read_url s1: page text"], failed: true, error: "the request exceeds the available context size", errorKind: "context" },
      ],
    });

    manager.regenerate("chat-1");
    expect(pending.at(-1)?.request.isContinuation).toBe(true);
    const words = "Budget reached: $10.00 of $10.00 daily limit spent.";
    pending.at(-1)?.resolve({ ...finished(), toolResults: ["search_web: results"], budgetStop: words });
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    const reply = sessions.get("chat-1")?.messages.at(-1);
    expect(reply).toMatchObject({ failed: true, error: words });
    expect(reply?.toolResults).toEqual(["read_url s1: page text", "search_web: results"]);
  });

  it("preserves message versions when a retry attempt fails", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "question" },
        { id: "m2", role: "assistant", content: "first error", failed: true },
      ],
    });

    manager.regenerate("chat-1");
    pending.at(-1)?.reject(new Error("second error"));
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    const messages = sessions.get("chat-1")?.messages ?? [];
    expect(messages).toHaveLength(2);
    expect(messages[1].failed).toBe(true);
    expect(messages[1].content).toBe("");
    expect(messages[1].error).toBe("second error");
    expect(messages[1].versions).toHaveLength(1);
    expect(messages[1].versions?.[0]?.content).toBe("first error");
    expect(messages[1].versions?.[0]?.failed).toBe(true);
  });

  it("resumes a failed reply from its partial text instead of wiping it", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "question" },
        { id: "m2", role: "assistant", content: "half an ans", textContent: "half an ans", failed: true, error: "engine stopped" },
      ],
    });

    manager.continueGeneration("chat-1");

    const reply = sessions.get("chat-1")?.messages[1];
    expect(reply?.textContent).toBe("half an ans");
    expect(reply?.failed).toBeUndefined();
    expect(reply?.error).toBeUndefined();
    expect(pending.at(-1)?.request.isContinuation).toBe(true);
    expect(pending.at(-1)?.request.seed?.textContent).toBe("half an ans");
  });

  it("loads a larger window to continue a reply the context cut", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    const model = host.getModel() as string;
    forgetContextSize(model);

    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      isOutOfContext: true,
      outOfContextInfo: { loaded: 4096, modelMax: 32768, used: 4000, canGrow: true },
      messages: [
        { id: "m1", role: "user", content: "question" },
        { id: "m2", role: "assistant", content: "cut", textContent: "cut" },
      ],
    });

    manager.continueGeneration("chat-1");

    expect(contextSizeFor(model, 100, 32768)).toBe(8192);
    expect(sessions.get("chat-1")?.outOfContextInfo).toBeUndefined();
  });

  it("resumes a reply the context cut at the next window without a button", async () => {
    const { host } = createHost();
    const manager = createTaskManager(host);
    const model = host.getModel() as string;
    forgetContextSize(model);

    manager.send("chat-1", "long question");
    pending[0].host.onOutOfContext(true, { loaded: 4096, modelMax: 32768, used: 4000, canGrow: true });
    pending[0].resolve({ ...finished(), outOfContext: true });

    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].request.isContinuation).toBe(true);
    expect(contextSizeFor(model, 100, 32768)).toBe(8192);
  });

  it("stops auto-resuming when the window cannot grow", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    forgetContextSize(host.getModel() as string);

    manager.send("chat-1", "long question");
    pending[0].host.onOutOfContext(true, { loaded: 4096, modelMax: 4096, used: 4000, canGrow: false });
    pending[0].resolve({ ...finished(), outOfContext: true });

    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    expect(pending).toHaveLength(1);
    expect(sessions.get("chat-1")?.isOutOfContext).toBe(true);
  });

  it("marks a reply the length limit cut until it is continued", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "long question");
    pending[0].resolve({ ...finished(), outOfContext: true });
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    expect(sessions.get("chat-1")?.messages.at(-1)?.cut).toBe(true);

    manager.continueGeneration("chat-1");
    expect(sessions.get("chat-1")?.messages.at(-1)?.cut).toBeUndefined();
  });

  it("preserves generated text, steps, and records error when turn fails mid-stream", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "write some code");

    // Simulate stream patching active message before failure
    host.patchActiveMessage("chat-1", {
      content: "Here is the code: function test() {}",
      textContent: "Here is the code: function test() {}",
      steps: [{ id: "s1", type: "text", content: "Here is the code", isComplete: true }],
    });

    // Model throws mid-turn
    pending.at(-1)?.reject(new Error("Engine ran out of memory"));
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    const messages = sessions.get("chat-1")?.messages ?? [];
    expect(messages).toHaveLength(2);
    const assistantMsg = messages[1];
    expect(assistantMsg.failed).toBe(true);
    expect(assistantMsg.error).toBe("Engine ran out of memory");
    expect(assistantMsg.content).toBe("Here is the code: function test() {}");
    expect(assistantMsg.textContent).toBe("Here is the code: function test() {}");
    expect(assistantMsg.steps).toHaveLength(1);
  });

  it("reads the newest host after it is reconfigured", () => {
    const first = createHost();
    const manager = createTaskManager(first.host);

    const second = createHost();
    manager.configure(second.host);

    manager.send("chat-1", "hello");

    expect(second.sessions.get("chat-1")).toBeTruthy();
    expect(first.sessions.get("chat-1")).toBeUndefined();
  });
});

describe("a turn waiting on the user", () => {
  const ask = (chatId: string) =>
    pending[pending.length - 1].host.requestApproval!({
      id: `approval-${chatId}`,
      tool: "write_file",
      target: "C:\\projects\\thing\\notes.md",
      reason: "This changes something outside Draggy.",
    });

  it("carries on with the answer the user gives", async () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "write it");
    const answered = ask("chat-1");

    manager.answerApproval("approval-chat-1", "once");

    expect(await answered).toBe("once");
  });

  it("is refused when the conversation is stopped", async () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "write it");
    const answered = ask("chat-1");

    // Otherwise the turn sits on a question nobody is looking at any more.
    manager.stop("chat-1");

    expect(await answered).toBe("no");
  });

  it("is refused for every conversation when everything stops", async () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "write it");
    const first = ask("chat-1");
    manager.send("chat-2", "write it too");
    const second = ask("chat-2");

    manager.stopAll();

    expect(await first).toBe("no");
    expect(await second).toBe("no");
  });

  it("ignores an answer to something nobody asked", () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    expect(() => manager.answerApproval("not-a-real-id", "once")).not.toThrow();
  });

  it("keeps a lasting permission through the host", () => {
    const { host, granted } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "write it");
    const turn = pending[pending.length - 1];
    turn.host.onGrant!({ tool: "write_file", target: "C:\\projects" });

    expect(granted).toEqual([{ tool: "write_file", target: "C:\\projects" }]);
  });
});

describe("the end of every turn", () => {
  it("says nothing is driving the pane only once the last turn is over", async () => {
    const { host } = createHost();
    const onIdle = vi.fn();
    const manager = createTaskManager({ ...host, onIdle, oneTurnAtATime: true });

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");

    pending[pending.length - 1].resolve(finished());
    await vi.waitFor(() => expect(manager.isRunning("chat-2")).toBe(true));
    expect(onIdle).not.toHaveBeenCalled();

    pending[pending.length - 1].resolve(finished());
    await vi.waitFor(() => expect(onIdle).toHaveBeenCalledTimes(1));
  });

  it("says it when the user stops the only turn", async () => {
    const { host } = createHost();
    const onIdle = vi.fn();
    const manager = createTaskManager({ ...host, onIdle });

    manager.send("chat-1", "go");
    manager.stop("chat-1");
    pending[pending.length - 1].resolve(finished());

    await vi.waitFor(() => expect(onIdle).toHaveBeenCalled());
  });
});

describe("a turn waiting on a question", () => {
  const question = { id: "q-1", text: "Which one?", options: ["A", "B"], multiple: false };
  const ask = () => pending[pending.length - 1].host.requestAnswer!(question);

  it("carries on with the reply the user gives", async () => {
    const manager = createTaskManager(createHost().host);

    manager.send("chat-1", "go");
    const answered = ask();
    manager.answerQuestion("q-1", { choices: ["B"], text: "" });

    expect(await answered).toEqual({ choices: ["B"], text: "" });
  });

  it("gets nothing back when the user skips", async () => {
    const manager = createTaskManager(createHost().host);

    manager.send("chat-1", "go");
    const answered = ask();
    manager.answerQuestion("q-1", null);

    expect(await answered).toBeNull();
  });

  it("is dismissed when the conversation is stopped", async () => {
    const manager = createTaskManager(createHost().host);

    manager.send("chat-1", "go");
    const answered = ask();
    manager.stop("chat-1");

    expect(await answered).toBeNull();
  });

  it("ignores a reply to a question nobody asked", () => {
    const manager = createTaskManager(createHost().host);
    expect(() => manager.answerQuestion("nope", null)).not.toThrow();
  });
});

describe("recording a finished turn for the statistics page", () => {
  beforeEach(() => {
    pending.length = 0;
  });

  const measured = (extra: Partial<AgentResult> = {}) =>
    ({
      ...finished(),
      loops: 3,
      aborted: false,
      toolCalls: { read_file: 2, git_status: 1 },
      metrics: {
        promptTokens: 2000,
        responseTokens: 400,
        promptMs: 100,
        responseMs: 8000,
        loadMs: 0,
        totalMs: 8100,
        tokensPerSecond: 50,
        timeToFirstTokenMs: 300,
        contextWindow: 16384,
        model: "qwen3:8b",
        gpuPercent: 100,
      },
      ...extra,
    }) as unknown as AgentResult;

  it("hands over speed, tokens, tools and how long the task took", async () => {
    const { sessions, host } = createHost();
    const recorded: MetricRow[] = [];
    host.recordMetrics = (row) => recorded.push(row);
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await Promise.resolve();

    pending[0].resolve(measured());
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(recorded).toHaveLength(1);
    expect(recorded[0]).toMatchObject({
      chatId: "a",
      model: "qwen3:8b",
      promptTokens: 2000,
      responseTokens: 400,
      responseMs: 8000,
      firstTokenMs: 300,
      loops: 3,
      tools: { read_file: 2, git_status: 1 },
    });
    expect(recorded[0].taskMs).toBeGreaterThanOrEqual(0);
  });

  it("adds what the turn cost to the recorded row", async () => {
    const { sessions, host } = createHost();
    const recorded: MetricRow[] = [];
    host.recordMetrics = (row) => recorded.push(row);
    host.priceTurn = async () => ({ providerId: "openai", kind: "billed", costMicros: 10_500, costSource: "table" });
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await Promise.resolve();

    pending[0].resolve(measured());
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(recorded).toHaveLength(1);
    expect(recorded[0]).toMatchObject({ chatId: "a", providerId: "openai", kind: "billed", costMicros: 10_500, costSource: "table" });
  });

  it("prices and caps a child on another model as that model, beside the parent's own row", async () => {
    const table: PriceTable = {
      version: 1,
      generatedAt: "2026-10-01T00:00:00.000Z",
      providers: { openai: { "gpt-4o": { inputPerM: 2.5, outputPerM: 10 } }, anthropic: { "claude-sonnet-4-5": { inputPerM: 3, outputPerM: 15 } } },
    };
    const instances = [{ id: "openai", type: "openai", kind: "cloud" }, { id: "anthropic", type: "anthropic", kind: "cloud" }] as ProviderInstance[];
    const passUsage = [{ input: 1000, cacheRead: 0, cacheWrite: 0, output: 500, reasoning: 0, source: "reported" as const }];
    const budgets = { enabled: true, global: NO_LIMITS, providers: { anthropic: { dailyMicros: 10_000, monthlyMicros: null } } };

    for (const parent of ["qwen3:8b", "@openai/gpt-4o"]) {
      const { sessions, host } = createHost();
      const recorded: MetricRow[] = [];
      host.recordMetrics = (row) => recorded.push(row);
      host.priceTurn = createTurnPricer({ table: async () => table, instances: async () => instances }).price;
      seed(sessions, "a");
      pending.length = 0;

      const manager = createTaskManager(host);
      manager.send("a", "hello");
      await Promise.resolve();
      const turn = measured();
      pending[0].host.onChildMetrics?.({ ...turn.metrics!, model: "@anthropic/claude-sonnet-4-5", passUsage });
      pending[0].resolve({ ...turn, metrics: { ...turn.metrics!, model: parent, passUsage: parent === "qwen3:8b" ? undefined : passUsage } });
      await new Promise((resolve) => setTimeout(resolve, 0));

      const child = recorded.find((row) => row.model === "@anthropic/claude-sonnet-4-5");
      expect(child).toMatchObject({ kind: "billed", providerId: "anthropic", costMicros: 10_500, loops: 0, tools: {} });
      expect(recorded.find((row) => row.model === parent)).toMatchObject(parent === "qwen3:8b" ? { kind: "local", costMicros: null } : { providerId: "openai", costMicros: 7_500 });
      expect(checkBudget(recorded, budgets, "anthropic", Date.now()).state).toBe("blocked");
      // The reply's label adds the child's spend; the rows above stay one per model, so nothing counts twice.
      expect(sessions.get("a")?.messages.at(-1)?.metrics?.cost).toMatchObject(parent === "qwen3:8b" ? { kind: "billed", costMicros: 10_500 } : { kind: "billed", costMicros: 18_000 });
      expect(recorded).toHaveLength(2);
    }
  });

  it("still records the turn when pricing it fails", async () => {
    const { sessions, host } = createHost();
    const recorded: MetricRow[] = [];
    host.recordMetrics = (row) => recorded.push(row);
    host.priceTurn = () => Promise.reject(new Error("no table"));
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await Promise.resolve();

    pending[0].resolve(measured());
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(recorded).toHaveLength(1);
    expect(recorded[0].costMicros).toBeUndefined();
  });

  /** The daily limit of $10.00 spent, as the guard reports it. */
  const spentStop: BudgetStop = { status: { state: "blocked", scope: "global", period: "daily", spentMicros: 10_000_000, limitMicros: 10_000_000, ratio: 1 } };

  it("stops a send the budget refuses before the model is called", async () => {
    const { sessions, host } = createHost();
    host.t = (key) => translate("en", key);
    host.checkBudget = async () => spentStop;
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await vi.waitFor(() => expect(sessions.get("a")?.isGenerating).toBe(false));

    const reply = sessions.get("a")?.messages.at(-1);
    expect(pending).toHaveLength(0);
    expect(reply).toMatchObject({ role: "assistant", failed: true, errorKind: "budget", error: "Budget reached: $10.00 of $10.00 daily limit spent." });
  });

  it("lets Retry carry on over budget once, then asks again", async () => {
    const { sessions, host } = createHost();
    let checks = 0;
    host.checkBudget = async () => {
      checks++;
      return spentStop;
    };
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await vi.waitFor(() => expect(sessions.get("a")?.isGenerating).toBe(false));
    expect(checks).toBe(1);

    manager.regenerate("a");
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(checks).toBe(1);

    pending[0].resolve(finished());
    await vi.waitFor(() => expect(sessions.get("a")?.isGenerating).toBe(false));

    manager.send("a", "again");
    await vi.waitFor(() => expect(checks).toBe(2));
  });

  it("goes ahead when the budget check itself fails", async () => {
    const { sessions, host } = createHost();
    host.checkBudget = () => Promise.reject(new Error("no metrics"));
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await vi.waitFor(() => expect(pending).toHaveLength(1));
  });

  it("creates one correlation id per turn and hands it to the agent", async () => {
    const { sessions, host } = createHost();
    seed(sessions, "a");
    seed(sessions, "b");
    const manager = createTaskManager(host);
    manager.send("a", "one");
    await Promise.resolve();
    pending[pending.length - 1].resolve(finished());
    manager.send("b", "two");
    await vi.waitFor(() => expect(manager.isRunning("b")).toBe(true));
    await Promise.resolve();

    const [first, second] = pending.slice(-2).map((turn) => turn.request.correlationId);
    expect(first).toEqual(expect.any(String));
    expect(second).toEqual(expect.any(String));
    expect(first).not.toBe(second);
  });

  it("keeps a turn the user stopped, marked so it counts toward the budget and not toward speed", async () => {
    const { sessions, host } = createHost();
    const recorded: MetricRow[] = [];
    host.recordMetrics = (row) => recorded.push(row);
    host.priceTurn = async () => ({ providerId: "openai", kind: "billed", costMicros: 4_000_000, costSource: "table" });
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await Promise.resolve();

    pending[0].resolve(measured({ aborted: true }));
    await vi.waitFor(() => expect(recorded).toHaveLength(1));

    expect(recorded[0]).toMatchObject({ chatId: "a", aborted: true, kind: "billed", costMicros: 4_000_000 });
    const budgets = { enabled: true, global: { dailyMicros: 4_000_000, monthlyMicros: null }, providers: {} };
    const sources = { rows: async () => recorded, instances: async () => [{ id: "openai", type: "openai", kind: "cloud" }] as ProviderInstance[], now: () => Date.now(), locale: "en-US" };
    expect(await budgetStop("@openai/gpt-4o", budgets, [], sources)).toBe("Budget reached: $4.00 of $4.00 daily limit spent.");
  });

  it("stops a turn between tool passes once what it spent reaches the limit, and keeps the pass that did", async () => {
    const { sessions, host } = createHost();
    const recorded: MetricRow[] = [];
    host.getModel = () => "@openai/gpt-4o";
    host.recordMetrics = (row) => recorded.push(row);
    // Each pass of 1000 tokens in and 500 out costs $0.0075, on top of $9.99 the day already spent.
    const table: PriceTable = { version: 1, generatedAt: "2026-10-01T00:00:00.000Z", providers: { openai: { "gpt-4o": { inputPerM: 2.5, outputPerM: 10 } } } };
    const instances = [{ id: "openai", type: "openai", kind: "cloud" }] as ProviderInstance[];
    host.priceTurn = createTurnPricer({ table: async () => table, instances: async () => instances }).price;
    const budgets = { enabled: true, global: { dailyMicros: 10_000_000, monthlyMicros: null }, providers: {} };
    const earlier = [{ recordedAt: Date.now(), model: "@openai/gpt-4o", providerId: "openai", kind: "billed", costMicros: 9_990_000 }] as MetricRow[];
    const sources = { rows: async () => [...earlier, ...recorded], instances: async () => instances, now: () => Date.now(), locale: "en-US" };
    host.checkBudget = (model, running) => budgetVerdict(model, budgets, running, sources);
    host.t = (key) => translate("en", key);
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await vi.waitFor(() => expect(pending).toHaveLength(1));

    const pass = { input: 1000, cacheRead: 0, cacheWrite: 0, output: 500, reasoning: 0, source: "reported" as const };
    const spent = (passes: number) => ({ ...measured().metrics!, model: "@openai/gpt-4o", passUsage: Array.from({ length: passes }, () => pass) });
    expect(await pending[0].host.passBudget?.("@openai/gpt-4o", [spent(1)])).toBeNull();
    const words = await pending[0].host.passBudget?.("@openai/gpt-4o", [spent(2)]);
    expect(words).toBe("Budget reached: $10.01 of $10.00 daily limit spent.");

    pending[0].resolve(measured({ metrics: spent(2), budgetStop: words! }));
    await vi.waitFor(() => expect(sessions.get("a")?.isGenerating).toBe(false));

    expect(recorded).toHaveLength(1);
    expect(recorded[0]).toMatchObject({ kind: "billed", costMicros: 15_000 });
    expect(recorded[0].aborted).toBe(false);
    const reply = sessions.get("a")?.messages.at(-1);
    expect(reply).toMatchObject({ role: "assistant", failed: true, errorKind: "budget", error: words });
  });

  it("words the stop between tool passes in the app's language, while the loop reads it in English", async () => {
    const { sessions, host } = createHost();
    const recorded: MetricRow[] = [];
    host.getModel = () => "@openai/gpt-4o";
    host.recordMetrics = (row) => recorded.push(row);
    // Each pass of 1000 tokens in and 500 out costs $0.0075, on top of $9.99 the day already spent.
    const table: PriceTable = { version: 1, generatedAt: "2026-10-01T00:00:00.000Z", providers: { openai: { "gpt-4o": { inputPerM: 2.5, outputPerM: 10 } } } };
    const instances = [{ id: "openai", type: "openai", kind: "cloud" }] as ProviderInstance[];
    host.priceTurn = createTurnPricer({ table: async () => table, instances: async () => instances }).price;
    const budgets = { enabled: true, global: { dailyMicros: 10_000_000, monthlyMicros: null }, providers: {} };
    const earlier = [{ recordedAt: Date.now(), model: "@openai/gpt-4o", providerId: "openai", kind: "billed", costMicros: 9_990_000 }] as MetricRow[];
    const sources = { rows: async () => [...earlier, ...recorded], instances: async () => instances, now: () => Date.now(), locale: "en-US" };
    host.checkBudget = (model, running) => budgetVerdict(model, budgets, running, sources);
    host.t = (key) => translate("fr", key);
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await vi.waitFor(() => expect(pending).toHaveLength(1));

    const pass = { input: 1000, cacheRead: 0, cacheWrite: 0, output: 500, reasoning: 0, source: "reported" as const };
    const spent = (passes: number) => ({ ...measured().metrics!, model: "@openai/gpt-4o", passUsage: Array.from({ length: passes }, () => pass) });
    expect(await pending[0].host.passBudget?.("@openai/gpt-4o", [spent(1)])).toBeNull();
    const words = await pending[0].host.passBudget?.("@openai/gpt-4o", [spent(2)]);
    expect(words).toBe("Budget reached: $10.01 of $10.00 daily limit spent.");

    pending[0].resolve(measured({ metrics: spent(2), budgetStop: words! }));
    await vi.waitFor(() => expect(sessions.get("a")?.isGenerating).toBe(false));

    expect(recorded).toHaveLength(1);
    expect(recorded[0]).toMatchObject({ kind: "billed", costMicros: 15_000 });
    expect(recorded[0].aborted).toBe(false);
    const reply = sessions.get("a")?.messages.at(-1);
    expect(reply).toMatchObject({ role: "assistant", failed: true, errorKind: "budget", error: "Limite quotidienne atteinte : $10.01 dépensés sur $10.00." });
  });

  it("lets a turn the user carried on over budget run all its passes", async () => {
    const { sessions, host } = createHost();
    host.priceTurn = async () => ({ providerId: "openai", kind: "billed", costMicros: 1, costSource: "table" });
    let refuse = true;
    host.checkBudget = async () => (refuse ? spentStop : null);
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await vi.waitFor(() => expect(sessions.get("a")?.isGenerating).toBe(false));
    expect(pending).toHaveLength(0);

    manager.regenerate("a");
    await vi.waitFor(() => expect(pending).toHaveLength(1));
    expect(pending[0].host.passBudget).toBeUndefined();

    pending[0].resolve(finished());
    await vi.waitFor(() => expect(sessions.get("a")?.isGenerating).toBe(false));
    refuse = false;
    manager.send("a", "again");
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].host.passBudget).toBeTypeOf("function");
  });

  it("records nothing for a turn that produced no measurement", async () => {
    const { sessions, host } = createHost();
    const recorded: MetricRow[] = [];
    host.recordMetrics = (row) => recorded.push(row);
    seed(sessions, "a");

    const manager = createTaskManager(host);
    manager.send("a", "hello");
    await Promise.resolve();

    pending[0].resolve(measured({ metrics: null }));
    await new Promise((resolve) => setTimeout(resolve, 0));

    expect(recorded).toHaveLength(0);
  });
});

describe("a provider's state on the saved reply", () => {
  const state = { instanceId: "anthropic", state: { signature: "s" } };

  beforeEach(() => {
    pending.length = 0;
  });

  it("is stored on the reply the turn wrote", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    manager.send("chat-1", "hello");
    pending[0].resolve({ ...finished(), providerState: state });
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    expect(sessions.get("chat-1")?.messages.at(-1)?.provider_state).toEqual(state);
  });

  it("is not stored for a turn the user stopped", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    manager.send("chat-1", "hello");
    // Exhausted is the one stopped finish whose reply is still written.
    pending[0].resolve({ ...finished(), aborted: true, exhausted: true, providerState: state });
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));
    expect(sessions.get("chat-1")?.messages.at(-1)?.provider_state).toBeUndefined();
  });

  it("goes with the old reply into its version when regenerating", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);
    seed(sessions, "chat-1");
    sessions.set("chat-1", {
      ...(sessions.get("chat-1") as ChatSession),
      messages: [
        { id: "m1", role: "user", content: "question" },
        { id: "m2", role: "assistant", content: "first answer", provider_state: state },
      ],
    });
    manager.regenerate("chat-1");
    const reply = sessions.get("chat-1")?.messages[1];
    expect(reply?.versions?.[0]?.provider_state).toEqual(state);
    expect(reply?.provider_state).toBeUndefined();
  });
});

describe("turns that overlap", () => {
  beforeEach(() => {
    pending.length = 0;
    localStorage.clear();
  });

  it("keeps what a stopped reply wrote and says it was stopped", () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "write");
    pending[0].host.onPatch({ content: "half an answer", textContent: "half an answer", steps: [] });
    manager.stop("chat-1");

    const last = sessions.get("chat-1")!.messages.at(-1)!;
    expect(last.stopped).toBe(true);
    expect(last.textContent).toBe("half an answer");
    expect(last.failed).toBeUndefined();
  });

  it("drops what the old turn says once a new one has started", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    vi.useFakeTimers();
    try {
      manager.send("chat-1", "first");
      manager.send("chat-1", "second");
      // The old turn ignores the abort, so the new one waits out its grace period.
      await vi.advanceTimersByTimeAsync(3500);
      expect(pending).toHaveLength(2);

      pending[0].host.onPatch({ content: "stale", textContent: "stale", steps: [] });
      pending[0].resolve({ ...finished(), content: "stale", textContent: "stale" });
      await vi.advanceTimersByTimeAsync(10);
      const messages = sessions.get("chat-1")!.messages;
      expect(messages.some((m) => m.content === "stale" || m.textContent === "stale")).toBe(false);
    } finally {
      vi.useRealTimers();
    }
  });

  it("queues a message sent while a reply is running and sends it after", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "next");
    expect(manager.queues()["chat-1"].map((item) => item.content)).toEqual(["next"]);
    expect(pending).toHaveLength(1);

    pending[0].resolve(finished());
    await vi.waitFor(() => expect(pending).toHaveLength(2));
    expect(manager.queues()["chat-1"] ?? []).toEqual([]);
    expect(sessions.get("chat-1")!.messages.some((m) => m.role === "user" && m.content === "next")).toBe(true);
  });

  it("holds the queue when a reply fails", async () => {
    const { sessions, host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "next");
    pending[0].reject(new Error("bad request"));
    await vi.waitFor(() => expect(sessions.get("chat-1")?.isGenerating).toBe(false));

    expect(pending).toHaveLength(1);
    expect(manager.queues()["chat-1"]).toHaveLength(1);
  });

  it("edits, reorders and removes queued messages", () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "a");
    manager.enqueue("chat-1", "b");
    const [a, b] = manager.queues()["chat-1"];
    manager.moveQueued("chat-1", b.id, -1);
    manager.editQueued("chat-1", a.id, "a2");
    expect(manager.queues()["chat-1"].map((item) => item.content)).toEqual(["b", "a2"]);
    manager.removeQueued("chat-1", b.id);
    expect(manager.queues()["chat-1"].map((item) => item.content)).toEqual(["a2"]);
  });

  it("hands steering notes to the running loop and queues the ones it never read", async () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.steer("chat-1", "use tabs");
    expect(pending[0].host.takeSteering?.()).toEqual(["use tabs"]);
    expect(pending[0].host.takeSteering?.()).toEqual([]);

    manager.steer("chat-1", "late note");
    pending[0].reject(new Error("bad request"));
    await vi.waitFor(() => expect(manager.running()).toEqual([]));
    expect(manager.queues()["chat-1"].map((item) => item.content)).toEqual(["late note"]);
  });

  it("takes back a note the loop has not read yet", () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.steer("chat-1", "keep");
    manager.steer("chat-1", "drop");
    expect(manager.unsteer("chat-1", 1)).toBe(true);
    expect(manager.pendingSteers()["chat-1"]).toEqual(["keep"]);
    expect(pending[0].host.takeSteering?.()).toEqual(["keep"]);
    expect(manager.unsteer("chat-1", 0)).toBe(false);
  });

  it("retries a dropped connection quietly before anything is written", async () => {
    vi.useFakeTimers();
    try {
      const { sessions, host } = createHost();
      const manager = createTaskManager(host);

      manager.send("chat-1", "first");
      pending[0].reject(new Error("fetch failed: ECONNRESET"));
      await vi.waitFor(async () => {
        await vi.advanceTimersByTimeAsync(2000);
        expect(pending).toHaveLength(2);
      });
      expect(sessions.get("chat-1")!.messages.at(-1)!.failed).toBeUndefined();
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("a message sent while another chat holds the turn", () => {
  beforeEach(() => {
    pending.length = 0;
    // A queue saved by an earlier test would send the next message down the queued path.
    localStorage.clear();
  });

  function hostWithLabel() {
    const made = createHost();
    const host: TaskHost = {
      ...made.host,
      oneTurnAtATime: true,
      t: (key) => (key === "messageQueued" ? "Message queued ({position}/{total})…" : key),
    };
    return { sessions: made.sessions, host };
  }

  function statusOf(session: ChatSession | undefined): string | undefined {
    const step = session?.messages.at(-1)?.steps?.[0];
    return step?.type === "loading" ? step.content : undefined;
  }

  it("creates the chat at once with a queued status that survives looking away", () => {
    const { sessions, host } = hostWithLabel();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");

    const parked = sessions.get("chat-2");
    expect(parked?.isGenerating).toBe(true);
    expect(parked?.messages[0].content).toBe("second");
    expect(statusOf(parked)).toBe("Message queued (1/1)…");
  });

  it("numbers the waiting chats and renumbers them as the line moves", async () => {
    const { sessions, host } = hostWithLabel();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");
    manager.send("chat-3", "third");
    expect(statusOf(sessions.get("chat-2"))).toBe("Message queued (1/2)…");
    expect(statusOf(sessions.get("chat-3"))).toBe("Message queued (2/2)…");

    pending[pending.length - 1].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-2"]));
    expect(statusOf(sessions.get("chat-3"))).toBe("Message queued (1/1)…");
  });

  it("appends to an existing chat, keeping what it already said", () => {
    const { sessions, host } = hostWithLabel();
    const manager = createTaskManager(host);
    const existing = seed(sessions, "chat-2");
    sessions.set("chat-2", {
      ...existing,
      messages: [
        { id: "m1", role: "user", content: "earlier" },
        { id: "m2", role: "assistant", content: "answer" },
      ],
    });

    manager.send("chat-1", "first");
    manager.send("chat-2", "again");

    const messages = sessions.get("chat-2")!.messages;
    expect(messages.map((m) => m.content).slice(0, 3)).toEqual(["earlier", "answer", "again"]);
    expect(statusOf(sessions.get("chat-2"))).toBe("Message queued (1/1)…");
  });

  it("queues a follow-up behind the held message instead of replacing it", async () => {
    const { sessions, host } = hostWithLabel();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");
    manager.send("chat-2", "more");

    expect(manager.queues()["chat-2"].map((item) => item.content)).toEqual(["more"]);

    pending[pending.length - 1].resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["chat-2"]));
    expect(sessions.get("chat-2")?.messages.filter((m) => m.role === "user")).toHaveLength(1);
  });

  it("stopping a waiting chat leaves its message sent and its reply stopped", () => {
    const { sessions, host } = hostWithLabel();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.send("chat-2", "second");
    manager.stop("chat-2");

    const reply = sessions.get("chat-2")!.messages.at(-1)!;
    expect(reply.stopped).toBe(true);
    expect(reply.steps).toEqual([]);
    expect(manager.running()).toEqual(["chat-1"]);
  });
});

describe("notes handed to a running turn", () => {
  beforeEach(() => {
    pending.length = 0;
  });

  it("stay visible until the turn reads them", () => {
    const { host } = createHost();
    const manager = createTaskManager(host);
    const seen = vi.fn();
    manager.subscribeSteers(seen);

    manager.send("chat-1", "first");
    manager.steer("chat-1", "use tabs");
    expect(manager.pendingSteers()["chat-1"]).toEqual(["use tabs"]);
    expect(seen).toHaveBeenCalled();

    expect(pending[0].host.takeSteering?.()).toEqual(["use tabs"]);
    expect(manager.pendingSteers()["chat-1"]).toBeUndefined();
  });

  it("wait at the front of the queue when the turn is stopped, and are not sent", () => {
    const { host } = createHost();
    const manager = createTaskManager(host);

    manager.send("chat-1", "first");
    manager.enqueue("chat-1", "queued");
    manager.steer("chat-1", "use tabs");
    manager.stop("chat-1");

    expect(manager.pendingSteers()["chat-1"]).toBeUndefined();
    expect(manager.queues()["chat-1"].map((item) => item.content)).toEqual(["use tabs", "queued"]);
    expect(manager.running()).toEqual([]);
    expect(pending).toHaveLength(1);
  });
});

describe("the line for the local engine", () => {
  beforeEach(() => {
    pending.length = 0;
    localStorage.clear();
  });

  // Ordinary chats name no model of their own: a turn runs the model on screen when it starts.
  function lined(first = "local") {
    const made = createHost();
    let active = first;
    const host: TaskHost = {
      ...made.host,
      getModel: () => active,
      oneTurnAtATime: true,
      isCloud: (model) => model.startsWith("@cloud/"),
      t: (key) => (key === "messageQueued" ? "Message queued ({position}/{total})…" : key),
    };
    const manager = createTaskManager(host);
    const pick = (model: string) => {
      active = model;
    };
    return { manager, sessions: made.sessions, pick };
  }
  const turnOf = (chatId: string) => pending.filter((turn) => turn.request.chatId === chatId).at(-1)!;
  const statusOf = (session: ChatSession | undefined) => {
    const step = session?.messages.at(-1)?.steps?.[0];
    return step?.type === "loading" ? step.content : undefined;
  };

  it("starts a cloud message while another chat's cloud turn runs", () => {
    const { manager, sessions, pick } = lined("@cloud/a");
    manager.send("a", "first");
    pick("@cloud/b");
    manager.send("b", "second");
    expect(manager.running()).toEqual(["a", "b"]);
    expect(statusOf(sessions.get("b"))).toBeUndefined();
  });

  it("starts a cloud message while another chat's local turn runs", () => {
    const { manager, sessions, pick } = lined("local");
    manager.send("a", "first");
    pick("@cloud/b");
    manager.send("b", "second");
    expect(manager.running()).toEqual(["a", "b"]);
    expect(statusOf(sessions.get("b"))).toBeUndefined();
  });

  it("starts a local message while only a cloud turn runs", () => {
    const { manager, sessions, pick } = lined("@cloud/a");
    manager.send("a", "first");
    pick("local");
    manager.send("b", "second");
    expect(manager.running()).toEqual(["a", "b"]);
    expect(statusOf(sessions.get("b"))).toBeUndefined();
  });

  it("queues a local message behind another chat's local turn and starts it when that ends", async () => {
    const { manager, sessions } = lined("local");
    manager.send("a", "first");
    manager.send("b", "second");
    expect(manager.running()).toEqual(["a"]);
    expect(statusOf(sessions.get("b"))).toBe("Message queued (1/1)…");

    turnOf("a").resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual(["b"]));
  });

  it("counts a local server's model as local", () => {
    const { manager, sessions, pick } = lined("local");
    manager.send("a", "first");
    pick("@ollama/qwen3");
    manager.send("b", "second");
    expect(manager.running()).toEqual(["a"]);
    expect(statusOf(sessions.get("b"))).toBe("Message queued (1/1)…");
  });

  it("judges a running turn by the model it started on, not the one picked since", () => {
    const { manager, pick } = lined("@cloud/a");
    manager.send("a", "first");
    pick("local");
    manager.send("b", "second");
    pick("local-2");
    manager.send("c", "third");
    expect(manager.running()).toEqual(["a", "b"]);
  });

  it("judges an agent turn by the agent's model", () => {
    const { manager } = lined("local");
    manager.send("a", "first");
    manager.send("b", "second", undefined, undefined, { model: "@cloud/agent" } as AgentTurn);
    expect(manager.running()).toEqual(["a", "b"]);
    expect(turnOf("b").request.model).toBe("@cloud/agent");
  });

  it("holds the engine while a cloud turn's child runs on a local model", async () => {
    const { manager, sessions, pick } = lined("@cloud/a");
    manager.send("a", "first");
    const ended = turnOf("a").host.onChildRun!("@ollama/qwen3");
    pick("local");
    manager.send("b", "second");
    expect(manager.running()).toEqual(["a"]);
    expect(statusOf(sessions.get("b"))).toBe("Message queued (1/1)…");

    ended();
    await vi.waitFor(() => expect(manager.running()).toEqual(["a", "b"]));
  });

  it("does not hold the engine while a cloud turn's child runs on a cloud model", () => {
    const { manager, pick } = lined("@cloud/a");
    manager.send("a", "first");
    turnOf("a").host.onChildRun!("@cloud/child");
    pick("local");
    manager.send("b", "second");
    expect(manager.running()).toEqual(["a", "b"]);
  });

  it("runs a cloud chat's own queue at once even while a local chat waits", async () => {
    const { manager, sessions, pick } = lined("local");
    manager.send("a", "first");
    manager.send("c", "waits");
    pick("@cloud/b");
    manager.send("b", "second");
    manager.enqueue("b", "follow-up");
    expect(statusOf(sessions.get("c"))).toBe("Message queued (1/1)…");

    turnOf("b").resolve(finished());
    await vi.waitFor(() => expect(pending.filter((turn) => turn.request.chatId === "b")).toHaveLength(2));
    expect(manager.running()).toEqual(["a", "b"]);
    expect(statusOf(sessions.get("c"))).toBe("Message queued (1/1)…");
  });

  it("starts a routine on a cloud model while a local turn runs", () => {
    const { manager, pick } = lined("local");
    manager.send("a", "first");
    pick("@cloud/b");
    manager.setChatContext("routine", { permission: { mode: "plan", grants: [] }, unattended: true });
    manager.send("routine", "daily report");
    expect(manager.running()).toEqual(["a", "routine"]);
  });

  it("wakes a cloud chat for an ended background task while a local turn runs", async () => {
    let emit: (event: { type: string; chatId: string; wake?: boolean }) => void = () => {};
    const item = { id: "t1", command: "npm test", status: "exited", exitCode: 0, durationMs: 1000, tail: "" };
    const tasks = { onEvent: (callback: typeof emit) => (emit = callback), takeInbox: async () => ({ success: true, items: [item] }) };
    vi.stubGlobal("window", { addEventListener: () => {}, draggy: { tasks } });
    try {
      const { manager, sessions } = lined("local");
      seed(sessions, "b");
      manager.setChatContext("b", { model: "@cloud/b" });
      manager.send("a", "first");
      emit({ type: "ended", chatId: "b", wake: true });
      await vi.waitFor(() => expect(manager.running()).toEqual(["a", "b"]));
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("reads a chat still on disk before an ended background task starts a turn in it", async () => {
    let emit: (event: { type: string; chatId: string; wake?: boolean }) => void = () => {};
    const item = { id: "t1", command: "npm test", status: "exited", exitCode: 0, durationMs: 1000, tail: "" };
    const takeInbox = vi.fn(async () => ({ success: true, items: [item] }));
    vi.stubGlobal("window", { addEventListener: () => {}, draggy: { tasks: { onEvent: (callback: typeof emit) => (emit = callback), takeInbox } } });
    try {
      const { sessions, host } = createHost();
      const full: ChatSession = { ...seed(sessions, "old"), messages: [{ id: "m1", role: "user", content: "question" }] };
      sessions.set("old", { ...full, messages: [], unloaded: true, messageCount: 1 });
      let read: (chat: ChatSession | undefined) => void = () => {};
      const manager = createTaskManager({ ...host, loadChat: () => new Promise((resolve) => (read = resolve)) });
      emit({ type: "ended", chatId: "old", wake: true });
      await Promise.resolve();
      expect(takeInbox).not.toHaveBeenCalled();
      sessions.set("old", full);
      read(full);
      await vi.waitFor(() => expect(manager.running()).toEqual(["old"]));
      expect(sessions.get("old")?.messages[0].content).toBe("question");
    } finally {
      vi.unstubAllGlobals();
    }
  });

  it("keeps the other columns running when one is stopped", () => {
    const { manager, pick } = lined("@cloud/a");
    manager.send("a", "same prompt");
    pick("@cloud/b");
    manager.send("b", "same prompt");
    pick("local");
    manager.send("c", "same prompt");
    manager.stop("b");
    expect(manager.running()).toEqual(["a", "c"]);
  });

  it("lets the next local model go when the running one is stopped", async () => {
    const { manager, pick } = lined("local");
    manager.send("a", "same prompt");
    pick("@cloud/b");
    manager.send("b", "same prompt");
    pick("local");
    manager.send("c", "same prompt");
    expect(manager.running()).toEqual(["a", "b"]);

    manager.stop("a");
    await vi.waitFor(() => expect(manager.running()).toEqual(["b", "c"]));
  });
});

describe("a compare column", () => {
  beforeEach(() => {
    pending.length = 0;
  });

  // Columns run as ordinary chats with a context from startCompare, so the manager here is the real one.
  async function columns(screen: Partial<TaskHost>, models = ["local-a", "local-b"]) {
    const { startCompare } = await import("../compare/startCompare");
    const { sessions, host } = createHost();
    const manager = createTaskManager({ ...host, ...screen, oneTurnAtATime: true, isCloud: (model) => model.startsWith("cloud") });
    const entries = startCompare({
      from: undefined,
      workspaceId: "default",
      environment: host.getEnvironment(),
      models,
      prompt: "same prompt",
      rules: [],
      label: (model) => model,
      newId: generateIdForTest(),
      addSession: host.addSession,
      runs: manager,
    });
    return { manager, sessions, entries };
  }
  let ids = 0;
  const generateIdForTest = () => () => `column-${ids++}`;
  const turnOf = (chatId: string) => pending.filter((turn) => turn.request.chatId === chatId).at(-1)!;

  it("only reads and never waits on the user, whatever the screen's mode", async () => {
    const { decide } = await import("../agent/permissions");
    const { entries } = await columns({ getPermission: () => ({ mode: "ask" as const, grants: [] }) }, ["cloud-a"]);
    const turn = turnOf(entries[0].chatId);

    const mode = turn.request.permission!.mode;
    expect(decide({ mode, tool: "write_file", target: "notes.md" }).decision).toBe("deny");
    expect(decide({ mode, tool: "read_file", annotations: { readOnlyHint: true } }).decision).toBe("allow");
    await expect(turn.host.requestApproval!({ id: "w", tool: "write_file", target: "notes.md", reason: "" })).resolves.toBe("no");
    await expect(turn.host.requestAnswer!({ id: "q" } as never)).resolves.toBeNull();
  });

  it("keeps its own model when the screen is in plan mode", async () => {
    await columns(
      { getPermission: () => ({ mode: "plan" as const, grants: [] }), getRoleModel: () => "plan-model" },
      ["cloud-a", "cloud-b"],
    );
    expect(pending.map((turn) => turn.request.model)).toEqual(["cloud-a", "cloud-b"]);
  });

  it("runs after waiting its turn with no model on screen", async () => {
    const { manager, entries } = await columns({ getModel: () => null });
    const [first, second] = entries.map((entry) => entry.chatId);
    turnOf(first).resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual([second]));
    expect(turnOf(second).request.model).toBe("local-b");
  });

  it("lets go of its model once its turn ends", async () => {
    const { manager, entries } = await columns({}, ["cloud-a"]);
    const chatId = entries[0].chatId;
    turnOf(chatId).resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual([]));

    manager.send(chatId, "and now");
    expect(turnOf(chatId).request.model).toBe("qwen3:8b");
  });

  it("lets go of its model when stopped while waiting for the engine", async () => {
    const { manager, entries } = await columns({});
    const [first, second] = entries.map((entry) => entry.chatId);
    expect(manager.running()).toEqual([first]);

    manager.stop(second);
    turnOf(first).resolve(finished());
    await vi.waitFor(() => expect(manager.running()).toEqual([]));
    manager.send(second, "and now");
    expect(turnOf(second).request.model).toBe("qwen3:8b");
  });

  it("lets go of its model when stopped while running", async () => {
    const { manager, entries } = await columns({}, ["cloud-a"]);
    const chatId = entries[0].chatId;
    manager.stop(chatId);
    turnOf(chatId).resolve(finished());

    manager.send(chatId, "and now");
    await vi.waitFor(() => expect(pending.filter((turn) => turn.request.chatId === chatId)).toHaveLength(2));
    expect(turnOf(chatId).request.model).toBe("qwen3:8b");
  });
});
