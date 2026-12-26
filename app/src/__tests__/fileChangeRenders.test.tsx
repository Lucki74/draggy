// @vitest-environment jsdom
import { createElement, type ComponentProps } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY } from "../storage";
import type { FileChange } from "../canvas/drafts";
import { Channel, clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

const renders = vi.hoisted(() => ({ sidebar: 0, mainColumn: 0 }));

vi.mock("../app/Sidebar", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../app/Sidebar")>();
  const Sidebar = (props: ComponentProps<typeof actual.Sidebar>) => {
    renders.sidebar += 1;
    return createElement(actual.Sidebar, props);
  };
  return { ...actual, Sidebar };
});

vi.mock("../app/MainColumn", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../app/MainColumn")>();
  const MainColumn = (props: ComponentProps<typeof actual.MainColumn>) => {
    renders.mainColumn += 1;
    return createElement(actual.MainColumn, props);
  };
  return { ...actual, MainColumn };
});

/** Builds and checkouts report files by the hundred, so one report must reach only what shows files. */

const ROOT = "/projects/weather-cli";
const NOTES = `${ROOT}/notes.txt`;
const workspace = { name: "", kind: "chat", rootPath: null, permissionMode: "auto", settings: {}, grants: [], createdAt: 0, updatedAt: 0 };

describe("a file change on disk", () => {
  let changes: Channel<FileChange>;
  let onDisk: string;
  const list = vi.fn();
  const status = vi.fn();

  beforeEach(() => {
    changes = new Channel<FileChange>();
    onDisk = "first";
    list.mockReset().mockImplementation(async () => ({
      success: true,
      entries: [{ name: "notes.txt", path: NOTES, isDirectory: false, size: 5, modified: 0 }],
    }));
    status.mockReset().mockImplementation(async () => ({ success: true, available: true, isRepo: true, branch: "main", files: [] }));

    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    const api = installFakeDraggyApi();
    api.workspaces = [
      { ...workspace, id: "default" },
      { ...workspace, id: "weather", name: "weather-cli", kind: "project", rootPath: ROOT },
    ];
    Object.assign(window.draggy!.files!, {
      list,
      onChanged: changes.subscribe,
      read: async () => ({ success: true, path: NOTES, text: onDisk }),
    });
    Object.assign(window.draggy!.git!, { status });
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  async function openApp(mode: "chat" | "code") {
    localStorage.setItem("draggy_mode", mode);
    localStorage.setItem("draggy_workspace", mode === "code" ? "weather" : "default");
    render(<App />);
    await waitFor(() => expect(document.querySelector("form textarea")).toBeTruthy(), FIRST_LOAD);
    if (mode === "code") await waitFor(() => expect(status).toHaveBeenCalled(), FIRST_LOAD);
    // Let the first load's own renders end before counting.
    let seen = -1;
    while (seen !== renders.sidebar) {
      seen = renders.sidebar;
      await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 200))));
    }
  }

  it.each([
    ["chat", "default"],
    ["chat", "chat:c1"],
    ["code", "weather"],
  ] as const)("does not render the window again in %s mode for a file in %s", async (mode, workspaceId) => {
    await openApp(mode);
    const before = { ...renders };
    expect(before.sidebar).toBeGreaterThan(0);
    expect(before.mainColumn).toBeGreaterThan(0);

    for (let index = 0; index < 5; index++) {
      act(() => changes.emit({ workspaceId, path: `${ROOT}/target/file${index}` }));
    }

    expect(renders).toEqual(before);
  });

  it("still reaches the file tree, the open file and the git status", async () => {
    await openApp("code");
    fireEvent.keyDown(window, { key: "f", ctrlKey: true, shiftKey: true });
    fireEvent.click(await screen.findByRole("button", { name: /notes\.txt/ }, FIRST_LOAD));
    const editor = await screen.findByLabelText<HTMLTextAreaElement>("notes.txt", { selector: "textarea" }, FIRST_LOAD);
    await waitFor(() => expect(editor.value).toBe("first"));

    onDisk = "second";
    status.mockClear();
    await act(async () => changes.emit({ workspaceId: "weather", path: NOTES }));
    expect(editor.value).toBe("second");
    await waitFor(() => expect(status).toHaveBeenCalledTimes(1), FIRST_LOAD);

    fireEvent.keyDown(window, { key: "f", ctrlKey: true, shiftKey: true });
    await screen.findByRole("button", { name: /notes\.txt/ }, FIRST_LOAD);
    list.mockClear();
    await act(async () => changes.emit({ workspaceId: "weather", path: NOTES }));
    expect(list).toHaveBeenCalled();
  });
});
