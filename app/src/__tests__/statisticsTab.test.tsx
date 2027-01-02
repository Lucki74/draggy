// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import StatisticsTab from "../stats/StatisticsTab";
import { translations } from "../translations";
import { bucketKey } from "../stats/statistics";
import { setDisplayMoney, US_DOLLARS } from "../stats/displayMoney";
import { setUiLanguage } from "../i18n";
import type { AccountStatus, MetricGroup, MetricSummary, ProviderInstance } from "../types";
import { FIRST_LOAD } from "./helpers/waits";

vi.mock("../Logo", () => ({ default: () => <i data-testid="draggy-logo" /> }));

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
    timedReplies: 2,
    timedTokens: 1000,
    responseMs: 20_000,
    firstTokenMs: 2000,
    firstTokenCount: 2,
    ...over,
  };
}

function install({ summary, statuses = {}, limits = {} }: { summary: MetricSummary; statuses?: Record<string, AccountStatus | Error>; limits?: Record<string, AccountStatus["limits"]> }) {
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
      accountLimits: async (id: string) => ({ success: true as const, limits: limits[id] }),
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
  setUiLanguage("en");
  cleanup();
  setDisplayMoney(US_DOLLARS);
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
    const retry = await screen.findByRole("button", { name: en("retry") }, FIRST_LOAD);
    expect(screen.getByText(en("planUnread"))).toBeTruthy();
    fireEvent.click(retry);
    await waitFor(() => expect(accountStatus.mock.calls.filter(([id]) => id === "claude")).toHaveLength(2));
  });

  it("shows the plan's limits even when navigator.onLine is false", async () => {
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false });
    install({ summary: today, statuses: { claude } });
    render(<StatisticsTab t={en} />);
    expect(await screen.findByText("66%")).toBeTruthy();
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => true });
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

  it("says before clearing that the amount spent toward the limits starts again, only while limits are on", async () => {
    install({ summary: today });
    const { rerender } = render(<StatisticsTab t={en} limitsOn />);
    fireEvent.click(await screen.findByRole("button", { name: en("statsClear") }));
    expect(within(await screen.findByRole("dialog")).getByText(en("statsClearResetsLimits"))).toBeTruthy();
    rerender(<StatisticsTab t={en} />);
    expect(within(screen.getByRole("dialog")).queryByText(en("statsClearResetsLimits"))).toBeNull();
  });

  it("shows plan usage when no reply was recorded yet", async () => {
    install({ summary: { unit: "day", firstAt: null, recordedSince: null, chats: 0, groups: [] }, statuses: { claude } });
    render(<StatisticsTab t={en} />);
    const claudePlan = await element('[data-plan="claude"]');
    expect(await within(claudePlan).findByText("66%")).toBeTruthy();
    expect(screen.getByText(en("statsNoRepliesYet"))).toBeTruthy();
  });

  it("draws the Draggy logo for a model on the Draggy engine and not for a local provider's model", async () => {
    const ollama = group("@ollama/llama3.2", { kind: "local", costMicros: null, priced: 0 });
    install({ summary: { ...today, groups: [group("qwen3.6-27b-q4_k_m.gguf"), ollama] } });
    render(<StatisticsTab t={en} />);
    const engine = await element('tr[data-model="qwen3.6-27b-q4_k_m.gguf"]');
    expect(within(engine).queryByTestId("draggy-logo")).toBeTruthy();
    const provider = await element('tr[data-model="@ollama/llama3.2"]');
    expect(within(provider).queryByTestId("draggy-logo")).toBeNull();
  });

  it("counts only billed money as Spent, and shows a plan-only user's replies at cloud prices, not spent", async () => {
    const plan = group("@claude/claude-fable-5", { kind: "account", costMicros: 312_000_000 });
    install({ summary: { ...today, groups: [plan] } });
    render(<StatisticsTab t={en} />);
    const value = (await screen.findByText(en("statsAtCloudPrices"))).nextElementSibling as HTMLElement;
    expect(value.textContent).toBe("~$312.00");
    expect(value.title).toBe(en("statsEstimate"));
    expect(screen.getByText(en("statsNotSpent"))).toBeTruthy();
    expect(screen.queryByText(en("costSpent"))).toBeNull();
    cleanup();

    install({ summary: { ...today, groups: [plan, group("@anthropic/claude-sonnet-4-5")] } });
    render(<StatisticsTab t={en} />);
    expect(((await screen.findByText(en("costSpent"))).nextElementSibling as HTMLElement).textContent).toBe("$0.06");
    const planRow = document.querySelector('tr[data-model="@claude/claude-fable-5"]') as HTMLElement;
    expect(within(planRow).getByText("~$312.00").title).toBe(en("statsEstimate"));
  });

  it("reads a Claude plan's limits after its status", async () => {
    install({ summary: today, statuses: { claude: { signedIn: true, plan: "max" } }, limits: { claude: claude.limits } });
    render(<StatisticsTab t={en} />);
    const claudePlan = await element('[data-plan="claude"]');
    expect(await within(claudePlan).findByText("66%")).toBeTruthy();
  });

  it("lets the keyboard pick a model and gives screen readers the chart's values", async () => {
    install({ summary: today });
    render(<StatisticsTab t={en} />);
    const pick = await screen.findByRole("button", { name: "qwen3.6-27b-q4_k_m" });
    expect(pick.getAttribute("aria-pressed")).toBe("false");
    pick.focus();
    expect(document.activeElement).toBe(pick);
    fireEvent.click(pick);
    expect(await screen.findByText("50% of all replies")).toBeTruthy();
    expect(pick.getAttribute("aria-pressed")).toBe("true");
    const table = screen.getByRole("table", { name: en("statsCostPer_hour") });
    const row = within(table).getAllByRole("row")[1];
    expect(within(row).getByText("$0.06")).toBeTruthy();
  });

  it("writes numbers, dates and units in the app's language, not the system's", async () => {
    const ru = (key: string) => translations.ru[key] ?? key;
    setUiLanguage("ru");
    install({ summary: today });
    render(<StatisticsTab t={ru} />);
    expect((await screen.findAllByText("50,0 ток/с")).length).toBeGreaterThan(0);
    expect(screen.getAllByText("1 с").length).toBeGreaterThan(0);
    const month = new Intl.DateTimeFormat("ru", { month: "short" }).format(Date.now());
    expect(document.body.textContent).toContain(month);
  });

  it("sizes the plan columns to the longest French and Russian label and reset text instead of fixed widths", async () => {
    const extra = { id: "extra", kind: "monthly" as const, model: null, usedPercent: 17, resetsAt: null, windowMins: null, spend: { usedMinor: 340, limitMinor: 2000, currency: "USD", exponent: 2 } };
    const resetsAt = Math.round(Date.now() / 1000) + 3 * 24 * 3600;
    const status: AccountStatus = { ...claude, limits: [{ ...claude.limits![0], resetsAt }, extra] };
    for (const language of ["fr", "ru"]) {
      const t = (key: string) => translations[language][key] ?? key;
      setUiLanguage(language);
      install({ summary: today, statuses: { claude: status } });
      render(<StatisticsTab t={t} />);
      const label = await screen.findByText(t("planExtraUsage"));
      const reset = (await element('[data-limit="seven_day"]')).lastElementChild as HTMLElement;
      expect(reset.textContent).toContain(t("planResets").split("{when}")[0].trim());
      const grid = label.closest(".grid") as HTMLElement;
      const tracks = /grid-cols-\[([^\]]+)\]/.exec(grid.className)![1].split("_");
      expect([tracks[0], tracks[3]]).toEqual(["auto", "auto"]);
      expect(grid.contains(reset)).toBe(true);
      cleanup();
    }
  });

  it("writes the chart's scale in full in yen, and without cents in dollars", async () => {
    const paid = { ...today, groups: [group("@anthropic/claude-sonnet-4-5", { costMicros: 20_000_000 })] };
    const scale = async () => {
      await element('tr[data-model="@anthropic/claude-sonnet-4-5"]');
      return [...document.querySelectorAll("svg text")].map((label) => label.textContent);
    };
    install({ summary: paid });
    setDisplayMoney({ currency: "JPY", rate: 150 });
    render(<StatisticsTab t={en} />);
    expect(await scale()).toContain("¥3,000");
    cleanup();

    setDisplayMoney(US_DOLLARS);
    render(<StatisticsTab t={en} />);
    expect(await scale()).toContain("$20");
  });
});
