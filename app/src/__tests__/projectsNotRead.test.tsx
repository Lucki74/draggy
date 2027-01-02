// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, renderHook } from "@testing-library/react";
import { useWorkspaces } from "../app/useWorkspaces";
import { DEFAULT_WORKSPACE_ID, createProject, fallbackWorkspace } from "../workspaces";
import type { Workspace } from "../types";

/** The projects and the permissions given in them, when the database is busy or a save fails. */

const refused = { success: false, error: "database is locked" };
const saved = { ...fallbackWorkspace(), createdAt: 1, grants: [{ tool: "web_search" }] };
const project: Workspace = { ...createProject("", "/work/app"), id: "p1" };

let list: ReturnType<typeof vi.fn>;
let save: ReturnType<typeof vi.fn>;

beforeEach(() => {
  vi.useFakeTimers();
  list = vi.fn(async () => ({ success: true, workspaces: [saved, project] }));
  save = vi.fn(async (workspace: Workspace) => ({ success: true, workspace }));
  (window as unknown as { draggy: unknown }).draggy = { workspaces: { list, save } };
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  localStorage.clear();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const wait = (ms: number) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));

async function open() {
  const { result } = renderHook(() => useWorkspaces());
  await wait(0);
  return result;
}

describe("projects that could not be read", () => {
  it("are read again, and a permission given until then is not saved over the others", async () => {
    list.mockResolvedValueOnce(refused).mockRejectedValueOnce(new Error("closed"));
    const result = await open();
    expect(result.current.ready).toBe(false);
    expect(result.current.problem).toEqual({ unread: true });

    act(() => result.current.addGrant({ tool: "read_file" }));
    act(() => result.current.setPermissionMode(DEFAULT_WORKSPACE_ID, "ask"));
    expect(save).not.toHaveBeenCalled();

    await wait(30_000);
    expect(list).toHaveBeenCalledTimes(3);
    expect(result.current.workspaces).toHaveLength(2);
    expect(result.current.active.grants).toEqual([{ tool: "web_search" }]);
    expect(result.current.ready).toBe(true);
    expect(result.current.problem).toBeNull();
    expect(save).not.toHaveBeenCalled();
  });

  it("are never saved over when no read works", async () => {
    list.mockResolvedValue(refused);
    const result = await open();
    await wait(60_000);
    act(() => result.current.dismissProblem());
    act(() => result.current.addGrant({ tool: "read_file" }));
    await wait(60_000);
    expect(result.current.problem).toBeNull();
    expect(result.current.ready).toBe(false);
    expect(save).not.toHaveBeenCalled();
  });
});

describe("permissions", () => {
  it("given at the same moment are all kept, and saved one after the other", async () => {
    const result = await open();
    const done: (() => void)[] = [];
    save.mockImplementation((workspace: Workspace) => new Promise((resolve) => done.push(() => resolve({ success: true, workspace }))));

    act(() => {
      result.current.addGrant({ tool: "read_file" });
      result.current.addGrant({ tool: "write_file" });
    });
    expect(save).toHaveBeenCalledTimes(1);
    done[0]();
    await wait(0);

    const tools = ["web_search", "read_file", "write_file"];
    expect(result.current.active.grants.map((one) => one.tool)).toEqual(tools);
    expect(save.mock.lastCall?.[0].grants.map((one: { tool: string }) => one.tool)).toEqual(tools);
  });

  it.each([
    ["answered with an error", async () => refused],
    ["failed", async () => Promise.reject(new Error("database is locked"))],
  ])("taken back are said not to be saved when the save %s", async (_how, answer) => {
    const result = await open();
    save.mockImplementation(answer);
    act(() => result.current.revokeGrant(DEFAULT_WORKSPACE_ID, { tool: "web_search" }));
    await wait(0);
    expect(result.current.active.grants).toEqual([]);
    expect(result.current.problem).toEqual({ unread: false, reason: "database is locked" });
  });
});
