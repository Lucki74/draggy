// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { useWorkspaces } from "../app/useWorkspaces";
import { createProject } from "../workspaces";
import type { Workspace } from "../types";

afterEach(() => {
  delete (window as unknown as { draggy?: unknown }).draggy;
});

it("saves the mode to go back to with the project, and a mode the user picks clears it", async () => {
  const project: Workspace = { ...createProject("", "/work/app"), id: "p1", permissionMode: "auto" };
  const save = vi.fn(async (workspace: Workspace) => ({ success: true, workspace }));
  (window as unknown as { draggy: unknown }).draggy = {
    workspaces: { list: async () => ({ success: true, workspaces: [project] }), save },
  };
  const { result } = renderHook(() => useWorkspaces());
  await waitFor(() => expect(result.current.workspaces[0]?.id).toBe("p1"));

  act(() => result.current.setPermissionMode("p1", "plan", "auto"));
  expect(save).toHaveBeenLastCalledWith(expect.objectContaining({ permissionMode: "plan", settings: { planReturn: "auto" } }));

  // It waits for the first save.
  await act(async () => result.current.setPermissionMode("p1", "ask"));
  expect(save.mock.lastCall?.[0]).toMatchObject({ permissionMode: "ask" });
  expect(save.mock.lastCall?.[0].settings.planReturn).toBeUndefined();
});
