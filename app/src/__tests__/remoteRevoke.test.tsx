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

const wait = (ms = 30) => act(async () => { await new Promise((resolve) => setTimeout(resolve, ms)); });

function mountApp(screen = "p1") {
  const sessions = new Map<string, ChatSession>();
  const makeWorkspace = (id: string, kind: "default" | "project"): Workspace =>
    ({ id, name: id, kind, rootPath: kind === "project" ? `/work/${id}` : null, permissionMode: "auto", settings: {}, grants: [] }) as unknown as Workspace;
  let workspaces: Workspace[] = [makeWorkspace("default", "default"), makeWorkspace("p1", "project"), makeWorkspace("p2", "project")];
  let settings = { ...defaultSettings, permissionRules: [], codeModel: "gemma", modelName: "gemma" } as AppSettings;
  let onCall: (call: RemoteCall) => void = () => {};
  let onStatus: (status: { devices: { id: string; online: boolean }[] }) => void = () => {};
  let rerender: (() => void) | null = null;
  let runs!: AgentRuns;
  const pushed: { deviceId: string; name: string; value: unknown }[] = [];
  window.draggy = {
    remote: {
      onCall: (handler: typeof onCall) => { onCall = handler; return () => {}; },
      onStatus: (handler: typeof onStatus) => { onStatus = handler; return () => {}; },
      reply: async () => {},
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
      settingsUnread: false,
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

const offline = [{ id: "phone", online: false }];
it("a phone that went offline first: unpairing it stops its running reply", async () => {
  const w = mountApp();
  await w.call("chats.create", { workspaceId: "p1", text: "from phone", attachments: [] });
  expect(w.runs().running.length).toBe(1);
  await w.status(offline); await wait();
  expect(w.runs().running.length).toBe(1);
  await w.status([]); await wait();
  expect(w.runs().running).toEqual([]);
});
it("does the same for its queued message behind the computer's reply", async () => {
  const w = mountApp();
  await act(async () => w.runs().send("c", "desk")); await wait();
  await w.call("chats.send", { chatId: "c", text: "phone queued", attachments: [] });
  await w.status(offline); await wait();
  await w.status([]); await wait();
  expect({ running: w.runs().running, queue: (w.runs().queues.c ?? []).map((q) => q.content) }).toEqual({ running: ["c"], queue: [] });
});
it("a routine's end isn't reported while its reply runs, when a queued message is removed", async () => {
  const w = mountApp();
  const ended = vi.fn();
  await act(async () => { w.runs().setChatContext("r", { workspaceId: "p1", permission: { mode: "auto", grants: [] }, onEnded: ended, endsWithTurn: true } as never); w.runs().send("r", "routine"); }); await wait();
  await act(async () => w.runs().enqueue("r", "extra")); await wait();
  const item = w.runs().queues.r[0].id;
  await act(async () => w.runs().removeQueued("r", item)); await wait();
  expect(w.runs().running).toEqual(["r"]);
  expect(ended).not.toHaveBeenCalled();
});
