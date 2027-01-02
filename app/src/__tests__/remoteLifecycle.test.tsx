// @vitest-environment jsdom
import { act, cleanup, render } from "@testing-library/react";
import { useReducer } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import { rulesFor } from "../agent/permissionRules";
import { defaultSettings } from "../app/settings";
import type { AppSettings, ChatSession, MessageVersion, PermissionMode, RemoteCall, Workspace } from "../types";

const pending = vi.hoisted(() => [] as { request: AgentRequest; host: AgentHost; resolve: (result: AgentResult) => void }[]);
vi.mock("../agent/agentLoop", () => ({
  KEEP_ALIVE: "30m",
  runAgentTurn: (request: AgentRequest, host: AgentHost) => new Promise<AgentResult>((resolve) => pending.push({ request, host, resolve })),
}));
vi.mock("../ai/providers", async (orig) => ({ ...((await orig()) as object), listAllModels: async () => [] }));
const { useAgentRuns } = await import("../app/useAgentRuns");
const { useRemoteHost } = await import("../remote/useRemoteHost");
import type { AgentRuns } from "../app/useAgentRuns";

const done = { steps: [], textContent: "done", content: "done", exhausted: false, outOfContext: false } as unknown as AgentResult;
const wait = (ms = 30) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });
const mode = (index: number) => pending[index].host.permissionMode?.() ?? pending[index].request.permission!.mode;

function mountApp(screen = "p1") {
  const sessions = new Map<string, ChatSession>();
  const makeWorkspace = (id: string, kind: "default" | "project"): Workspace =>
    ({ id, name: id, kind, rootPath: kind === "project" ? `/work/${id}` : null, permissionMode: "auto", settings: {}, grants: [] }) as unknown as Workspace;
  let workspaces: Workspace[] = [makeWorkspace("default", "default"), makeWorkspace("p1", "project"), makeWorkspace("p2", "project")];
  let settings = { ...defaultSettings, permissionRules: [], codeModel: "gemma", modelName: "gemma" } as AppSettings;
  let settingsUnread = false;
  let onCall: (call: RemoteCall) => void = () => {};
  let onStatus: (status: { devices: { id: string; online: boolean }[] }) => void = () => {};
  let rerender: (() => void) | null = null;
  let runs!: AgentRuns;
  const pushed: { deviceId: string; name: string; value: unknown }[] = [];
  const replies: { error?: string }[] = [];
  window.draggy = {
    remote: {
      onCall: (handler: typeof onCall) => { onCall = handler; return () => {}; },
      onStatus: (handler: typeof onStatus) => { onStatus = handler; return () => {}; },
      reply: async (answer: (typeof replies)[number]) => void replies.push(answer),
      push: async (item: (typeof pushed)[number]) => void pushed.push(item),
    },
    shell: { onData: () => () => {}, onExit: () => () => {}, close: async () => {} },
  } as unknown as typeof window.draggy;

  const store = {
    get sessions() { return [...sessions.values()]; },
    getSession: (id: string) => sessions.get(id),
    addSession: (session: ChatSession) => { sessions.set(session.id, session); rerender?.(); },
    updateSession: (id: string, update: (session: ChatSession) => ChatSession) => {
      const current = sessions.get(id);
      if (current) { sessions.set(id, update(current)); rerender?.(); }
    },
    deleteSession: (id: string) => { sessions.delete(id); rerender?.(); },
    patchActiveMessage: (id: string, patch: Partial<MessageVersion>) => {
      const current = sessions.get(id);
      if (!current) return;
      const messages = current.messages.slice();
      messages[messages.length - 1] = { ...messages.at(-1)!, ...patch };
      sessions.set(id, { ...current, messages });
      rerender?.();
    },
  };
  let onScreen = screen;

  function App() {
    const [, bump] = useReducer((count: number) => count + 1, 0);
    rerender = bump;
    const active = workspaces.find((one) => one.id === onScreen)!;
    runs = useAgentRuns({
      model: "gemma",
      settings,
      environment: { webMode: "off" } as never,
      workspaceId: active.id,
      permission: { mode: active.permissionMode as PermissionMode, grants: [], rules: rulesFor(settings.permissionRules, active, workspaces) },
      projectModes: Object.fromEntries(workspaces.map((one) => [one.id, one.permissionMode as PermissionMode])),
      onGrant: () => {},
      onFinished: () => {},
      t: (key: string) => key,
      getSession: store.getSession,
      addSession: store.addSession,
      updateSession: store.updateSession,
      patchActiveMessage: store.patchActiveMessage,
    });
    useRemoteHost({
      ready: true,
      store,
      runs,
      workspaces,
      setPermissionMode: (id: string, next: PermissionMode) => {
        workspaces = workspaces.map((one) => (one.id === id ? { ...one, permissionMode: next } : one));
        bump();
      },
      environment: { webMode: "off" } as never,
      indexedWorkspaces: [],
      settings,
      settingsUnread,
      updateSettings: () => {},
      model: "gemma",
      selectChatModel: () => {},
    });
    return null;
  }

  render(<App />);
  let id = 0;
  const call = async (name: string, args: unknown, deviceId = "phone") => {
    await act(async () => {
      onCall({ deviceId, id: ++id, name, args } as RemoteCall);
      await new Promise((resolve) => setTimeout(resolve, 30));
    });
  };
  return {
    sessions,
    pushed,
    replies,
    setUnread: async (unread: boolean) => { settingsUnread = unread; await act(async () => { rerender?.(); }); },
    call,
    runs: () => runs,
    status: (devices: { id: string; online: boolean }[]) => act(async () => { onStatus({ devices }); }),
    show: async (workspaceId: string) => { onScreen = workspaceId; await act(async () => { rerender?.(); }); },
    setSettings: async (patch: Partial<AppSettings>) => { settings = { ...settings, ...patch }; await act(async () => { rerender?.(); }); },
  };
}

beforeEach(() => {
  pending.length = 0;
  localStorage.clear();
});
afterEach(cleanup);

it("asks connected devices to resync when the remote host mounts after a reload", () => {
  const world = mountApp();
  expect(world.pushed).toContainEqual({ deviceId: "", name: "resync", value: null });
});

it("answers no phone while the settings cannot be read, and asks it back once they are", async () => {
  const world = mountApp();
  await world.setUnread(true);

  await world.call("chats.send", { chatId: "c", text: "start", attachments: [] });
  expect(world.replies.at(-1)?.error).toBe("settings_unread");
  expect(pending).toHaveLength(0);

  world.pushed.length = 0;
  await world.setUnread(false);
  expect(world.pushed).toContainEqual({ deviceId: "", name: "resync", value: null });
  await world.call("chats.send", { chatId: "c", text: "start", attachments: [] });
  expect(world.replies.at(-1)?.error).not.toBe("settings_unread");
});

it("clears phone context on unqueue so the computer uses its own later settings", async () => {
  const world = mountApp();
  await act(async () => world.runs().send("c", "desk"));
  await wait();
  await world.call("chats.send", { chatId: "c", text: "never mind", attachments: [] });
  await world.call("chats.unqueue", { chatId: "c", itemId: world.runs().queues.c[0].id });
  expect(world.runs().queues.c).toBeUndefined();
  await act(async () => pending[0].resolve(done));
  await wait();
  await world.setSettings({ customInstructions: ["CHANGED LATER"] });
  await act(async () => world.runs().send("c", "typed on the computer"));
  await wait();
  expect(pending[1].request.settings.customInstructions).toEqual(["CHANGED LATER"]);
});

it("applies a stricter mode to both computer and phone replies in an off-screen project", async () => {
  const computer = mountApp("p1");
  await act(async () => computer.runs().send("c", "desk"));
  await wait();
  await computer.show("p2");
  await computer.call("projects.permission", { workspaceId: "p1", mode: "ask" });
  expect(mode(0)).toBe("ask");
});

it("stops only the revoked device's running or queued work without touching the computer's reply", async () => {
  const world = mountApp();
  await act(async () => world.runs().send("c", "desk"));
  await wait();
  await world.call("chats.send", { chatId: "c", text: "from phone", attachments: [] });
  await world.status([]);
  await wait();
  expect(world.runs().queues.c).toBeUndefined();
  expect(world.runs().running).toEqual(["c"]);
});

it("keeps tracking a queued phone reply after an unqueue tapped twice", async () => {
  const world = mountApp();
  await world.call("chats.create", { workspaceId: "p1", text: "A", attachments: [] });
  const chatId = [...world.sessions.keys()][0];
  await world.call("chats.send", { chatId, text: "B", attachments: [] });
  await act(async () => pending[0].resolve(done));
  await wait();
  await world.call("chats.send", { chatId, text: "C", attachments: [] });
  const itemId = world.runs().queues[chatId][0].id;
  await world.call("chats.unqueue", { chatId, itemId });
  await world.call("chats.unqueue", { chatId, itemId });
  await world.status([]);
  await wait();
  expect(world.runs().running).toEqual([]);
});

it("drops a revoked device's parked and queued messages without touching other turns or devices", async () => {
  const world = mountApp();
  await act(async () => world.runs().send("desk", "desk busy"));
  await wait();
  await world.call("chats.create", { workspaceId: "p1", text: "A", attachments: [] }, "one");
  const parkedId = [...world.sessions.keys()].at(-1)!;
  await world.call("chats.send", { chatId: parkedId, text: "B from revoked phone", attachments: [] }, "one");
  await world.call("chats.send", { chatId: parkedId, text: "C from other phone", attachments: [] }, "two");
  await world.status([{ id: "two", online: true }]);
  await wait();
  expect((world.runs().queues[parkedId] ?? []).map((item) => item.content)).toEqual(["C from other phone"]);
  await act(async () => pending[0].resolve(done));
  await wait();
  expect(pending.map((item) => item.request.messages.at(-1)!.content)).toEqual(["desk busy", "C from other phone"]);
});

it("clears phone context when unqueuing behind another chat and keeps queued phone work across context cuts", async () => {
  const world = mountApp("p2");
  await world.call("chats.create", { workspaceId: "p1", text: "A", attachments: [] });
  const chatId = [...world.sessions.keys()].at(-1)!;
  await world.call("chats.send", { chatId, text: "B", attachments: [] });
  await act(async () => pending[0].host.onOutOfContext!(true, { loaded: 4096, modelMax: 131072, canGrow: true } as never));
  await act(async () => pending[0].resolve({ ...done, outOfContext: true } as never));
  await wait();
  await act(async () => pending[1].resolve(done));
  await wait();
  expect(pending).toHaveLength(3);
  expect(pending[2].request.messages.at(-1)!.content).toBe("B");
  expect(pending[2].request.workspaceId).toBe("p1");
});

it("stops a queued phone message after it starts behind a computer reply", async () => {
  const world = mountApp();
  await act(async () => world.runs().send("c", "desk"));
  await wait();
  await world.call("chats.send", { chatId: "c", text: "from phone", attachments: [] });
  await act(async () => pending[0].resolve(done));
  await wait();
  expect(pending[1].request.messages.at(-1)!.content).toBe("from phone");
  await world.status([]);
  await wait();
  expect(world.runs().running).toEqual([]);
});

it("removes a delayed queued item when the runtime has no keepDevices hook", async () => {
  const { createRemoteHost } = await import("../remote/host");
  const removeQueued = vi.fn();
  let queues: Record<string, { id: string; content: string }[]> = {};
  window.draggy = { remote: { reply: async () => {}, push: async () => {} } } as unknown as typeof window.draggy;
  const project = { id: "p1", name: "p1", kind: "project", rootPath: "/w", permissionMode: "ask", settings: {}, grants: [] };
  const deps = {
    store: { sessions: [], getSession: () => ({ id: "c", workspaceId: "p1", messages: [] }) },
    workspaces: [{ ...project, id: "default", kind: "default" }, project],
    environment: {},
    indexedWorkspaces: [],
    settings: { ...defaultSettings, codeModel: "m", modelName: "m" },
    model: "m",
    commandsOutside: false,
    runs: {
      running: ["c"],
      queues,
      getQueues: () => queues,
      setChatContext: vi.fn(),
      stop: vi.fn(),
      removeQueued,
      enqueue: () => {
        setTimeout(() => {
          queues = { c: [{ id: "q1", content: "x" }] };
        }, 5);
      },
    },
  };
  const host = createRemoteHost((() => deps) as never);
  await host.handle({ deviceId: "phone", id: 1, name: "chats.send", args: { chatId: "c", text: "x", attachments: [] } } as RemoteCall);
  await new Promise((resolve) => setTimeout(resolve, 20));
  host.keep([], []);
  expect(removeQueued).toHaveBeenCalledWith("c", "q1");
});
