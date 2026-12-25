// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { AgentHost, AgentRequest, AgentResult, OutOfContextInfo } from "../agent/agentLoop";
import type { Routine } from "../routines/store";
import type { ToolEnvironment } from "../tools/registry";
import type { AppSettings, Workspace } from "../types";

/** How a routine's run ends: under its own permission to the last pass, and with a status that says what happened. */

const pending = vi.hoisted(() => [] as { request: AgentRequest; host: AgentHost; resolve: (result: AgentResult) => void }[]);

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
const workspaces = [{ id: "project", name: "App", kind: "project", rootPath: "/app" }] as unknown as Workspace[];
const t = (key: string) => key;
const CUT: OutOfContextInfo = { loaded: 4096, modelMax: 32768, used: 4096, canGrow: true };

const routine: Routine = {
  id: "daily",
  name: "Daily report",
  prompt: "Report on the open issues.",
  schedule: "every day at 9",
  cron: "0 9 * * *",
  workspaceId: "project",
  permissionMode: "plan",
  enabled: false,
  createdAt: 0,
  lastRunAt: null,
  lastStatus: null,
  lastChatId: null,
};

function started(model: string | null) {
  const statuses: (string | null)[] = [];
  const settings = { customInstructions: [], routines: [routine], permissionRules: [], libraryEnabled: false } as unknown as AppSettings;
  const { result } = renderHook(() => {
    const store = useSessions();
    const runs = useAgentRuns({
      model,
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
    const updateSettings = (patch: Partial<AppSettings>) => void statuses.push(patch.routines![0].lastStatus);
    const background = useBackgroundChats({ store, runs, workspaces, environment, indexedWorkspaces: [], settings, updateSettings, ready: false, t });
    return { store, background };
  });
  return { result, statuses };
}

const reply = (over: Partial<AgentResult>) =>
  ({ steps: [], content: "", textContent: "", exhausted: false, outOfContext: false, aborted: false, ...over }) as unknown as AgentResult;

async function run(model: string | null) {
  const { result, statuses } = started(model);
  await waitFor(() => expect(result.current.store.hydrated).toBe(true));
  await act(async () => result.current.background.startRoutine("daily"));
  return { statuses };
}

afterEach(() => {
  cleanup();
  localStorage.clear();
  pending.length = 0;
});

describe("a routine's run", () => {
  it("goes on under the routine's own permission after the context cut its reply, and is done once", async () => {
    const { statuses } = await run("qwen3:8b");
    expect(pending[0].request.permission?.mode).toBe("plan");
    await act(async () => {
      pending[0].host.onOutOfContext(true, CUT);
      pending[0].resolve(reply({ textContent: "Half a", outOfContext: true, ending: "contextFull" }));
    });
    await waitFor(() => expect(pending).toHaveLength(2));
    expect(pending[1].request.isContinuation).toBe(true);
    expect(pending[1].request.permission?.mode).toBe("plan");
    expect(pending[1].host.unattended).toBe(true);
    expect(statuses).toEqual(["running"]);

    await act(async () => pending[1].resolve(reply({ textContent: "Half a report." })));
    await waitFor(() => expect(statuses).toEqual(["running", "done"]));
  });

  it("ends as failed when there is no model to run it", async () => {
    const { statuses } = await run(null);
    expect(pending).toHaveLength(0);
    expect(statuses).toEqual(["running", "failed"]);
  });
});
