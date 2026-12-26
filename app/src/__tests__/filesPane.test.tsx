// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import FilesPane from "../files/FilesPane";
import { appendMention } from "../chat/mentions";
import { setUiLanguage } from "../i18n";
import { flushLogs } from "../logger";
import { translations } from "../translations";
import type { GitStatus } from "../types";

/** The dock's file tree: git letters on changed files, and the right-click menu on any path. */

const ROOT = "C:\\project";
const t = (key: string) => translations.en[key] || key;

let openMock = vi.fn();
let revealMock = vi.fn();

beforeEach(() => {
  openMock = vi.fn(async () => ({ success: true }));
  revealMock = vi.fn(async () => ({ success: true }));
  (window as unknown as { draggy: unknown }).draggy = {
    files: {
      list: vi.fn(async () => ({
        success: true,
        entries: [
          { name: "main.ts", path: "C:\\project\\main.ts", isDirectory: false, size: 30, modified: 0 },
          { name: "notes.md", path: "C:\\project\\notes.md", isDirectory: false, size: 10, modified: 0 },
        ],
      })),
      open: openMock,
      reveal: revealMock,
      onChanged: () => () => undefined,
    },
  };
});

afterEach(() => {
  cleanup();
  setUiLanguage("en");
  vi.restoreAllMocks();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const gitStatus = {
  success: true,
  files: [{ path: "main.ts", kind: "modified" }],
} as unknown as GitStatus;

describe("FilesPane", () => {
  it("marks a changed file with its git letter and opens a file on click", async () => {
    const onOpenFile = vi.fn();
    render(<FilesPane workspaceId="w1" rootPath={ROOT} gitStatus={gitStatus} t={t} onOpenFile={onOpenFile} />);

    const row = await screen.findByRole("button", { name: /main\.ts/ });
    expect(row.textContent).toContain("M");
    expect(row.textContent).toContain("Modified");
    expect(screen.getByRole("button", { name: /notes\.md/ }).textContent).not.toContain("M");

    fireEvent.click(row);
    expect(onOpenFile).toHaveBeenCalledWith("C:\\project\\main.ts");
  });

  it("offers Claude Code's path menu on right-click", async () => {
    const onAttachContext = vi.fn();
    render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} onAttachContext={onAttachContext} />);

    fireEvent.contextMenu(await screen.findByRole("button", { name: /notes\.md/ }));
    expect(screen.getAllByRole("menuitem").map((item) => item.textContent)).toEqual([
      "Attach as context",
      "Open in system editor",
      "Reveal in file manager",
      "Copy path",
      "Delete",
    ]);

    fireEvent.click(screen.getByRole("menuitem", { name: /Reveal/ }));
    expect(revealMock).toHaveBeenCalledWith("w1", "C:\\project\\notes.md");
    expect(screen.queryByRole("menu")).toBeNull();

    fireEvent.contextMenu(screen.getByRole("button", { name: /notes\.md/ }));
    fireEvent.click(screen.getByRole("menuitem", { name: /Attach/ }));
    expect(onAttachContext).toHaveBeenCalledWith("C:\\project\\notes.md");
  });
});

describe("what the disk refuses", () => {
  const files = () => window.draggy!.files as unknown as Record<string, ReturnType<typeof vi.fn>>;
  const FOLDER = { name: "src", path: "C:\\project\\src", isDirectory: true, size: 0, modified: 0 };
  const FILE = { name: "main.ts", path: "C:\\project\\main.ts", isDirectory: false, size: 30, modified: 0 };

  it.each([
    ["answers with the reason", async () => ({ success: false, error: "access denied" })],
    ["throws", async () => Promise.reject(new Error("access denied"))],
  ])("does not call a folder empty when the read %s, and reads it again on Retry", async (_how, refuse) => {
    files().list = vi.fn(refuse);
    render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} />);

    expect((await screen.findByRole("alert")).textContent).toContain("This folder could not be read: access denied");
    expect(screen.queryByText("Empty")).toBeNull();

    files().list = vi.fn(async () => ({ success: true, entries: [FILE] }));
    fireEvent.click(screen.getByRole("button", { name: "Retry" }));
    expect(await screen.findByRole("button", { name: /main\.ts/ })).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("still calls an empty folder empty", async () => {
    files().list = vi.fn(async () => ({ success: true, entries: [] }));
    render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} />);
    expect(await screen.findByText("Empty")).toBeTruthy();
  });

  it("says why a dragged file was not moved", async () => {
    files().list = vi.fn(async (_workspace: string, folder: string) => ({ success: true, entries: folder === ROOT ? [FOLDER, FILE] : [] }));
    files().move = vi.fn(async () => ({ success: false, error: "a file with that name exists" }));
    render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} />);

    fireEvent.dragStart(await screen.findByRole("button", { name: /main\.ts/ }), { dataTransfer: { setData: () => undefined } });
    fireEvent.drop(screen.getByRole("button", { name: /src/ }));
    expect((await screen.findByRole("alert")).textContent).toContain("main.ts was not moved: a file with that name exists");
  });

  it("says why a file was not deleted", async () => {
    files().remove = vi.fn(async () => ({ success: false, error: "the file is in use" }));
    render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} />);

    fireEvent.contextMenu(await screen.findByRole("button", { name: /main\.ts/ }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Delete" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }));
    expect((await screen.findByRole("alert")).textContent).toContain("main.ts was not deleted: the file is in use");
  });

  it("says a reason the app knows in the user's language", async () => {
    setUiLanguage("fr");
    files().remove = vi.fn(async () => ({ success: false, error: "There is no main.ts." }));
    const { unmount } = render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} />);
    fireEvent.contextMenu(await screen.findByRole("button", { name: /main\.ts/ }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Delete" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }));
    expect((await screen.findByRole("alert")).textContent).toContain("main.ts n'existe pas.");
    unmount();

    files().list = vi.fn(async () => ({ success: false, error: "That folder does not exist." }));
    render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} />);
    expect((await screen.findByRole("alert")).textContent).toContain("Ce dossier n'existe pas.");
  });

  it("drops the error of one project when another opens, and logs neither the name nor the reason", async () => {
    const logBatch = vi.fn();
    Object.assign(window.draggy!, { logBatch });
    files().remove = vi.fn(async () => ({ success: false, error: "the file is in use" }));
    const { rerender } = render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} />);
    fireEvent.contextMenu(await screen.findByRole("button", { name: /main\.ts/ }));
    fireEvent.click(screen.getByRole("menuitem", { name: "Delete" }));
    fireEvent.click(within(await screen.findByRole("dialog")).getByRole("button", { name: "Delete" }));
    await screen.findByRole("alert");
    flushLogs();
    const logged = JSON.stringify(logBatch.mock.calls);
    expect(logged).toContain("fileNotDeleted");
    expect(logged).not.toMatch(/main\.ts|in use/);

    rerender(<FilesPane workspaceId="w2" rootPath={"C:\\other"} t={t} />);
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("ignores a read that answers after a newer one of the same folder", async () => {
    const answers: ((answer: unknown) => void)[] = [];
    files().list = vi.fn(() => new Promise((resolve) => answers.push(resolve)));
    const { rerender } = render(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} revision={1} />);
    await waitFor(() => expect(answers).toHaveLength(1));
    rerender(<FilesPane workspaceId="w1" rootPath={ROOT} t={t} revision={2} />);
    await waitFor(() => expect(answers).toHaveLength(2));

    answers[1]({ success: false, error: "access denied" });
    await screen.findByRole("alert");
    await act(async () => answers[0]({ success: true, entries: [FILE] }));
    expect(screen.getByRole("alert").textContent).toContain("access denied");
  });
});

describe("appendMention", () => {
  it("adds the path as its own word, once", () => {
    expect(appendMention("", "src/a.ts")).toBe("@src/a.ts ");
    expect(appendMention("look at", "src/a.ts")).toBe("look at @src/a.ts ");
    expect(appendMention("look at @src/a.ts ", "src/a.ts")).toBe("look at @src/a.ts ");
  });
});
