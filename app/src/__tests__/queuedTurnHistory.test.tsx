// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { AppSettings } from "../types";

/** A message queued during a reply goes out after it, with the real session store behind the turns. */

const pending = vi.hoisted(() => [] as { request: AgentRequest; host: AgentHost; resolve: (result: AgentResult) => void }[]);

vi.hoisted(() => {
  (window as unknown as { draggy: unknown }).draggy = {
    db: {
      saveChat: async () => ({ success: true }),
      loadChats: async () => ({ success: true, chats: [] }),
      get: async () => ({ value: "done" }),
      set: async () => ({ success: true }),
    },
  };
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

function useHarness() {
  const store = useSessions();
  const runs = useAgentRuns({
    model: "qwen3:8b",
    settings: { customInstructions: [] } as unknown as AppSettings,
    environment: { webMode: "off", codeExecution: false, libraryReady: false },
    workspaceId: "default",
    permission: { mode: "auto", grants: [] },
    onGrant: () => {},
    onFinished: () => {},
    t: (key) => key,
    getSession: store.getSession,
    addSession: store.addSession,
    updateSession: store.updateSession,
    patchActiveMessage: store.patchActiveMessage,
  });
  return { store, runs };
}

const reply = (text: string) =>
  ({ steps: [], content: text, textContent: text, exhausted: false, outOfContext: false }) as unknown as AgentResult;

afterEach(() => {
  cleanup();
  pending.length = 0;
});

describe("a message queued during a reply", () => {
  it("is sent with the reply it waited for", async () => {
    const { result } = renderHook(() => useHarness());
    await waitFor(() => expect(result.current.store.hydrated).toBe(true));

    act(() => result.current.runs.send("chat-q", "Name a colour."));
    await waitFor(() => expect(pending).toHaveLength(1));
    act(() => pending[0].host.onPatch?.({ content: "Bl", textContent: "Bl", steps: [] }));
    act(() => result.current.runs.enqueue("chat-q", "Why that one?"));

    await act(async () => {
      pending[0].host.onPatch?.({ content: "Blue, like the sea.", textContent: "Blue, like the sea.", steps: [] });
      pending[0].resolve(reply("Blue, like the sea."));
    });
    await waitFor(() => expect(pending).toHaveLength(2));

    const sent = pending[1].request.messages.map(({ role, content }) => ({ role, content }));
    expect(sent).toEqual([
      { role: "user", content: "Name a colour." },
      { role: "assistant", content: "Blue, like the sea." },
      { role: "user", content: "Why that one?" },
    ]);
    const shown = result.current.store.getSession("chat-q")?.messages.map((message) => message.content);
    expect(shown?.slice(0, 2)).toEqual(["Name a colour.", "Blue, like the sea."]);
  });
});
