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
  repo: "o/r",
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

  it("says that all checks passed only when all of them were read", async () => {
    found({ ...pull("Fix it", "success"), unread: "Only 500 of 620 check runs were read." });
    render(card());
    await pass(0);
    expect(screen.getByText(t("githubChecksUnread"))).toBeTruthy();
    expect(screen.queryByText(t("githubChecksPassed"))).toBeNull();
  });

  it("offers to fix a failing Actions job, and not a commit status, which has no log", async () => {
    const run = pull("Fix it", "failure");
    const status = { id: -21, name: "jenkins/build", url: "https://ci.example.com/12", status: "completed", conclusion: "failure", actions: false };
    const withButton = (pullRequest: GithubPrCard) => {
      found(pullRequest);
      return render(<PrCard workspaceId="w" branch="one" t={t} onSendMessage={() => {}} />);
    };
    const { unmount } = withButton({ ...run, checks: [status] });
    await pass(0);
    expect(screen.getByText("jenkins/build")).toBeTruthy();
    expect(screen.queryByText(t("githubFixCi"))).toBeNull();
    unmount();
    withButton({ ...run, checks: [status, ...run.checks] });
    await pass(0);
    expect(screen.getByText(t("githubFixCi"))).toBeTruthy();
  });

  it("asks for the log in the repository the pull request is in", async () => {
    const ciLog = vi.fn(async () => ({ success: true, log: "1 failing" }));
    window.draggy = { github: { pr, ciLog } } as unknown as typeof window.draggy;
    found({ ...pull("Fix it", "failure"), repo: "me/fork" });
    const send = vi.fn();
    render(<PrCard workspaceId="w" branch="one" t={t} onSendMessage={send} />);
    await pass(0);
    screen.getByText(t("githubFixCi")).click();
    await pass(0);
    expect(ciLog).toHaveBeenCalledWith("w", "me/fork", 7);
    expect(send).toHaveBeenCalledOnce();
  });
});
