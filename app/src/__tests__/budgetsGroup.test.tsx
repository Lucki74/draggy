// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import BudgetsGroup from "../settings/BudgetsGroup";
import { DEFAULT_BUDGETS } from "../stats/budget";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { AppSettings, BudgetSettings } from "../types";

const t = (key: string) => (translations.en as Record<string, string>)[key] ?? key;

const withBudgets = (budgets: BudgetSettings): AppSettings => ({ ...defaultSettings, budgets });

beforeEach(() => {
  (window as unknown as { draggy: unknown }).draggy = {
    providers: { list: async () => [{ id: "openai", kind: "cloud", enabled: true, label: "OpenAI" }] },
  };
});

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("the budgets settings", () => {
  it("hides the limits until budgets are switched on", () => {
    render(<BudgetsGroup settings={withBudgets(DEFAULT_BUDGETS)} onUpdate={() => {}} t={t} />);
    expect(screen.queryByLabelText("All providers: per day")).toBeNull();
  });

  it("turns budgets on", () => {
    const onUpdate = vi.fn();
    render(<BudgetsGroup settings={withBudgets(DEFAULT_BUDGETS)} onUpdate={onUpdate} t={t} />);
    fireEvent.click(screen.getByRole("switch"));
    expect(onUpdate).toHaveBeenCalledWith({ budgets: { ...DEFAULT_BUDGETS, enabled: true } });
  });

  it("stores a typed dollar amount as micro-dollars and clears it when emptied", () => {
    const onUpdate = vi.fn();
    render(<BudgetsGroup settings={withBudgets({ ...DEFAULT_BUDGETS, enabled: true })} onUpdate={onUpdate} t={t} />);
    const daily = screen.getByLabelText("All providers: per day");
    fireEvent.change(daily, { target: { value: "2.5" } });
    fireEvent.blur(daily);
    expect(onUpdate).toHaveBeenLastCalledWith({
      budgets: { enabled: true, global: { dailyMicros: 2_500_000, monthlyMicros: null }, providers: {} },
    });
    fireEvent.change(daily, { target: { value: "" } });
    fireEvent.blur(daily);
    expect(onUpdate).toHaveBeenLastCalledWith({
      budgets: { enabled: true, global: { dailyMicros: null, monthlyMicros: null }, providers: {} },
    });
  });

  it("keeps a typed 0 as a limit that allows nothing", () => {
    const onUpdate = vi.fn();
    render(<BudgetsGroup settings={withBudgets({ ...DEFAULT_BUDGETS, enabled: true })} onUpdate={onUpdate} t={t} />);
    const daily = screen.getByLabelText("All providers: per day");
    fireEvent.change(daily, { target: { value: "0" } });
    fireEvent.blur(daily);
    expect(onUpdate).toHaveBeenLastCalledWith({
      budgets: { enabled: true, global: { dailyMicros: 0, monthlyMicros: null }, providers: {} },
    });
    cleanup();
    render(<BudgetsGroup settings={withBudgets({ enabled: true, global: { dailyMicros: 0, monthlyMicros: null }, providers: {} })} onUpdate={onUpdate} t={t} />);
    expect((screen.getByLabelText("All providers: per day") as HTMLInputElement).value).toBe("0");
  });

  it("keeps the old limit and marks the field while it holds no amount", () => {
    const onUpdate = vi.fn();
    const settings = withBudgets({ enabled: true, global: { dailyMicros: 5_000_000, monthlyMicros: null }, providers: {} });
    render(<BudgetsGroup settings={settings} onUpdate={onUpdate} t={t} />);
    const daily = screen.getByLabelText("All providers: per day");

    // A browser reports "5e" in a number field as an empty value with `badInput`; jsdom has no such text to type.
    Object.defineProperty(daily, "validity", { configurable: true, value: { badInput: true } });
    fireEvent.change(daily, { target: { value: "" } });
    fireEvent.keyDown(daily, { key: "Enter" });
    fireEvent.blur(daily);
    expect(onUpdate).not.toHaveBeenCalled();
    expect(daily.getAttribute("aria-invalid")).toBe("true");

    Object.defineProperty(daily, "validity", { configurable: true, value: { badInput: false } });
    fireEvent.change(daily, { target: { value: "-3" } });
    expect(daily.getAttribute("aria-invalid")).toBe("false");
    fireEvent.blur(daily);
    expect(onUpdate).not.toHaveBeenCalled();
    expect(daily.getAttribute("aria-invalid")).toBe("true");

    fireEvent.change(daily, { target: { value: "3" } });
    fireEvent.blur(daily);
    expect(daily.getAttribute("aria-invalid")).toBe("false");
    expect(onUpdate).toHaveBeenLastCalledWith({
      budgets: { enabled: true, global: { dailyMicros: 3_000_000, monthlyMicros: null }, providers: {} },
    });
  });

  it("says that models without a known price don't count", () => {
    render(<BudgetsGroup settings={withBudgets(DEFAULT_BUDGETS)} onUpdate={() => {}} t={t} />);
    expect(screen.getByText(/Models without a known price don't count/)).toBeTruthy();
  });

  it("offers a limit for each enabled paid provider", async () => {
    const onUpdate = vi.fn();
    render(<BudgetsGroup settings={withBudgets({ ...DEFAULT_BUDGETS, enabled: true })} onUpdate={onUpdate} t={t} />);
    const monthly = await waitFor(() => screen.getByLabelText("OpenAI: per month"));
    fireEvent.change(monthly, { target: { value: "20" } });
    fireEvent.blur(monthly);
    expect(onUpdate).toHaveBeenLastCalledWith({
      budgets: {
        enabled: true,
        global: { dailyMicros: null, monthlyMicros: null },
        providers: { openai: { dailyMicros: null, monthlyMicros: 20_000_000 } },
      },
    });
  });
});
