// @vitest-environment jsdom
import fs from "node:fs";
import path from "node:path";
import { useSyncExternalStore } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import type { CoreAgentEvent, CoreEventBody } from "../agent/coreBridge";
import type { TaskHost } from "../agent/taskManager";
import { isSubagentRunning } from "../agent/subagentStop";
import WorkBlock from "../chat/WorkBlock";
import { defaultSettings } from "../app/settings";
import type { SearchStep } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";

/** A subagent run by the app's Rust loop must look and answer like one the web loop runs: the card stops its own
 * child, its conversation takes messages while it runs, and nothing stays interactive once the parent turn ends. */

vi.mock("../llama", async (original) => ({
  ...(await original<typeof import("../llama")>()),
  getModelInfo: async () => ({ contextLength: 32768, capabilities: ["tools"], parameterCount: null, quantization: null }),
}));

const { createCoreTaskManager } = await import("../agent/coreTaskManager");

/** Written by `a_subagent_life_reads_as_the_window_expects` in `src-tauri/src/agent/tests.rs`. */
const RECORDING = path.resolve(import.meta.dirname, "../../../shared/fixtures/agentevents/subagent.json");
const recorded = (JSON.parse(fs.readFileSync(RECORDING, "utf8")) as { cases: { expected: CoreAgentEvent[] }[] }).cases[0].expected;
const STEP_ID = "run-1-3";
const NOTE = "Also check the host.";

const translate = (key: string) => key;

let fake: FakeApi;

beforeEach(() => {
  fake = installFakeDraggyApi();
});

let stopListening: (() => void) | undefined;

afterEach(() => {
  stopListening?.();
  stopListening = undefined;
  cleanup();
  clearFakeDraggyApi();
});

/** The steps the parent turn shows, as the chat keeps them. */
function stepStore() {
  let steps: SearchStep[] = [];
  const listeners = new Set<() => void>();
  return {
    set: (next: SearchStep[]) => {
      steps = next;
      listeners.forEach((listener) => listener());
    },
    subscribe: (listener: () => void) => {
      listeners.add(listener);
      return () => void listeners.delete(listener);
    },
    get: () => steps,
  };
}

function startTurn() {
  const store = stepStore();
  const recordMetrics = vi.fn();
  const host = {
    getModel: () => "@scripted/model",
    getSettings: () => defaultSettings,
    getEnvironment: () => ({ webMode: "off", codeExecution: false, libraryReady: false }),
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "auto" as const, grants: [] }),
    onGrant: vi.fn(),
    getSession: () => undefined,
    addSession: vi.fn(),
    updateSession: vi.fn(),
    patchActiveMessage: vi.fn(),
    recordMetrics,
    t: translate,
  } satisfies TaskHost;
  // Rust writes the reply and sends each write with the chat's revision; the store shows its steps.
  const manager = createCoreTaskManager(host, {
    applyStored: vi.fn(),
    applyTurnPatch: (event) => {
      if (event.type === "patch" || event.type === "steps") store.set(event.steps);
    },
    onSaveFailed: vi.fn(),
    onNotRead: vi.fn(),
  });
  stopListening = manager.start!();

  function Card() {
    const steps = useSyncExternalStore(store.subscribe, store.get);
    const card = steps.find((step) => step.type === "subagent");
    return card ? <WorkBlock step={card} t={translate} /> : null;
  }
  render(<Card />);
  return { recordMetrics };
}

const WRITES = new Set(["patch", "steps", "metrics", "outOfContext", "plan"]);

/** A sender of recorded events under run `run-1`, with a revision on each write as Rust sends it. */
async function coreRun() {
  await vi.waitFor(() => expect(fake.agentCalls.some((call) => call.channel === "task")).toBe(true));
  let revision = 0;
  const emit = (event: CoreAgentEvent | CoreEventBody) =>
    act(() =>
      fake.agentEvents.emit({
        ...event,
        runId: "run-1",
        chatId: "chat-1",
        ...(WRITES.has(event.type) ? { revision: ++revision, messageId: "r1" } : {}),
      } as CoreAgentEvent),
    );
  return { emit };
}

/** Plays the recording up to and including the first event `stop` matches, and returns the rest. */
function play(events: CoreAgentEvent[], emit: (event: CoreAgentEvent) => void, stop: (event: CoreAgentEvent) => boolean) {
  const at = events.findIndex(stop);
  expect(at).toBeGreaterThanOrEqual(0);
  for (const event of events.slice(0, at + 1)) emit(event);
  return events.slice(at + 1);
}

const runningCard = (event: CoreAgentEvent) => event.type === "steps" && event.steps[0].subagent?.status === "running";
const calls = (channel: FakeApi["agentCalls"][number]["channel"]) =>
  fake.agentCalls.filter((call) => call.channel === channel).map((call) => call.payload);

describe("a subagent of the app's Rust loop", () => {
  it("stops its own child from the card, queued or running", async () => {
    startTurn();
    const { emit } = await coreRun();
    // Rust names the child stoppable in an event of its own, after the queued card's steps.
    const rest = play(recorded, emit, (event) => event.type === "subagentState");
    expect(screen.getByText("subagentQueued")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "subagentStop" }));
    play(rest, emit, runningCard);
    expect(screen.getByText("subagentRunning")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "subagentStop" }));
    expect(calls("stopSubagent")).toEqual([{ stepId: STEP_ID }, { stepId: STEP_ID }]);
  });

  it("takes a message while live, shows it waiting, then as the steer the child read", async () => {
    startTurn();
    const { emit } = await coreRun();
    let rest = play(recorded, emit, runningCard);
    fireEvent.click(screen.getByRole("button", { name: "subagentOpenChat" }));
    const dialog = screen.getByRole("dialog");
    expect(within(dialog).getByRole("log", { name: "subagentConversation" }).textContent).toContain("Find the port");
    const box = within(dialog).getByRole("textbox", { name: "subagentMessageLabel" });
    fireEvent.change(box, { target: { value: `  ${NOTE}  ` } });
    fireEvent.click(within(dialog).getByRole("button", { name: "send" }));
    expect(calls("messageSubagent")).toEqual([{ stepId: STEP_ID, text: NOTE }]);
    expect((box as HTMLTextAreaElement).value).toBe("");

    rest = play(rest, emit, (event) => event.type === "subagentState" && event.pending.length > 0);
    const waiting = within(dialog).getByRole("list", { name: "subagentMessagesWaiting" });
    expect(within(waiting).getByText(NOTE)).toBeTruthy();

    rest = play(rest, emit, (event) => event.type === "steps" && event.steps[0].subagent?.steps.some((step) => step.type === "steer") === true);
    expect(within(dialog).queryByRole("list", { name: "subagentMessagesWaiting" })).toBeNull();
    expect(within(dialog).getByRole("log", { name: "subagentConversation" }).textContent).toContain(NOTE);
    expect(within(dialog).getByRole("textbox", { name: "subagentMessageLabel" })).toBeTruthy();

    for (const event of rest) emit(event);
    // Done, the child reads as a finished conversation: no message box, and the whole answer past the summary cut.
    const done = recorded.find((event) => event.type === "done");
    const card = done?.type === "done" ? done.result.steps[0].subagent : undefined;
    expect(card?.summary?.endsWith("[summary cut]")).toBe(true);
    const lastLine = card?.reply?.trim().split("\n").at(-1) ?? "";
    expect(card?.summary).not.toContain(lastLine);
    expect(within(dialog).queryByRole("textbox")).toBeNull();
    expect(within(dialog).getByRole("status").textContent).toBe("subagentChatReadOnly");
    expect(dialog.textContent).toContain(lastLine);
  });

  it.each(["failed", "done"] as const)("leaves no card interactive once the parent turn has %s", async (end) => {
    const { recordMetrics } = startTurn();
    const { emit } = await coreRun();
    play(recorded, emit, runningCard);
    const metrics = { promptTokens: 10, responseTokens: 2, totalMs: 5, model: "@cloud/other" };
    emit({ type: "childMetrics", metrics } as CoreEventBody);
    await vi.waitFor(() => expect(recordMetrics).toHaveBeenCalledWith(expect.objectContaining({ model: "@cloud/other", promptTokens: 10 })));
    expect(isSubagentRunning(STEP_ID)).toBe(true);
    expect(screen.getByRole("button", { name: "subagentStop" })).toBeTruthy();

    // The parent ends without the child's own last word, as when its thread fails.
    const last = recorded.find((event) => event.type === "done")!;
    emit(end === "failed" ? { type: "failed", message: "The turn stopped on an internal error." } : last);
    expect(isSubagentRunning(STEP_ID)).toBe(false);
    expect(screen.queryByRole("button", { name: "subagentStop" })).toBeNull();
  });
});
