// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import type { AgentHost, AgentRequest, AgentResult } from "../agent/agentLoop";
import type { TaskHost } from "../agent/taskManager";
import type { ToolContext, ToolEnvironment } from "../tools/registry";
import { translations } from "../translations";
import type { BrowserCaller, BrowserConsentEvent, BrowserResult, ChatSession } from "../types";

/** Stopping a turn, or deleting its chat, takes down the question its browser step has open, and no other. */

const ENVIRONMENT: ToolEnvironment = { webMode: "on", codeExecution: false, libraryReady: false };
/** The signal a tool gets, by chat. A child run's own stop fires a signal of its own. */
const child = new Map<string, AbortController>();
let turns = 0;

vi.mock("../agent/agentLoop", () => ({
  KEEP_ALIVE: "30m",
  /** A turn that does one thing: it clicks in the browser. */
  runAgentTurn: async (request: AgentRequest, _host: AgentHost) => {
    turns += 1;
    const own = new AbortController();
    request.signal.addEventListener("abort", () => own.abort());
    child.set(request.chatId!, own);
    const context = {
      t: (key: string) => key,
      settings: {},
      chatId: request.chatId,
      pushStep: () => {},
      patchStep: () => {},
      syncSteps: () => {},
      newId: () => `${request.chatId}-${turns}`,
      signal: own.signal,
      memo: new Map(),
    } as unknown as ToolContext;
    const content = String(await runTool("browser_click", { ref: "e1" }, context, ENVIRONMENT));
    return { steps: [], textContent: content, content, exhausted: false, outOfContext: false } as unknown as AgentResult;
  },
}));

const { createTaskManager } = await import("../agent/taskManager");
const { registerBuiltinTools } = await import("../tools/builtin");
const { resetRegistry, runTool } = await import("../tools/registry");
const { default: BrowserConsentCards } = await import("../chat/BrowserConsentCard");
const { useSiteQuestions } = await import("../app/useSiteQuestions");

const STOPPED: BrowserResult<never> = { ok: false, error: { code: "stopped", message: "Stopped." } } as BrowserResult<never>;

let push: (event: BrowserConsentEvent) => void;
/** What Rust holds: the steps that wait for the user's word, by id. */
let waiting: Map<string, (reply: BrowserResult<never>) => void>;
const stopStep = vi.fn(async (stepId: string) => {
  const end = waiting.get(stepId);
  waiting.delete(stepId);
  if (end) {
    push({ id: `question-of-${stepId}`, settled: true });
    end(STOPPED);
  }
  return { success: Boolean(end) };
});
const browserClick = vi.fn(
  (_target: unknown, _options: unknown, caller: BrowserCaller) =>
    new Promise<BrowserResult<never>>((resolve) => {
      waiting.set(caller.stepId, resolve);
      push({ id: `question-of-${caller.stepId}`, host: `${caller.chatId}.test`, reason: { kind: "form" }, chatId: caller.chatId });
    }),
);

function Shell() {
  const { questions, settle } = useSiteQuestions();
  return <BrowserConsentCards questions={questions} chatId="trip" titleOf={(id) => id} onSettled={settle} t={(key) => translations.en[key]} />;
}

function manager() {
  const sessions = new Map<string, ChatSession>();
  const host = {
    getModel: () => "qwen3:8b",
    getSettings: () => ({ customInstructions: [] }),
    getEnvironment: () => ENVIRONMENT,
    getWorkspaceId: () => "default",
    getPermission: () => ({ mode: "auto", grants: [] }),
    onGrant: () => {},
    getSession: (id: string) => sessions.get(id),
    addSession: (session: ChatSession) => sessions.set(session.id, session),
    updateSession: (id: string, update: (session: ChatSession) => ChatSession) => {
      const session = sessions.get(id);
      if (session) sessions.set(id, update(session));
    },
    patchActiveMessage: () => {},
    t: (key: string) => key,
  } as unknown as TaskHost;
  return createTaskManager(host);
}

const hosts = () => screen.queryAllByRole("alertdialog").map((card) => /(trip|bike)\.test/.exec(card.textContent ?? "")?.[0]);

/** Two chats that each wait for the user's word about an action. */
async function twoQuestions() {
  render(<Shell />);
  const runs = manager();
  await act(async () => {
    runs.send("trip", "Book the train");
    runs.send("bike", "Find a bike");
  });
  await vi.waitFor(() => expect(waiting.size).toBe(2));
  expect(hosts().sort()).toEqual(["bike.test", "trip.test"]);
  return runs;
}

beforeEach(() => {
  waiting = new Map();
  turns = 0;
  child.clear();
  stopStep.mockClear();
  browserClick.mockClear();
  resetRegistry();
  registerBuiltinTools();
  (window as unknown as { draggy: unknown }).draggy = {
    browserClick,
    browserAgent: {
      stopStep,
      onConsent: (callback: typeof push) => {
        push = callback;
        return () => {};
      },
    },
  };
});

afterEach(cleanup);

describe("a site question and its turn", () => {
  it.each([
    ["Stop", (runs: ReturnType<typeof manager>) => runs.stop("trip")],
    ["deleting the chat", (runs: ReturnType<typeof manager>) => runs.forget("trip")],
  ])("goes with %s, and the other chat's stays", async (_name, end) => {
    const runs = await twoQuestions();
    await act(async () => end(runs));
    expect(stopStep.mock.calls).toEqual([["trip-1"]]);
    expect(hosts()).toEqual(["bike.test"]);
    expect([...waiting.keys()]).toEqual(["bike-2"]);
  });

  it("goes when a new turn takes the place of the one that asked", async () => {
    const runs = await twoQuestions();
    await act(async () => runs.regenerate("trip"));
    await vi.waitFor(() => expect([...waiting.keys()]).toEqual(["bike-2", "trip-3"]));
    expect(stopStep.mock.calls).toEqual([["trip-1"]]);
    expect(hosts()).toHaveLength(2);
  });

  it("goes when only the child run that asked is stopped", async () => {
    await twoQuestions();
    await act(async () => child.get("bike")!.abort());
    expect(hosts()).toEqual(["trip.test"]);
  });

  it("all go when every turn is stopped", async () => {
    const runs = await twoQuestions();
    await act(async () => runs.stopAll());
    expect(hosts()).toEqual([]);
  });

  it("asks nothing for a step whose turn was stopped before it began", async () => {
    const stopped = new AbortController();
    stopped.abort();
    const context = { t: (key: string) => key, settings: {}, pushStep: () => {}, patchStep: () => {}, syncSteps: () => {}, newId: () => "late", signal: stopped.signal, memo: new Map() } as unknown as ToolContext;
    await runTool("browser_click", { ref: "e1" }, context, ENVIRONMENT);
    expect(browserClick).not.toHaveBeenCalled();
  });

  it("leaves a step alone that ended before the stop", async () => {
    browserClick.mockResolvedValueOnce({ ok: true, title: "t", url: "u" } as never);
    const later = new AbortController();
    const context = { t: (key: string) => key, settings: {}, pushStep: () => {}, patchStep: () => {}, syncSteps: () => {}, newId: () => "done", signal: later.signal, memo: new Map() } as unknown as ToolContext;
    await runTool("browser_click", { ref: "e1" }, context, ENVIRONMENT);
    later.abort();
    expect(stopStep).not.toHaveBeenCalled();
  });
});
