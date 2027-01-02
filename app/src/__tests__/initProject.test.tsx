// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY, flushSessionSaves } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { translations } from "../translations";

/** `/init` writes a first AGENTS.md, and never touches an instructions file the project already has. */

const en = translations.en;
const base = { name: "", settings: {}, grants: [], createdAt: 0, updatedAt: 0, permissionMode: "auto" };
const projects = [
  { ...base, id: "default", kind: "chat", rootPath: null },
  { ...base, id: "alpha", name: "alpha", kind: "project", rootPath: "/p/alpha" },
  { ...base, id: "beta", name: "beta", kind: "project", rootPath: "/p/beta" },
];

type Read = { success: boolean; path?: string; text?: string; error?: string };
type Written = { success: boolean; path?: string; checkpointId?: number; created?: boolean; error?: string };

const missing = (path: string): Read => ({ success: false, error: `There is no ${path}.` });
const said = (key: string, name: string, reason = "") => en[key].replace("{name}", name).replace("{reason}", reason);

describe("/init", () => {
  let onDisk: Record<string, Read>;
  const read = vi.fn<(workspaceId: string, path: string) => Promise<Read>>();
  const write = vi.fn<(workspaceId: string, path: string, text: string, chatId?: string) => Promise<Written>>();
  const list = vi.fn();
  const openFile = vi.fn();

  beforeEach(async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    localStorage.setItem("draggy_mode", "code");
    localStorage.setItem("draggy_workspace", "alpha");
    const api = installFakeDraggyApi();
    api.workspaces = projects as typeof api.workspaces;

    onDisk = {};
    read.mockImplementation(async (_, path) => onDisk[path] ?? missing(path));
    write.mockImplementation(async (workspaceId, path) => ({ success: true, path: `/p/${workspaceId}/${path}`, checkpointId: 1, created: true }));
    list.mockImplementation(async () => ({ success: true, entries: [{ name: "src", path: "/p/alpha/src", isDirectory: true }] }));
    openFile.mockImplementation(async () => ({ success: true, revealed: false }));
    const bridge = (window as unknown as { draggy: Record<string, unknown> }).draggy;
    Object.assign(bridge.files as object, { read, write, list });
    bridge.openFile = openFile;

    render(<App />);
    await screen.findByRole("radio", { name: "Code" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
  });

  afterEach(async () => {
    cleanup();
    await flushSessionSaves();
    clearFakeDraggyApi();
    localStorage.clear();
    vi.resetAllMocks();
  });

  async function init() {
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: "/init" } });
    await act(async () => fireEvent.keyDown(composer, { key: "Enter" }));
  }

  const notice = async (text: string) => (await screen.findByText(text)).closest<HTMLElement>("[role=status]")!;
  const open = (shown: HTMLElement) => act(async () => within(shown).getByRole("button", { name: en.openFile }).click());

  it("writes the draft where there is no instructions file, says where, and opens it", async () => {
    await init();

    const shown = await notice(said("initWritten", "AGENTS.md"));
    expect(shown.textContent).toContain("/p/alpha");
    expect(write.mock.calls).toEqual([["alpha", "AGENTS.md", expect.stringContaining("- `src/`")]]);
    expect(screen.queryByRole("dialog")).toBeNull();

    read.mockClear();
    onDisk["/p/alpha/AGENTS.md"] = { success: true, path: "/p/alpha/AGENTS.md", text: "# alpha" };
    await open(shown);
    await waitFor(() => expect(read).toHaveBeenCalledWith("alpha", "/p/alpha/AGENTS.md"));
    expect(screen.queryByText(said("initWritten", "AGENTS.md"))).toBeNull();
  });

  it.each([
    ["AGENTS.md", "Use pnpm"],
    ["AGENTS.md", ""],
    ["DRAGGY.md", "Use pnpm"],
  ])("leaves a %s holding %j alone and says it exists", async (name, text) => {
    onDisk[name] = { success: true, path: `/p/alpha/${name}`, text };
    await init();

    const shown = await notice(said("initExists", name));
    expect(within(shown).getByRole("button", { name: en.openFile })).toBeTruthy();
    expect(write).not.toHaveBeenCalled();
  });

  it("writes nothing over a file it cannot read, and says why", async () => {
    onDisk["AGENTS.md"] = { success: false, error: "That file is not text." };
    await init();

    expect(await screen.findByText(said("initNotWritten", "AGENTS.md", en.backendNotText))).toBeTruthy();
    expect(write).not.toHaveBeenCalled();
  });

  it.each([
    ["is refused", async () => ({ success: false, error: "disk full" })],
    ["throws", async () => Promise.reject(new Error("disk full"))],
  ])("says so when the write %s", async (_, answer) => {
    write.mockImplementation(answer);
    await init();

    expect(await screen.findByText(said("initNotWritten", "AGENTS.md", "disk full"))).toBeTruthy();
    expect(screen.queryByText(said("initWritten", "AGENTS.md"))).toBeNull();
  });

  it("writes to the project it was started in when another is opened meanwhile", async () => {
    let listed = (_: unknown) => {};
    list.mockImplementation((workspaceId: string) =>
      workspaceId === "alpha" ? new Promise((resolve) => (listed = resolve)) : Promise.resolve({ success: true, entries: [] }),
    );
    await init();
    await act(async () => screen.getAllByRole("button", { name: /new chat in this project/i })[1].click());
    expect(write).not.toHaveBeenCalled();
    await act(async () => listed({ success: true, entries: [] }));

    const shown = await notice(said("initWritten", "AGENTS.md"));
    expect(shown.textContent).toContain("/p/alpha");
    expect(write.mock.calls.map(([workspaceId, path]) => [workspaceId, path])).toEqual([["alpha", "AGENTS.md"]]);

    await open(shown);
    expect(openFile).toHaveBeenCalledWith("/p/alpha/AGENTS.md", "alpha");
  });
});
