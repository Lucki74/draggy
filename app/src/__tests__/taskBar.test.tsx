// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { TaskBar } from "../diff/TaskBar";
import { setUiLanguage } from "../i18n";
import { translations } from "../translations";
import type { TaskWorktree } from "../types";

/** The head of a task worktree's review pane. */

const t = (key: string) => translations.en[key] || key;

const TASK: TaskWorktree = {
  id: "fix-login-1a2b",
  path: "C:\\projects\\thing\\.draggy\\worktrees\\fix-login-1a2b",
  branch: "draggy/fix-login-1a2b",
  baseBranch: "main",
  baseCommit: "abc123",
  install: "npm ci",
};

const merge = vi.fn();
const discard = vi.fn();

beforeEach(() => {
  merge.mockReset();
  discard.mockReset();
  (window as unknown as { draggy: unknown }).draggy = { worktree: { merge, discard } };
});

afterEach(() => {
  cleanup();
  setUiLanguage("en");
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const show = (onSendMessage = vi.fn()) => {
  const onDone = vi.fn();
  const onOpenParent = vi.fn();
  render(<TaskBar workspaceId="wt-1" task={TASK} t={t} onDone={onDone} onOpenParent={onOpenParent} onSendMessage={onSendMessage} />);
  return { onDone, onOpenParent, onSendMessage };
};

describe("TaskBar", () => {
  it("names the task branch and where it came from", () => {
    show();
    expect(screen.getByText("Task branch draggy/fix-login-1a2b, from main")).toBeTruthy();
  });

  it("squashes the task back and closes it", async () => {
    merge.mockResolvedValue({ success: true, result: { outcome: "merged", commit: "def" }, parentId: "p1" });
    const { onDone } = show();
    fireEvent.click(screen.getByText("Squash and merge"));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(merge).toHaveBeenCalledWith("wt-1", "squash", TASK.id);
  });

  it("keeps the task open and lists the files when the merge conflicts", async () => {
    merge.mockResolvedValue({ success: true, result: { outcome: "conflicts", files: ["src/a.ts"] }, parentId: "p1" });
    const { onDone, onOpenParent } = show();
    fireEvent.click(screen.getByText("Fast-forward"));
    await screen.findByText("The merge left conflicts in the project: src/a.ts");
    expect(onDone).not.toHaveBeenCalled();
    fireEvent.click(screen.getByText("Open the project"));
    expect(onOpenParent).toHaveBeenCalled();
  });

  it("shows why a discard was refused", async () => {
    discard.mockResolvedValue({ success: false, error: "locked by another session" });
    const { onDone } = show();
    fireEvent.click(screen.getByText("Discard"));
    await screen.findByText("locked by another session");
    expect(onDone).not.toHaveBeenCalled();
  });

  it("says a refusal the app knows in the user's language", async () => {
    setUiLanguage("fr");
    discard.mockResolvedValue({ success: false, error: "The project this task came from is gone." });
    show();
    fireEvent.click(screen.getByText("Discard"));
    await screen.findByText("Le projet d'origine de cette tâche n'existe plus.");
  });

  it("sends the install command as a chat message", () => {
    const { onSendMessage } = show();
    fireEvent.click(screen.getByText("Install dependencies"));
    expect(onSendMessage).toHaveBeenCalledWith("Run `npm ci` in this project to install its dependencies.");
  });
});
