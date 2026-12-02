// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { CompareView } from "../compare/CompareView";
import { isCloudModel, startCompare } from "../compare/startCompare";
import type { ChatContext } from "../agent/taskManager";
import type { ToolEnvironment } from "../tools/registry";
import { translations } from "../translations";
import type { ChatSession, TurnMetrics } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

const en = (key: string) => translations.en[key] ?? key;

beforeEach(() => {
  installFakeDraggyApi();
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

const chat = (over: Partial<ChatSession> = {}): ChatSession => ({
  id: "from",
  title: "Trip",
  messages: [
    { id: "u1", role: "user", content: "Plan a trip" },
    { id: "a1", role: "assistant", content: "Where to?" },
  ],
  updatedAt: 0,
  isGenerating: false,
  ...over,
});

function started(models: string[], from: ChatSession | undefined = chat()) {
  const added: ChatSession[] = [];
  const contexts = new Map<string, ChatContext | null>();
  const sends: [string, string][] = [];
  let next = 0;
  const entries = startCompare({
    from,
    workspaceId: "home",
    environment: { projectRoot: "/trip" } as ToolEnvironment,
    models,
    prompt: "And in winter?",
    isCloud: (model) => model.startsWith("@cloud"),
    rules: [],
    label: (model) => model,
    newId: () => `id-${next++}`,
    addSession: (session) => added.push(session),
    runs: {
      setChatContext: (chatId, context) => contexts.set(chatId, context),
      send: (chatId, content) => sends.push([chatId, content]),
    },
  });
  return { entries, added, contexts, sends };
}

describe("starting a compare", () => {
  it("makes one chat per model, each with its own model and the same history", () => {
    const { entries, added, contexts, sends } = started(["@cloud/a", "qwen.gguf", "@cloud/b"]);

    expect(entries.map((entry) => entry.model)).toEqual(["@cloud/a", "qwen.gguf", "@cloud/b"]);
    expect(added).toHaveLength(3);
    for (const session of added) expect(session.messages.map((m) => m.content)).toEqual(["Plan a trip", "Where to?"]);
    expect(new Set(added.map((session) => session.id)).size).toBe(3);
    expect(entries.map((entry) => contexts.get(entry.chatId))).toMatchObject([
      { model: "@cloud/a", cloud: true },
      { model: "qwen.gguf", cloud: false },
      { model: "@cloud/b", cloud: true },
    ]);
    expect(sends.map(([chatId, content]) => [chatId, content])).toEqual(entries.map((entry) => [entry.chatId, "And in winter?"]));
  });

  it("saves each column's model on its chat and leaves the original's alone", () => {
    const from = chat({ generation: { model: "screen.gguf", effort: "high" } });
    const { added } = started(["@cloud/a", "qwen.gguf"], from);
    expect(added.map((session) => session.generation)).toEqual([
      { model: "@cloud/a", effort: "high" },
      { model: "qwen.gguf", effort: "high" },
    ]);
    expect(from.generation).toEqual({ model: "screen.gguf", effort: "high" });
  });

  it("starts empty chats when the current one has nothing yet", () => {
    const { added } = started(["@cloud/a", "@cloud/b"], chat({ messages: [] }));
    expect(added.map((session) => [session.messages.length, session.workspaceId])).toEqual([
      [0, "home"],
      [0, "home"],
    ]);
  });

  it("runs each column in the source chat's project, whichever is on screen later", () => {
    const { entries, contexts } = started(["@cloud/a", "qwen.gguf"], chat({ workspaceId: "trip" }));
    for (const entry of entries) expect(contexts.get(entry.chatId)).toMatchObject({ workspaceId: "trip", environment: { projectRoot: "/trip" } });
  });

  it("counts only a provider that is not local as the cloud", () => {
    const instances = [
      { id: "openai", kind: "cloud" as const },
      { id: "ollama", kind: "local" as const },
      { id: "codex", kind: "account" as const },
    ];
    expect(["@openai/gpt", "@ollama/qwen", "@codex/x", "qwen.gguf", "@gone/x"].map((model) => isCloudModel(model, instances))).toEqual([
      true,
      false,
      true,
      false,
      false,
    ]);
  });
});

describe("the compare view", () => {
  const metrics = { promptTokens: 10, responseTokens: 42, totalMs: 2500, tokensPerSecond: 20, timeToFirstTokenMs: 300, contextWindow: 8192, loadMs: 0, gpuPercent: null, model: "m" } as unknown as TurnMetrics;
  const sessions: Record<string, ChatSession> = {
    a: chat({ id: "a", isGenerating: true, messages: [{ id: "r", role: "assistant", content: "Snow" }] }),
    b: chat({ id: "b", messages: [{ id: "r", role: "assistant", content: "Rain", metrics }] }),
  };
  const entries = [
    { chatId: "a", model: "Model A" },
    { chatId: "b", model: "Model B" },
  ];

  function view() {
    const onStop = vi.fn();
    const onContinue = vi.fn();
    render(
      <CompareView
        entries={entries}
        getSession={(id) => sessions[id]}
        label={(model) => model}
        t={en}
        busy={false}
        onStart={vi.fn(async () => {})}
        onStop={onStop}
        onContinue={onContinue}
        onClose={vi.fn()}
      />,
    );
    return { onStop, onContinue };
  }

  it("shows a column per model with its answer, time and tokens", () => {
    view();
    const a = screen.getByRole("region", { name: "Model A" });
    const b = screen.getByRole("region", { name: "Model B" });
    expect(within(a).getByText("Snow")).toBeTruthy();
    expect(within(b).getByText("Rain")).toBeTruthy();
    expect(within(b).getByText("2.5s")).toBeTruthy();
    expect(within(b).getByText(/42/)).toBeTruthy();
  });

  it("stacks the columns in a narrow window and puts them side by side in a wide one", () => {
    view();
    const grid = screen.getByRole("region", { name: "Model A" }).parentElement!;
    expect(grid.className.split(" ")).toEqual(expect.arrayContaining(["grid-cols-1", "md:grid-cols-2"]));
    expect(grid.style.gridTemplateColumns).toBe("");
  });

  it("stops only the running column it belongs to", () => {
    const { onStop } = view();
    const a = screen.getByRole("region", { name: "Model A" });
    expect(within(screen.getByRole("region", { name: "Model B" })).queryByRole("button", { name: en("stopGenerating") })).toBeNull();

    fireEvent.click(within(a).getByRole("button", { name: en("stopGenerating") }));
    expect(onStop).toHaveBeenCalledWith("a");
  });

  it("continues with the chosen column once it has answered", () => {
    const { onContinue } = view();
    const a = screen.getByRole("region", { name: "Model A" });
    expect((within(a).getByRole("button", { name: en("compareContinue") }) as HTMLButtonElement).disabled).toBe(true);

    fireEvent.click(within(screen.getByRole("region", { name: "Model B" })).getByRole("button", { name: en("compareContinue") }));
    expect(onContinue).toHaveBeenCalledWith(entries[1]);
  });

  function picking(onStart: (models: string[], prompt: string) => Promise<void> = vi.fn(async () => {}), busy = false) {
    const files = ["alpha.gguf", "beta.gguf"].map((filename) => ({ filename, size: 1 }));
    Object.assign(window.draggy!, { gguf: { ...window.draggy!.gguf, listModels: vi.fn(async () => files) } });
    render(<CompareView entries={null} getSession={() => undefined} label={(m) => m} t={en} busy={busy} onStart={onStart} onStop={vi.fn()} onContinue={vi.fn()} onClose={vi.fn()} />);
    return () => screen.getByRole("button", { name: /^Compare \d/ }) as HTMLButtonElement;
  }

  it("waits for the source chat's reply to finish before starting", async () => {
    const start = picking(undefined, true);
    fireEvent.change(screen.getByLabelText(en("comparePrompt")), { target: { value: "Hi" } });
    fireEvent.click(await screen.findByRole("button", { name: /alpha/i }));
    fireEvent.click(screen.getByRole("button", { name: /beta/i }));
    expect(start().disabled).toBe(true);
    expect(screen.getByText(en("compareBusy"))).toBeTruthy();
  });

  it("lets the button start again when starting fails", async () => {
    const start = picking(vi.fn(async () => Promise.reject(new Error("no providers"))));
    fireEvent.change(screen.getByLabelText(en("comparePrompt")), { target: { value: "Hi" } });
    fireEvent.click(await screen.findByRole("button", { name: /alpha/i }));
    fireEvent.click(screen.getByRole("button", { name: /beta/i }));
    fireEvent.click(start());
    await waitFor(() => expect(start().disabled).toBe(false));
  });

  it("says each cloud model is billed once more than one is picked", async () => {
    const instance = { id: "openai", label: "OpenAI", kind: "cloud", type: "openai", enabled: true, pinnedModels: ["gpt-a", "gpt-b"] };
    Object.assign(window.draggy!, { providers: { ...window.draggy!.providers, list: async () => [instance], models: async () => ({ success: false }) } });
    picking();
    const billed = () => screen.queryByText(en("compareBilled"));

    fireEvent.click(await screen.findByRole("button", { name: /alpha/i }));
    fireEvent.click(await screen.findByRole("button", { name: /gpt-a/i }));
    expect(billed()).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /gpt-b/i }));
    expect(billed()).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /gpt-a/i }));
    expect(billed()).toBeNull();
  });

  it("asks for at least 2 models and a prompt before starting", async () => {
    const onStart = vi.fn(async () => {});
    const start = picking(onStart);
    fireEvent.change(screen.getByLabelText(en("comparePrompt")), { target: { value: "Hi" } });

    fireEvent.click(await screen.findByRole("button", { name: /alpha/i }));
    expect(start().disabled).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: /beta/i }));
    fireEvent.click(start());
    expect(onStart).toHaveBeenCalledWith(["alpha.gguf", "beta.gguf"], "Hi");

    // Starting waits on the provider list; a second click must not start a second set.
    expect(start().disabled).toBe(true);
    fireEvent.click(start());
    expect(onStart).toHaveBeenCalledTimes(1);
  });
});
