// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { ToolEnvironment } from "../tools/registry";
import type { AppSettings, ChatSession, RemoteAppMessage, RemoteDeviceMessage, Workspace } from "../types";

/** A turn that starts in a chat still on disk reads it first, and gives way to whatever happens during the read. */

const pending = vi.hoisted(() => [] as { request: AgentRequest; host: AgentHost; resolve: (result: AgentResult) => void }[]);

const disk = vi.hoisted(() => {
  const state = {
    hold: null as Promise<void> | null,
    fails: false,
    sent: [] as RemoteAppMessage[],
    fromDevice: (_event: { deviceId: string; message: RemoteDeviceMessage }) => {},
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
      send: async (_deviceId: string, message: RemoteAppMessage) => void state.sent.push(message),
      status: async () => ({ devices: [{ id: "phone", workspaceId: "project" }] }),
      onMessage: (callback: typeof state.fromDevice) => {
        state.fromDevice = callback;
        return () => {};
      },
      onStatus: () => () => {},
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
const { useBackgroundChats } = await import("../app/useBackgroundChats");

const environment = { webMode: "off", codeExecution: false, libraryReady: false } as unknown as ToolEnvironment;
const settings = { customInstructions: [], routines: [], permissionRules: [], remoteMode: "chat", remoteWorkspaceId: "project" } as unknown as AppSettings;
const workspaces = [{ id: "project", name: "Project", kind: "project", rootPath: "/project" }] as unknown as Workspace[];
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
  useBackgroundChats({ store, runs, workspaces, environment, indexedWorkspaces: [], settings, updateSettings: () => {}, ready: store.hydrated, t });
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

beforeEach(() => localStorage.setItem("draggy_remote_chats", JSON.stringify({ phone: "old" })));

afterEach(() => {
  cleanup();
  localStorage.clear();
  pending.length = 0;
  disk.hold = null;
  disk.fails = false;
  disk.sent = [];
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
  const states = () => disk.sent.flatMap((message) => (message.t === "status" ? [message.working] : []));

  it("continues the chat with its messages and its own context", async () => {
    await opened();
    await act(async () => disk.fromDevice({ deviceId: "phone", message: { t: "prompt", text: "next" } as RemoteDeviceMessage }));
    await waitFor(() => expect(pending).toHaveLength(1));
    expect(asked(0)).toEqual(["question", "answer", "next"]);
    expect(states()).toEqual([true]);
  });

  it("is told when the chat cannot be read, and can try again", async () => {
    await opened();
    disk.fails = true;
    const send = () => act(async () => disk.fromDevice({ deviceId: "phone", message: { t: "prompt", text: "next" } as RemoteDeviceMessage }));
    await send();
    await waitFor(() => expect(states()).toEqual([true, false]));
    expect(disk.sent).toContainEqual({ t: "notice", text: "remoteChatNotRead" });
    expect(pending).toHaveLength(0);
    disk.fails = false;
    await send();
    await waitFor(() => expect(pending).toHaveLength(1));
  });
});
