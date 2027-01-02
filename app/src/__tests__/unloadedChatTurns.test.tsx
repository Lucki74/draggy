// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { ToolEnvironment } from "../tools/registry";
import type { AppSettings, ChatSession, RemoteCall, Workspace } from "../types";

/** A turn that starts in a chat still on disk reads it first, and gives way to whatever happens during the read. */

const pending = vi.hoisted(() => [] as { request: AgentRequest; host: AgentHost; resolve: (result: AgentResult) => void }[]);

const disk = vi.hoisted(() => {
  const state = {
    hold: null as Promise<void> | null,
    fails: false,
    replies: [] as { id: number; value?: unknown; error?: string }[],
  };
  const stored = {
    id: "old",
    title: "old",
    updatedAt: 1,
    isGenerating: false,
    workspaceId: "project",
    messages: [
      { id: "m1", role: "user", content: "question" },
      { id: "m2", role: "assistant", content: "answer" },
    ],
  };
  (window as unknown as { draggy: unknown }).draggy = {
    db: {
      saveChat: async () => ({ success: true }),
      saveMessages: async () => ({ success: true }),
      loadChats: async () => ({ success: true, chats: [{ ...stored, messages: null, messageCount: 2 }] }),
      loadChat: async () => {
        if (state.hold) await state.hold;
        return state.fails ? { success: false, error: "disk busy" } : { success: true, chat: structuredClone(stored) };
      },
      get: async () => ({ value: "done" }),
      set: async () => ({ success: true }),
    },
    remote: {
      reply: async (reply: (typeof state.replies)[number]) => void state.replies.push(reply),
      push: async () => {},
    },
  };
  return state;
});

vi.mock("../agent/agentLoop", () => ({
  KEEP_ALIVE: "30m",
  runAgentTurn: (request: AgentRequest, host: AgentHost) =>
    new Promise<AgentResult>((resolve) => {
      pending.push({ request, host, resolve });
    }),
}));

const { useSessions } = await import("../app/useSessions");
const { useAgentRuns } = await import("../app/useAgentRuns");
const { chatStatus, createRemoteHost } = await import("../remote/host");
const { withoutMessages } = await import("../storage");

const environment = { webMode: "off", codeExecution: false, libraryReady: false } as unknown as ToolEnvironment;
const settings = { customInstructions: [], routines: [], permissionRules: [] } as unknown as AppSettings;
// The chat side, so a turn needs no project folder.
const workspaces = [{ id: "project", name: "Chats", kind: "default", rootPath: null }] as unknown as Workspace[];
const t = (key: string) => key;

function useHarness() {
  const store = useSessions();
  const runs = useAgentRuns({
    model: "qwen3:8b",
    settings,
    environment,
    workspaceId: "project",
    permission: { mode: "auto", grants: [] },
    onGrant: () => {},
    onFinished: () => {},
    t,
    getSession: store.getSession,
    loadChat: store.loadChat,
    addSession: store.addSession,
    updateSession: store.updateSession,
    patchActiveMessage: store.patchActiveMessage,
  });
  return { store, runs };
}

async function opened() {
  const { result } = renderHook(() => useHarness());
  await waitFor(() => expect(result.current.store.hydrated).toBe(true));
  expect(result.current.store.getSession("old")?.unloaded).toBe(true);
  return result;
}

function holdReads() {
  let release = () => {};
  disk.hold = new Promise((resolve) => (release = resolve));
  return () => act(async () => release());
}

const reply = (text: string) =>
  ({ steps: [], content: text, textContent: text, exhausted: false, outOfContext: false }) as unknown as AgentResult;
const asked = (turn: number) => pending[turn].request.messages.map((message) => message.content);
const shown = (session: ChatSession | undefined) => session?.messages.map((message) => message.content);

afterEach(() => {
  cleanup();
  localStorage.clear();
  pending.length = 0;
  disk.hold = null;
  disk.fails = false;
  disk.replies = [];
});

describe("a message sent to a chat still on disk", () => {
  it("goes out after the messages it follows", async () => {
    const result = await opened();
    await act(async () => result.current.runs.send("old", "next"));
    expect(asked(0)).toEqual(["question", "answer", "next"]);
    expect(shown(result.current.store.getSession("old"))?.slice(0, 3)).toEqual(["question", "answer", "next"]);
  });

  it("is dropped when the chat is stopped while it is read", async () => {
    const result = await opened();
    const release = holdReads();
    act(() => {
      result.current.runs.send("old", "next");
      result.current.runs.stop("old");
    });
    await release();
    expect(result.current.store.getSession("old")?.unloaded).toBeUndefined();
    expect(pending).toHaveLength(0);
  });

  it("is dropped when every chat is stopped while it is read", async () => {
    const result = await opened();
    const release = holdReads();
    act(() => {
      result.current.runs.send("old", "next");
      result.current.runs.stopAll();
    });
    await release();
    expect(pending).toHaveLength(0);
  });

  it("keeps a second message sent during the read for after the first", async () => {
    const result = await opened();
    const release = holdReads();
    act(() => {
      result.current.runs.send("old", "first");
      result.current.runs.send("old", "second");
    });
    await release();
    expect(pending).toHaveLength(1);
    expect(asked(0)).toEqual(["question", "answer", "first"]);
    await act(async () => {
      pending[0].host.onPatch?.({ content: "one", textContent: "one", steps: [] });
      pending[0].resolve(reply("one"));
    });
    await waitFor(() => expect(pending).toHaveLength(2));
    expect(asked(1)).toEqual(["question", "answer", "first", "one", "second"]);
  });
});

describe("a paired device writing to a chat still on disk", () => {
  async function paired() {
    const result = await opened();
    const host = createRemoteHost(() => ({
      store: result.current.store,
      runs: result.current.runs,
      workspaces,
      environment,
      indexedWorkspaces: [],
      settings,
      settingsUnread: false,
      model: "qwen3:8b",
      commandsOutside: false,
      smart: "ready",
      setPermissionMode: () => {},
      updateSettings: () => {},
      selectChatModel: () => {},
    }));
    let id = 0;
    const send = () =>
      act(async () => host.handle({ deviceId: "phone", id: ++id, name: "chats.send", args: { chatId: "old", text: "next", attachments: [] } } as RemoteCall));
    return send;
  }

  it("continues the chat with its messages", async () => {
    const send = await paired();
    await send();
    await waitFor(() => expect(pending).toHaveLength(1));
    expect(asked(0)).toEqual(["question", "answer", "next"]);
    expect(disk.replies.at(-1)).toMatchObject({ value: null });
  });

  it("is told when the chat cannot be read, and can try again", async () => {
    const send = await paired();
    disk.fails = true;
    await send();
    expect(disk.replies.at(-1)).toMatchObject({ error: "not_read" });
    expect(pending).toHaveLength(0);
    disk.fails = false;
    await send();
    await waitFor(() => expect(pending).toHaveLength(1));
  });
});

describe("a paired device's message still waiting for its chat", () => {
  function hostOf(result: Awaited<ReturnType<typeof opened>>, runs: object) {
    const host = createRemoteHost(() => ({
      store: result.current.store,
      runs: { ...result.current.runs, ...runs },
      workspaces,
      environment,
      indexedWorkspaces: [],
      settings,
      settingsUnread: false,
      model: "qwen3:8b",
      commandsOutside: false,
      smart: "ready",
      setPermissionMode: () => {},
      updateSettings: () => {},
      selectChatModel: () => {},
    }));
    let id = 0;
    const send = (deviceId: string, text: string) =>
      host.handle({ deviceId, id: ++id, name: "chats.send", args: { chatId: "old", text, attachments: [] } } as RemoteCall);
    return { host, send };
  }

  it("is refused and leaves nothing on the chat when the chat is stopped", async () => {
    const result = await opened();
    const release = holdReads();
    const setChatContext = vi.fn(result.current.runs.setChatContext);
    const { send } = hostOf(result, { setChatContext });
    let sent: unknown;
    act(() => {
      sent = send("phone", "next");
      result.current.runs.stop("old");
    });
    await release();
    await act(async () => void (await sent));
    expect(pending).toHaveLength(0);
    expect(disk.replies.at(-1)).toMatchObject({ error: "stopped" });
    expect(setChatContext).toHaveBeenLastCalledWith("old", null);
  });

  it("stays its own device's when another one was sent first and the runtime keeps no devices", async () => {
    const result = await opened();
    const release = holdReads();
    const removeQueued = vi.fn();
    const queued = [{ id: "q1", content: "second" }];
    const { host, send } = hostOf(result, { keepDevices: undefined, send: vi.fn(), getQueues: () => ({ old: queued }), removeQueued });
    let sent: unknown[] = [];
    act(() => {
      sent = [send("phone", "first"), send("tablet", "second")];
    });
    await release();
    await act(async () => void (await Promise.all(sent)));
    act(() => host.keep(["phone"], ["phone"]));
    expect(removeQueued).toHaveBeenCalledWith("old", "q1");
  });
});

describe("a failed chat left on disk", () => {
  const session = (failed: boolean) =>
    ({ id: "c", title: "c", updatedAt: 1, isGenerating: false, messages: [{ id: "a", role: "assistant", content: "", failed }] }) as ChatSession;

  it("still shows as failed, when unloaded here and when listed after a restart", () => {
    const unloaded = withoutMessages(session(true), 1);
    expect(chatStatus(unloaded, false)).toBe("failed");
    expect(chatStatus(withoutMessages({ ...unloaded, messages: null as never }, 1), false)).toBe("failed");
    expect(chatStatus(withoutMessages(session(false), 1), false)).toBe("done");
  });
});
