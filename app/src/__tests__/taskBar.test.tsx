// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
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
const pending = vi.fn();

beforeEach(() => {
  merge.mockReset();
  discard.mockReset();
  pending.mockReset();
  pending.mockResolvedValue({ success: true, pending: { uncommitted: false, unmerged: false } });
  (window as unknown as { draggy: unknown }).draggy = { worktree: { merge, discard, pending } };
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

  /** Opens the discard question and hands back its box. */
  const askToDiscard = async () => {
    fireEvent.click(screen.getByText("Discard"));
    return within(await screen.findByRole("dialog"));
  };

  it("deletes nothing until the question is answered", async () => {
    discard.mockResolvedValue({ success: true, parentId: "p1" });
    const { onDone } = show();
    const dialog = await askToDiscard();
    expect(discard).not.toHaveBeenCalled();
    expect(screen.getByRole("dialog").textContent).toContain("draggy/fix-login-1a2b");
    fireEvent.click(dialog.getByText("Cancel"));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(discard).not.toHaveBeenCalled();

    const again = await askToDiscard();
    fireEvent.click(again.getByText("Discard"));
    await waitFor(() => expect(onDone).toHaveBeenCalled());
    expect(discard).toHaveBeenCalledWith("wt-1");
  });

  const UNCOMMITTED = "changes that aren't committed";
  const UNMERGED = "commits that aren't in main";
  const UNCHECKED = "couldn't check";
  it.each([
    ["finished work", { success: true, pending: { uncommitted: false, unmerged: false } }, []],
    ["loose files", { success: true, pending: { uncommitted: true, unmerged: false } }, [UNCOMMITTED]],
    ["commits of its own", { success: true, pending: { uncommitted: false, unmerged: true } }, [UNMERGED]],
    ["both", { success: true, pending: { uncommitted: true, unmerged: true } }, [UNCOMMITTED, UNMERGED]],
    ["an unknown state", { success: false, error: "no git" }, [UNCHECKED]],
  ])("says what is lost with %s", async (_, reply, said) => {
    pending.mockResolvedValue(reply);
    show();
    await askToDiscard();
    const words = screen.getByRole("dialog").textContent ?? "";
    expect([UNCOMMITTED, UNMERGED, UNCHECKED].filter((line) => words.includes(line))).toEqual(said);
  });

  it("still asks when the check itself breaks", async () => {
    pending.mockRejectedValue(new Error("gone"));
    show();
    await askToDiscard();
    expect(screen.getByRole("dialog").textContent).toContain(UNCHECKED);
    expect(discard).not.toHaveBeenCalled();
  });

  it("shows why a discard was refused", async () => {
    discard.mockResolvedValue({ success: false, error: "locked by another session" });
    const { onDone } = show();
    const dialog = await askToDiscard();
    fireEvent.click(dialog.getByText("Discard"));
    await screen.findByText("locked by another session");
    expect(onDone).not.toHaveBeenCalled();
  });

  it("says a refusal the app knows in the user's language", async () => {
    setUiLanguage("fr");
    discard.mockResolvedValue({ success: false, error: "The project this task came from is gone." });
    show();
    const dialog = await askToDiscard();
    fireEvent.click(dialog.getByText("Discard"));
    await screen.findByText("Le projet d'origine de cette tâche n'existe plus.");
  });

  it("sends the install command as a chat message", () => {
    const { onSendMessage } = show();
    fireEvent.click(screen.getByText("Install dependencies"));
    expect(onSendMessage).toHaveBeenCalledWith("Run `npm ci` in this project to install its dependencies.");
  });
});
