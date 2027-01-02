// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import App from "../App";
import { stayInApp } from "../platform/stayInApp";
import { SETTINGS_KEY, flushSessionSaves } from "../storage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { ChatSession } from "../types";

const base = { name: "", settings: {}, grants: [], createdAt: 0, updatedAt: 0, permissionMode: "auto" };
const chats = { ...base, id: "default", kind: "chat", rootPath: null };
const project = { ...base, id: "airfield", name: "airfield", kind: "project", rootPath: "/p/airfield" };
const notice = (path: string) => translations.en.fileLinkLeadsNowhere.replace("{path}", path);

describe("a link to a file in an answer", () => {
  let stop: () => void;
  const openFile = vi.fn();
  const read = vi.fn();
  const findMedia = vi.fn();

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    openFile.mockReset().mockResolvedValue({ success: false, reason: "missing" });
    read.mockReset().mockResolvedValue({ success: false, error: "missing" });
    findMedia.mockReset().mockResolvedValue({ success: false, error: "There is no plane.png." });
    stop = stayInApp();
  });

  afterEach(async () => {
    stop();
    cleanup();
    await flushSessionSaves();
    clearFakeDraggyApi();
    localStorage.clear();
  });

  async function openAnswer(workspace: typeof chats | typeof project, mode: "chat" | "code") {
    const api = installFakeDraggyApi();
    api.workspaces = [chats, project];
    const stored: ChatSession = {
      id: "drawing",
      workspaceId: workspace.id,
      title: "A plane",
      updatedAt: 1,
      isGenerating: false,
      messages: [
        { id: "m1", role: "user", content: "draw a plane" },
        { id: "m2", role: "assistant", content: "Here it is: [the plane](plane.dxf), or [as a picture](plane.png)" },
      ],
    };
    const draggy = (window as unknown as { draggy: { db: object; files: object; openFile: unknown } }).draggy;
    Object.assign(draggy.db, { loadChats: async () => ({ success: true, chats: [stored] }) });
    Object.assign(draggy.files, { read });
    Object.assign(draggy, { media: { open: findMedia } });
    draggy.openFile = openFile;
    localStorage.setItem("draggy_mode", mode);
    localStorage.setItem("draggy_workspace", workspace.id);
    render(<App />);
    const row = await vi.waitFor(() => {
      const found = [...document.querySelectorAll<HTMLElement>("[data-session-row]")].find((each) => each.textContent?.includes("A plane"));
      expect(found).toBeTruthy();
      return found!;
    });
    await act(async () => row.click());
    return screen.findByRole("link", { name: "the plane" });
  }

  it("opens a file from the chat's own folder in its program", async () => {
    openFile.mockResolvedValue({ success: true, revealed: false });
    const link = await openAnswer(chats, "chat");
    await act(async () => void fireEvent.click(link));
    expect(openFile.mock.calls).toEqual([["plane.dxf", "chat:drawing"]]);
    expect(screen.queryByText(notice("plane.dxf"))).toBeNull();
  });

  it("opens a project's file in the file pane", async () => {
    read.mockResolvedValue({ success: true, path: "/p/airfield/plane.dxf", text: "0 SECTION" });
    const link = await openAnswer(project, "code");
    await act(async () => void fireEvent.click(link));
    expect(await screen.findByRole("tab", { name: /plane\.dxf/ })).toBeTruthy();
    expect(read).toHaveBeenCalledWith("airfield", "plane.dxf");
    expect(openFile).not.toHaveBeenCalled();
  });

  it("names the path when there is no such file", async () => {
    const link = await openAnswer(chats, "chat");
    await act(async () => void fireEvent.click(link));
    expect(await screen.findByText(notice("plane.dxf"))).toBeTruthy();
  });

  it("takes the message about a missing file away with the chat", async () => {
    const link = await openAnswer(chats, "chat");
    await act(async () => void fireEvent.click(link));
    await screen.findByText(notice("plane.dxf"));
    await act(async () => void fireEvent.click(screen.getAllByRole("button", { name: /^New chat/ })[0]));
    expect(screen.queryByText(notice("plane.dxf"))).toBeNull();
  });

  it("does the same for a missing picture, and says nothing once the chat was left", async () => {
    const gone = translations.en.openFileMissing.replace("{name}", "plane.png");
    await openAnswer(chats, "chat");
    const picture = screen.getByRole("button", { name: "as a picture" });
    await act(async () => void fireEvent.click(picture));
    await screen.findByText(gone);
    let answer: (found: unknown) => void = () => {};
    findMedia.mockReturnValue(new Promise((resolve) => (answer = resolve)));
    await act(async () => void fireEvent.click(picture));
    await act(async () => void fireEvent.click(screen.getAllByRole("button", { name: /^New chat/ })[0]));
    expect(screen.queryByText(gone)).toBeNull();
    await act(async () => answer({ success: false, error: "There is no plane.png." }));
    expect(screen.queryByText(gone)).toBeNull();
  });
});
