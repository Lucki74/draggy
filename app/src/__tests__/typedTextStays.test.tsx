// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import App from "../App";
import type { AgentHost } from "../agent/agentLoop";
import { SETTINGS_KEY } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

const turns = vi.hoisted(() => [] as AgentHost[]);
vi.mock("../agent/agentLoop", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../agent/agentLoop")>()),
  runAgentTurn: (_request: unknown, host: AgentHost) => {
    turns.push(host);
    return new Promise(() => {});
  },
}));

/** The app around the editor draws itself again all the time. What is typed in a file stays. */

const ROOT = "/projects/weather-cli";
const NOTES = `${ROOT}/notes.txt`;
const workspace = { name: "", kind: "chat", rootPath: null, permissionMode: "auto", settings: {}, grants: [], createdAt: 0, updatedAt: 0 };
const editor = () => screen.getByLabelText<HTMLTextAreaElement>("notes.txt", { selector: "textarea" });
const pause = (ms: number) => act(async () => void (await new Promise((resolve) => setTimeout(resolve, ms))));

describe("text typed in a file beside the chat", () => {
  const write = vi.fn();
  const status = vi.fn();
  let onDisk: string;

  beforeEach(async () => {
    turns.length = 0;
    onDisk = "first";
    write.mockReset().mockImplementation(async (_workspace: string, path: string, text: string) => {
      onDisk = text;
      return { success: true, path };
    });
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    localStorage.setItem("draggy_mode", "code");
    localStorage.setItem("draggy_workspace", "weather");
    const api = installFakeDraggyApi();
    api.workspaces = [
      { ...workspace, id: "default" },
      { ...workspace, id: "weather", name: "weather-cli", kind: "project", rootPath: ROOT },
    ];
    Object.assign(window.draggy!.files!, {
      list: async () => ({ success: true, entries: [{ name: "notes.txt", path: NOTES, isDirectory: false, size: 5, modified: 0 }] }),
      read: async () => ({ success: true, path: NOTES, text: onDisk }),
      write,
    });
    status.mockReset().mockImplementation(async () => ({ success: true, available: true, isRepo: true, branch: "main", files: [] }));
    Object.assign(window.draggy!.git!, { status });

    render(<App />);
    const composer = await waitFor(() => {
      const found = document.querySelector<HTMLTextAreaElement>("form textarea");
      expect(found).toBeTruthy();
      return found!;
    }, FIRST_LOAD);
    await pause(200);
    fireEvent.change(composer, { target: { value: "Explain the forecast" } });
    await act(async () => void fireEvent.submit(composer.closest("form")!));
    await waitFor(() => expect(turns).toHaveLength(1), FIRST_LOAD);

    fireEvent.keyDown(window, { key: "f", ctrlKey: true, shiftKey: true });
    fireEvent.click(await screen.findByRole("button", { name: /notes\.txt/ }, FIRST_LOAD));
    await screen.findByLabelText("notes.txt", { selector: "textarea" }, FIRST_LOAD);
    await waitFor(() => expect(editor().value).toBe("first"));
    await pause(200);
  });

  afterEach(() => {
    cleanup();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  it.each([
    [
      "a reply streams",
      async () => {
        await act(async () => turns[0].onPatch({ content: "It rains", textContent: "It rains", steps: [] }));
        await waitFor(() => expect(document.body.textContent).toContain("It rains"));
      },
    ],
    [
      "the git status is read again",
      async () => {
        status.mockClear();
        fireEvent.focus(window);
        await waitFor(() => expect(status).toHaveBeenCalled());
      },
    ],
  ])("stays and is saved when %s before the pause that saves it", async (_name, redraw) => {
    fireEvent.change(editor(), { target: { value: "first and mine" } });
    await redraw();
    await pause(50);
    expect(write).not.toHaveBeenCalled();
    expect(editor().value).toBe("first and mine");
    await waitFor(() => expect(onDisk).toBe("first and mine"), FIRST_LOAD);
    expect(editor().value).toBe("first and mine");
  });
});
