// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY, flushSessionSaves } from "../storage";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import type { FakeApi } from "./helpers/draggyApi";
import { runAgentTurn } from "../agent/agentLoop";
import { translations } from "../translations";
import type { ChatSession } from "../types";

const en = translations.en;

vi.mock("../agent/agentLoop", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../agent/agentLoop")>();
  return { ...actual, runAgentTurn: vi.fn(actual.runAgentTurn) };
});

const base = { name: "", settings: {}, grants: [], createdAt: 0, updatedAt: 0 };
const chats = { ...base, id: "default", kind: "chat", rootPath: null, permissionMode: "auto" };
const alpha = { ...base, id: "alpha", name: "alpha", kind: "project", rootPath: "/p/alpha", permissionMode: "auto" };
const beta = { ...base, id: "beta", name: "beta", kind: "project", rootPath: "/p/beta", permissionMode: "plan" };

const betaChat: ChatSession = {
  id: "beta-1",
  workspaceId: "beta",
  title: "Beta notes",
  updatedAt: 1,
  isGenerating: false,
  messages: [{ id: "m1", role: "user", content: "hello from beta" }],
};

describe("chats of a project other than the one on screen", () => {
  let api: FakeApi;
  let stored: ChatSession[];
  let saved: ChatSession[];

  beforeEach(() => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
    api = installFakeDraggyApi();
    stored = [];
    saved = [];
    const db = (window as unknown as { draggy: { db: Record<string, unknown> } }).draggy.db;
    Object.assign(db, {
      loadChats: async () => ({ success: true, chats: stored }),
      saveChat: async (session: ChatSession) => {
        saved.push(session);
        return { success: true };
      },
      deleteChat: async () => ({ success: true }),
    });
    vi.mocked(runAgentTurn).mockImplementation(() => new Promise(() => {}));
  });

  afterEach(async () => {
    cleanup();
    await flushSessionSaves();
    clearFakeDraggyApi();
    localStorage.clear();
    vi.mocked(runAgentTurn).mockReset();
  });

  async function openOn(workspaceId: string) {
    api.workspaces = [chats, alpha, beta];
    localStorage.setItem("draggy_mode", "code");
    localStorage.setItem("draggy_workspace", workspaceId);
    render(<App />);
    await screen.findByRole("radio", { name: "Code" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));
  }

  const sidebarRow = (title: string) =>
    document.querySelector<HTMLButtonElement>(`[data-region=sidebar] button[data-session-row]`) &&
    [...document.querySelectorAll<HTMLButtonElement>("[data-region=sidebar] button[data-session-row]")].find((row) => row.textContent?.includes(title));

  async function send(text: string) {
    const composer = document.querySelector("form textarea") as HTMLTextAreaElement;
    fireEvent.change(composer, { target: { value: text } });
    await act(async () => fireEvent.submit(composer.closest("form") as HTMLFormElement));
  }

  it("opens a chat listed under another project in that project", async () => {
    stored = [betaChat];
    await openOn("alpha");
    expect(screen.getByRole("button", { name: /yolo/i })).toBeTruthy();

    await act(async () => sidebarRow("Beta notes")!.click());

    expect(await screen.findByText("hello from beta")).toBeTruthy();
    expect(screen.getByRole("button", { name: /plan only/i })).toBeTruthy();
  });

  it("runs a message sent from that chat in the chat's own project", async () => {
    stored = [betaChat];
    await openOn("alpha");
    await act(async () => sidebarRow("Beta notes")!.click());
    await send("list the files");

    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    const request = vi.mocked(runAgentTurn).mock.calls[0][0];
    expect(request.chatId).toBe("beta-1");
    expect({ workspaceId: request.workspaceId, root: request.environment.projectRoot, mode: request.permission?.mode }).toEqual({
      workspaceId: "beta",
      root: "/p/beta",
      mode: "plan",
    });
  });

  it("stays in the open project when an import into another one ends", async () => {
    stored = [betaChat];
    await openOn("alpha");
    let end = (_: unknown) => {};
    const importSession = vi.fn(() => new Promise((resolve) => (end = resolve)));
    Object.assign(window.draggy!, { importSession });
    fireEvent.click(screen.getByRole("button", { name: en.importSession }));
    expect(importSession).toHaveBeenCalledWith({ workspaceId: "alpha" });
    await act(async () => sidebarRow("Beta notes")!.click());
    await act(async () => end({ imported: true, chat: { ...betaChat, id: "alpha-1", workspaceId: "alpha", title: "Imported" } }));
    await vi.waitFor(() => expect(sidebarRow("Imported")).toBeTruthy());

    expect(await screen.findByText("hello from beta")).toBeTruthy();
    await send("for beta");
    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    expect(vi.mocked(runAgentTurn).mock.calls[0][0].chatId).toBe("beta-1");
  });

  it("keeps a project the database would not remove, with its chats, and says why", async () => {
    stored = [betaChat];
    await openOn("beta");
    const workspaces = (window as unknown as { draggy: { workspaces: Record<string, unknown> } }).draggy.workspaces;
    const remove = vi.fn(async () => ({ success: false, error: "database is locked" }));
    workspaces.remove = remove;

    fireEvent.click(screen.getAllByRole("button", { name: en.projectActions })[1]);
    fireEvent.click(screen.getByRole("menuitem", { name: en.removeProject }));
    await act(async () => fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: en.removeProject })));

    expect(remove).toHaveBeenCalledWith("beta");
    expect(await screen.findByText(en.projectNotRemoved.replace("{reason}", "database is locked"))).toBeTruthy();
    expect(sidebarRow("Beta notes")).toBeTruthy();
  });

  it("reopens the first chat of a new project from the sidebar once another project is open", async () => {
    api.workspaces = [chats, alpha];
    localStorage.setItem("draggy_mode", "code");
    localStorage.setItem("draggy_workspace", "default");
    const workspaces = (window as unknown as { draggy: { workspaces: Record<string, unknown> } }).draggy.workspaces;
    workspaces.pickFolder = async () => ({ success: true, path: "/p/gamma" });
    render(<App />);
    await screen.findByRole("radio", { name: "Code" });
    await act(async () => new Promise((resolve) => setTimeout(resolve, 50)));

    await act(async () => screen.getAllByRole("button", { name: /new project/i })[0].click());
    const gamma = api.savedWorkspaces.at(-1) as { id: string };
    await send("first words in gamma");
    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());

    const first = vi.mocked(runAgentTurn).mock.calls[0][0];
    expect(first.chatId).toBe(`blank-${gamma.id}`);
    await flushSessionSaves();
    expect(saved.at(-1)).toMatchObject({ id: `blank-${gamma.id}`, workspaceId: gamma.id });

    // To alpha through the project's own "new session" button, then back to gamma's chat by its row.
    const newSession = screen.getAllByRole("button", { name: /new chat in this project/i });
    await act(async () => newSession[0].click());
    expect(screen.getByRole("button", { name: /yolo/i })).toBeTruthy();
    await act(async () => sidebarRow("first words in gamma")!.click());

    await waitFor(() => expect(screen.getAllByText("first words in gamma").length).toBeGreaterThan(1));
  });

  it("keeps an always-allow with the project the turn ran in", async () => {
    stored = [betaChat];
    await openOn("alpha");
    await act(async () => sidebarRow("Beta notes")!.click());
    await send("clean the build folder");
    await vi.waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    const [request, host] = vi.mocked(runAgentTurn).mock.calls[0];

    // The approval card shows in the chat's transcript, so the person opens the chat in beta to answer it.
    await act(async () => screen.getAllByRole("button", { name: /new chat in this project/i })[1].click());
    await act(async () => sidebarRow("Beta notes")!.click());
    await act(async () => host.onGrant?.({ tool: "run_command", target: "rm -rf build" }));

    const kept = api.savedWorkspaces.at(-1) as { id: string };
    expect(kept.id).toBe(request.workspaceId);
  });

  it("reopens a project's first chat after a restart", async () => {
    stored = [{ ...betaChat, id: "blank-beta", title: "First in beta" }];
    await openOn("beta");
    expect(await screen.findByText("hello from beta")).toBeTruthy();
  });
});
