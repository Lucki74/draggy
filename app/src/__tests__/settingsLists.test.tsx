// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import RoutinesPage from "../settings/RoutinesPage";
import HooksPage from "../settings/HooksPage";
import { defaultSettings } from "../app/settings";
import { translations } from "../translations";
import type { Routine } from "../routines/store";
import type { ChatSession, Workspace } from "../types";

const t = (key: string) => translations.en[key] || key;
const routine = (over: Partial<Routine>): Routine => ({
  id: "r1",
  name: "Morning digest",
  prompt: "Read the new issues.",
  schedule: "every day at 9",
  cron: "0 9 * * *",
  workspaceId: "w1",
  permissionMode: "acceptEdits",
  enabled: true,
  createdAt: 1,
  lastRunAt: null,
  lastStatus: null,
  lastChatId: null,
  ...over,
});
const failed = routine({ id: "r2", name: "Weekly check", lastRunAt: Date.now() - 1000, lastStatus: "failed", lastChatId: "chat-7" });

function showRoutines(routines: Routine[], sessions?: ChatSession[]) {
  const spies = { onUpdate: vi.fn(), onRunNow: vi.fn(), onOpenChat: vi.fn() };
  render(<RoutinesPage settings={{ ...defaultSettings, routines }} workspaces={[{ id: "w1", name: "draggy" } as unknown as Workspace]} sessions={sessions} model="" t={t} {...spies} />);
  return spies;
}

afterEach(() => {
  cleanup();
  vi.useRealTimers();
});

describe("the lists in Settings", () => {
  const act = (name: string, action: string, role = "menuitem") => {
    fireEvent.click(screen.getByRole("button", { name: `More: ${name}` }));
    fireEvent.click(screen.getByRole(role, { name: action }));
  };

  it("runs, edits and deletes the routine whose row was used, and asks before deleting", () => {
    const first = routine({});
    const { onRunNow, onUpdate } = showRoutines([first, failed]);

    act("Weekly check", "Run now");
    expect(onRunNow).toHaveBeenCalledExactlyOnceWith("r2");

    act("Weekly check", "Delete");
    expect(onUpdate).not.toHaveBeenCalled();
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Delete" }));
    expect(onUpdate).toHaveBeenCalledExactlyOnceWith({ routines: [first] });

    act("Morning digest", "Edit");
    expect((screen.getByLabelText("Name") as HTMLInputElement).value).toBe("Morning digest");
  });

  it("marks a failed run, and opens its chat", () => {
    const { onOpenChat } = showRoutines([routine({}), failed]);

    const line = screen.getByRole("button", { name: /^Failed today at / });
    expect(line.closest(".text-danger")).toBeTruthy();
    fireEvent.click(line);
    expect(onOpenChat).toHaveBeenCalledWith("chat-7");
    expect(screen.getByText(/Has not run yet/).className).not.toContain("text-danger");
  });

  it("offers a failed routine again in one click, and only that one", () => {
    const { onRunNow } = showRoutines([routine({}), failed]);

    const again = screen.getAllByRole("button", { name: /^Run again/ });
    expect(again).toHaveLength(1);
    fireEvent.click(again[0]);
    expect(onRunNow).toHaveBeenCalledExactlyOnceWith("r2");
  });

  it("shows the past runs under the routine whose row was used, and hides them again", () => {
    const run = { startedAt: 5, status: "done" as const, chatId: "gone", excerpt: "Two issues are new." };
    showRoutines([routine({ history: [run] }), failed], []);

    act("Morning digest", "History", "menuitemcheckbox");
    expect(screen.getByRole("list", { name: "History: Morning digest" }).textContent).toContain("Two issues are new.");
    expect(screen.getByText(/^Done on .+ at \d/)).toBeTruthy();
    act("Morning digest", "History", "menuitemcheckbox");
    expect(screen.queryByText("Two issues are new.")).toBeNull();
  });

  it("does not offer a last run whose chat was deleted", () => {
    showRoutines([failed], []);
    expect(screen.getByText(/^Failed today at /).closest("button")).toBeNull();
  });

  it("counts from now when a routine that makes up every missed run is switched on", () => {
    const { onUpdate } = showRoutines([routine({ enabled: false, catchUp: "all", caughtUpTo: 1 })]);
    fireEvent.click(screen.getByRole("switch", { name: `${t("routineEnabled")}: Morning digest` }));
    expect(onUpdate.mock.calls[0][0].routines[0].caughtUpTo).toBeGreaterThan(Date.now() - 60_000);
  });

  it("names the next run only for a routine that is on", () => {
    showRoutines([routine({}), routine({ id: "r3", name: "Off one", enabled: false })]);

    expect(document.querySelector('[data-setting="Morning digest"]')!.textContent).toContain("Next run:");
    expect(document.querySelector('[data-setting="Off one"]')!.textContent).not.toContain("Next run:");
  });

  it("names the run after the last one, also when that ran while the page was open", () => {
    vi.useFakeTimers({ toFake: ["Date"], now: new Date(2026, 5, 10, 8, 59) });
    const page = (one: Routine) => <RoutinesPage settings={{ ...defaultSettings, routines: [one] }} workspaces={[]} model="" t={t} onUpdate={vi.fn()} onRunNow={vi.fn()} onOpenChat={vi.fn()} />;
    const { rerender } = render(page(routine({})));
    expect(screen.getByText(/Next run: .*Jun 10/)).toBeTruthy();

    vi.setSystemTime(new Date(2026, 5, 10, 9, 1));
    rerender(page(routine({ lastRunAt: new Date(2026, 5, 10, 9, 0, 5).getTime(), lastStatus: "done" })));
    expect(screen.getByText(/Next run: .*Jun 11/)).toBeTruthy();
  });

  it("switches and deletes the right hook", () => {
    const hooks = [
      { event: "Stop" as const, matcher: "", command: "npm test", timeout: 60, enabled: true },
      { event: "PostToolUse" as const, matcher: "write_file", command: "npx prettier", timeout: 60, enabled: false },
    ];
    const onUpdate = vi.fn();
    render(<HooksPage settings={{ ...defaultSettings, hooks }} onUpdate={onUpdate} projects={[]} t={t} />);

    fireEvent.click(screen.getByRole("switch", { name: "Enabled: npx prettier" }));
    expect(onUpdate).toHaveBeenLastCalledWith({ hooks: [hooks[0], { ...hooks[1], enabled: true }] });

    act("npm test", "Delete");
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Delete" }));
    expect(onUpdate).toHaveBeenLastCalledWith({ hooks: [hooks[1]] });
  });
});
