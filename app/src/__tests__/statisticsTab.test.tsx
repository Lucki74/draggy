// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import StatisticsTab from "../stats/StatisticsTab";
import { translations } from "../translations";
import { bucketKey } from "../stats/statistics";
import type { AccountStatus, MetricGroup, MetricSummary, ProviderInstance } from "../types";

/** Waits for the first element matching a selector. */
const element = (selector: string) =>
  waitFor(() => {
    const found = document.querySelector<HTMLElement>(selector);
    if (!found) throw new Error(`${selector} is not on the page`);
    return found;
  });

const en = (key: string) => translations.en[key] ?? key;

const instance = (id: string, type: string, name: string, kind: ProviderInstance["kind"]) =>
  ({ id, type, label: name, name, kind, enabled: true }) as ProviderInstance;

function group(model: string, over: Partial<MetricGroup> = {}): MetricGroup {
  return {
    bucket: bucketKey(Date.now() - 3_600_000, "hour"),
    model,
    providerId: model.startsWith("@") ? model.slice(1, model.indexOf("/")) : null,
    kind: model.startsWith("@") ? "billed" : "local",
    replies: 2,
    promptTokens: 20_000,
    responseTokens: 1000,
    inputTokens: 20_000,
    cacheReadTokens: 0,
    cacheWriteTokens: 0,
    outputTokens: 1000,
    reasoningTokens: 0,
    costMicros: model.startsWith("@") ? 60_000 : null,
    priced: model.startsWith("@") ? 2 : 0,
    estimated: false,
    responseMs: 20_000,
    firstTokenMs: 2000,
    firstTokenCount: 2,
    ...over,
  };
}

function install({ summary, statuses = {} }: { summary: MetricSummary; statuses?: Record<string, AccountStatus | Error> }) {
  const accountStatus = vi.fn(async (id: string) => {
    const status = statuses[id];
    if (status instanceof Error) throw status;
    return { success: true as const, status: status ?? { signedIn: false } };
  });
  const clear = vi.fn(async () => ({ success: true }));
  (window as unknown as { draggy: unknown }).draggy = {
    metrics: { summary: vi.fn(async () => ({ success: true, summary })), clear, list: vi.fn(), record: vi.fn() },
    pricing: { table: async () => ({ success: false }), onUpdated: () => () => {} },
    providers: {
      list: async () => [instance("anthropic", "anthropic", "Anthropic", "cloud"), instance("claude", "claude", "Claude", "account"), instance("chatgpt", "chatgpt", "ChatGPT", "account")],
      accountStatus,
    },
  };
  return { accountStatus, clear };
}

const today: MetricSummary = {
  unit: "hour",
  firstAt: Date.now() - 3_600_000,
  recordedSince: Date.now() - 3_600_000,
  chats: 2,
  groups: [group("@anthropic/claude-sonnet-4-5"), group("qwen3.6-27b-q4_k_m.gguf")],
};

const claude: AccountStatus = {
  signedIn: true,
  plan: "max",
  limits: [{ id: "seven_day", kind: "weekly", model: null, usedPercent: 66, resetsAt: null, windowMins: 10_080, spend: null }],
};

beforeEach(() => {
  Object.defineProperty(navigator, "onLine", { configurable: true, get: () => true });
});

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("the Statistics tab", () => {
  it("shows the headline figures, the hourly chart before a week of data, and each plan's windows", async () => {
    install({ summary: today, statuses: { claude, chatgpt: { signedIn: true, plan: "plus", limitsFailed: true } } });
    render(<StatisticsTab t={en} />);
    expect((await screen.findAllByText("$0.06")).length).toBeGreaterThan(0);
    expect(screen.getByText(en("statsCostPer_hour"))).toBeTruthy();
    expect(screen.getByText("42k")).toBeTruthy();
    const claudePlan = await element('[data-plan="claude"]');
    expect(await within(claudePlan).findByText("66%")).toBeTruthy();
    expect(within(claudePlan).getByText(en("planWeek"))).toBeTruthy();
    const chatgpt = document.querySelector('[data-plan="chatgpt"]') as HTMLElement;
    expect(await within(chatgpt).findByText(en("planUnread"))).toBeTruthy();
  });

  it("reads a plan again on Retry", async () => {
    const { accountStatus } = install({ summary: today, statuses: { claude: new Error("down") } });
    render(<StatisticsTab t={en} />);
    const retry = await screen.findByRole("button", { name: en("retry") });
    expect(screen.getByText(en("planUnread"))).toBeTruthy();
    fireEvent.click(retry);
    await waitFor(() => expect(accountStatus.mock.calls.filter(([id]) => id === "claude")).toHaveLength(2));
  });

  it("says Offline for every plan when the network is down", async () => {
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false });
    install({ summary: today, statuses: { claude } });
    render(<StatisticsTab t={en} />);
    expect(await screen.findByText(en("planOffline"))).toBeTruthy();
    expect(screen.queryByText("66%")).toBeNull();
  });

  it("shows a readout with exact values when a bar segment, a speed row or a plan window is hovered", async () => {
    install({ summary: today, statuses: { claude } });
    render(<StatisticsTab t={en} />);
    await screen.findAllByText("$0.06");
    const segment = await element('path[data-segment="@anthropic/claude-sonnet-4-5"]');
    fireEvent.mouseMove(segment, { clientX: 100, clientY: 300 });
    const readout = await screen.findByRole("tooltip");
    expect(within(readout).getByText(en("statsResponseTime"))).toBeTruthy();
    expect(within(readout).getByText("11 s")).toBeTruthy();
    expect(within(readout).getByText("$0.06")).toBeTruthy();

    fireEvent.mouseMove(document.querySelector('[data-speed="qwen3.6-27b-q4_k_m.gguf"]')!.firstElementChild!, { clientX: 100, clientY: 600 });
    expect(within(await screen.findByRole("tooltip")).getByText("50.0 tok/s")).toBeTruthy();

    fireEvent.mouseMove(await element('[data-limit="seven_day"]'), { clientX: 100, clientY: 200 });
    expect(within(screen.getByRole("tooltip")).getByText(en("planUsed"))).toBeTruthy();
  });

  it("narrows the figures to a model picked in the table, and clears it from the chip", async () => {
    install({ summary: today });
    render(<StatisticsTab t={en} />);
    const row = await element('tr[data-model="qwen3.6-27b-q4_k_m.gguf"]');
    fireEvent.click(row);
    expect(await screen.findByText("50% of all replies")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: en("statsShowAll") }));
    await waitFor(() => expect(screen.queryByText("50% of all replies")).toBeNull());
  });

  it("offers a new chat when nothing was ever recorded, and clears after asking", async () => {
    install({ summary: { unit: "day", firstAt: null, recordedSince: null, chats: 0, groups: [] } });
    const onNewChat = vi.fn();
    render(<StatisticsTab t={en} onNewChat={onNewChat} />);
    fireEvent.click(await screen.findByRole("button", { name: en("newDiscussion") }));
    expect(onNewChat).toHaveBeenCalled();
    cleanup();

    const { clear } = install({ summary: today });
    render(<StatisticsTab t={en} />);
    fireEvent.click(await screen.findByRole("button", { name: en("statsClear") }));
    const dialog = await screen.findByRole("dialog");
    fireEvent.click(within(dialog).getByRole("button", { name: en("statsClear") }));
    await waitFor(() => expect(clear).toHaveBeenCalled());
  });
});
