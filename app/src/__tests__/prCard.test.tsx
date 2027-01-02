// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";
import { PrCard } from "../diff/PrCard";
import { translations } from "../translations";
import type { GithubPrCard } from "../types";

const t = (key: string) => translations.en[key] || key;

const pull = (title: string, conclusion: string | null): GithubPrCard => ({
  number: 7,
  title,
  url: "https://github.com/o/r/pull/7",
  state: "open",
  draft: false,
  checks: [{ id: 1, name: "tests", url: "https://github.com/o/r/runs/1", status: conclusion ? "completed" : "in_progress", conclusion, actions: true }],
});

const pr = vi.fn<NonNullable<typeof window.draggy>["github"]["pr"]>();
const found = (card: GithubPrCard | null) => pr.mockResolvedValue({ success: true, pr: card });
/** Lets the timers run and the answers arrive. */
const pass = (ms: number) => act(() => vi.advanceTimersByTimeAsync(ms));
const card = (branch = "one") => <PrCard workspaceId="w" branch={branch} t={t} />;

beforeEach(() => {
  vi.useFakeTimers();
  pr.mockReset();
  window.draggy = { github: { pr } } as unknown as typeof window.draggy;
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("PrCard", () => {
  it("shows that running checks have passed without a click", async () => {
    found(pull("Fix it", null));
    render(card());
    await pass(0);
    expect(screen.getByText(t("githubChecksRunning"))).toBeTruthy();
    found(pull("Fix it", "success"));
    await pass(30_000);
    expect(screen.getByText(t("githubChecksPassed"))).toBeTruthy();
  });

  it("shows a pull request opened in the browser once the window is back in front", async () => {
    found(null);
    render(card());
    await pass(0);
    expect(screen.queryByTestId("github-pull")).toBeNull();
    found(pull("Fix it", null));
    window.dispatchEvent(new Event("focus"));
    await pass(0);
    expect(screen.getByText("#7 Fix it")).toBeTruthy();
  });

  it("keeps the card while GitHub cannot be reached", async () => {
    found(pull("Fix it", null));
    render(card());
    await pass(0);
    pr.mockResolvedValue({ success: false, error: "offline" });
    await pass(30_000);
    pr.mockRejectedValue(new Error("offline"));
    await pass(30_000);
    expect(pr).toHaveBeenCalledTimes(3);
    expect(screen.getByText("#7 Fix it")).toBeTruthy();
  });

  it("does not show one branch's pull request on another", async () => {
    found(pull("Fix it", null));
    const { rerender } = render(card("one"));
    await pass(0);
    pr.mockResolvedValue({ success: false, error: "offline" });
    rerender(card("two"));
    await pass(0);
    expect(screen.queryByTestId("github-pull")).toBeNull();
  });

  it("asks no more than one question at a time, and none once it is closed", async () => {
    pr.mockReturnValue(new Promise(() => {}));
    const { unmount } = render(card());
    await pass(90_000);
    window.dispatchEvent(new Event("focus"));
    expect(pr).toHaveBeenCalledTimes(1);
    unmount();
    await pass(90_000);
    expect(pr).toHaveBeenCalledTimes(1);
  });
});
