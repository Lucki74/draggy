// @vitest-environment jsdom
import { StrictMode, useState } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { defaultSettings, loadSettings } from "../app/settings";
import { acceptEditsBecomes, projectMoved, settingsMoved, useSmartMove } from "../app/smartMove";
import { useWorkspaces } from "../app/useWorkspaces";
import type { Routine } from "../routines/store";
import { SETTINGS_KEY } from "../storage";
import type { AppSettings, PermissionMode, Workspace } from "../types";
import { createProject, fallbackWorkspace } from "../workspaces";

const MODES: PermissionMode[] = ["plan", "ask", "acceptEdits", "smart", "turbo", "auto"];
const project = (mode: PermissionMode, planReturn?: PermissionMode): Workspace => ({
  ...createProject("", `/work/${mode}`),
  id: mode,
  permissionMode: mode,
  settings: planReturn ? { planReturn } : {},
});

/** The app as it starts: settings from storage, projects from the database, and the move between them. */
function start(stored: Workspace[], { list = true, model = false, unread = false, unsaved = "" }: { list?: boolean; model?: boolean | null; unread?: boolean; unsaved?: string } = {}) {
  const saves: Workspace[] = [];
  const install = vi.fn();
  (window as unknown as { draggy: unknown }).draggy = {
    risk: { status: async () => (model === null ? Promise.reject(new Error("no answer")) : { supported: true, installed: model }), install },
    workspaces: {
      list: async () => (list ? { success: true, workspaces: structuredClone(stored) } : { success: false }),
      save: async (workspace: Workspace) => {
        if (workspace.id === unsaved) return { success: false, error: "the disk is full" };
        saves.push(workspace);
        stored.splice(stored.findIndex((one) => one.id === workspace.id), 1, workspace);
        return { success: true, workspace };
      },
    },
  };
  const hook = renderHook(
    () => {
      const [settings, setSettings] = useState<AppSettings>(loadSettings);
      const workspaces = useWorkspaces();
      useSmartMove(settings, unread, setSettings, workspaces.workspaces, workspaces.moveAcceptEdits);
      return { settings, setSettings, workspaces };
    },
    { wrapper: StrictMode },
  );
  return { hook, saves, install };
}

const saveSettings = (change: object) => localStorage.setItem(SETTINGS_KEY, JSON.stringify({ ...defaultSettings, ...change }));
const routine = (mode: PermissionMode) => ({ id: "r", name: "R", prompt: "p", schedule: "every day at 9", permissionMode: mode }) as Routine;

afterEach(() => {
  cleanup();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("what is left of Accept edits", () => {
  it("becomes Smart, or Ask first where Smart would run commands nobody let it run", () => {
    expect(acceptEditsBecomes(true, true)).toBe("smart");
    expect(acceptEditsBecomes(true, false)).toBe("smart");
    expect(acceptEditsBecomes(false, false)).toBe("smart");
    expect(acceptEditsBecomes(false, true)).toBe("ask");
  });

  it.each(MODES.flatMap((mode) => (["smart", "ask"] as const).map((to) => [mode, to] as const)))("moves no other mode: %s with a move to %s", (mode, to) => {
    const then = mode === "acceptEdits" ? to : mode;
    const before = { ...defaultSettings, codePermissionMode: mode, routines: [routine(mode)] };
    expect(settingsMoved({ ...before, smartApprovals: true } as AppSettings, to)).toEqual({ ...before, codePermissionMode: then, routines: [routine(then)] });
    expect(projectMoved(project(mode), to).permissionMode).toBe(then);
    expect(projectMoved(project("plan", mode), to)).toMatchObject({ permissionMode: "plan", settings: { planReturn: then } });
  });

  it("leaves the chats' own workspace alone", () => {
    const chats = { ...fallbackWorkspace(), permissionMode: "acceptEdits" as const };
    expect(projectMoved(chats, "smart")).toBe(chats);
  });

  it.each([
    ["the switch on, the model here", { smartApprovals: true }, true, "smart"],
    ["the switch on, no model", { smartApprovals: true }, false, "smart"],
    ["the switch off, the model still here", { smartApprovals: false }, true, "ask"],
    ["the switch off, no model", { smartApprovals: false }, false, "smart"],
    ["the switch never touched, no model", {}, false, "smart"],
  ] as const)("moves at the start with %s, and downloads nothing", async (_case, change, model, then) => {
    saveSettings({ codePermissionMode: "acceptEdits", routines: [routine("acceptEdits")], ...change });
    const stored = MODES.map((mode) => project(mode));
    const one = start(stored, { model });
    const now = () => one.hook.result.current;
    await waitFor(() => expect(now().settings.codePermissionMode).toBe(then));
    const modes = ["plan", "ask", then, "smart", "turbo", "auto"];
    expect(stored.map((each) => each.permissionMode)).toEqual(modes);
    expect(now().workspaces.workspaces.map((each) => each.permissionMode)).toEqual(modes);
    expect(now().settings.routines[0].permissionMode).toBe(then);
    expect(now().settings).not.toHaveProperty("smartApprovals");
    expect(one.install).not.toHaveBeenCalled();
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(now().settings));
    one.hook.unmount();

    // The model came or went since. A second start still changes nothing.
    const two = start(stored, { model: !model });
    await waitFor(() => expect(two.hook.result.current.workspaces.workspaces).toHaveLength(MODES.length));
    await act(async () => {});
    expect(two.saves).toEqual([]);
    expect(two.hook.result.current.settings.codePermissionMode).toBe(then);
    expect(stored.map((each) => each.permissionMode)).toEqual(modes);
  });

  it("treats settings that never held a mode as on the old default", async () => {
    const { codePermissionMode: _none, ...old } = defaultSettings;
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(old));
    const { hook } = start([], { model: true });
    await waitFor(() => expect(hook.result.current.settings.codePermissionMode).toBe("ask"));
  });

  it("moves one that comes in later, as a phone on an older page sends it", async () => {
    saveSettings({});
    const stored = [project("turbo")];
    const { hook } = start(stored, { model: true });
    await waitFor(() => expect(hook.result.current.workspaces.workspaces[0].id).toBe("turbo"));
    act(() => hook.result.current.workspaces.setPermissionMode("turbo", "acceptEdits"));
    await waitFor(() => expect(stored[0].permissionMode).toBe("ask"));
    expect(hook.result.current.workspaces.workspaces[0].permissionMode).toBe("ask");
  });

  it.each([
    ["the projects", { list: false }],
    ["the model's state", { model: null }],
    ["the settings", { model: true, unread: true }],
  ])("keeps the old rule until the next start when %s could not be read", async (_case, answers) => {
    saveSettings({ codePermissionMode: "acceptEdits", smartApprovals: true });
    const { hook, saves } = start([project("acceptEdits")], answers);
    await act(async () => {});
    expect(saves).toEqual([]);
    expect(hook.result.current.settings.codePermissionMode).toBe("acceptEdits");
    expect(hook.result.current.settings).toHaveProperty("smartApprovals", true);
  });
});

describe("a project that could not be saved", () => {
  it("keeps the switch, so the next start moves it to the same mode as the others", async () => {
    saveSettings({ smartApprovals: true });
    const stored = [project("acceptEdits"), { ...project("acceptEdits"), id: "full" }];
    const first = start(stored, { model: true, unsaved: "full" });
    await waitFor(() => expect(first.hook.result.current.workspaces.problem).not.toBeNull());
    expect(stored.map((one) => one.permissionMode)).toEqual(["smart", "acceptEdits"]);
    expect(first.hook.result.current.settings).toHaveProperty("smartApprovals", true);
    first.hook.unmount();

    const second = start(stored, { model: true });
    await waitFor(() => expect(second.hook.result.current.settings).not.toHaveProperty("smartApprovals"));
    expect(stored.map((one) => one.permissionMode)).toEqual(["smart", "smart"]);
  });
});

describe("a model that is not there", () => {
  it.each([
    ["missing", { success: false, error: "the risk model is not installed" }],
    ["still loading or broken", { success: true }],
  ])("rates nothing when it is %s", async (_case, answer) => {
    const { rateCommand } = await import("../agent/riskModel");
    await expect(rateCommand("npm test", "bash")).rejects.toThrow();
    (window as unknown as { draggy: unknown }).draggy = { risk: { rate: vi.fn(async () => answer) } };
    await expect(rateCommand("npm test", "bash")).rejects.toThrow();
  });
});
