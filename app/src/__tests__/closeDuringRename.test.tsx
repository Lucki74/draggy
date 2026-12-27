// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import Explorer from "../files/Explorer";
import { createProject } from "../workspaces";
import type { AppSettings } from "../types";

/** Leaving a file in the Files tab while its rename is still running, on a disk that remembers what it holds. */

const settings = { language: "en" } as unknown as AppSettings;
const workspace = createProject("project", "/project");
const OLD = "/project/old.ts";
const NEW = "/project/new.ts";
const OTHER = "/project/other.ts";

let disk: Record<string, string>;
/** Whether the disk carries out a rename. It does so at once, and the app hears of it only with `endRename`. */
let renames: boolean;
let endRename: () => void;
const move = vi.fn();
const write = vi.fn();

beforeEach(() => {
  disk = { [OLD]: "first\n", [OTHER]: "other\n" };
  renames = true;
  move.mockReset().mockImplementation((_workspace: string, from: string, to: string) => {
    if (renames) {
      disk[to] = disk[from];
      delete disk[from];
    }
    return new Promise((resolve) => (endRename = () => resolve({ success: renames })));
  });
  write.mockReset().mockImplementation(async (_workspace: string, path: string, text: string) => {
    disk[path] = text;
    return { success: true };
  });
  (window as unknown as { draggy: unknown }).draggy = {
    files: {
      read: async (_workspace: string, path: string) => ({ success: true, path, text: disk[path] }),
      list: async () => ({
        success: true,
        entries: Object.keys(disk).map((path) => ({ name: path.split("/").pop(), path, isDirectory: false, size: 1, modified: 0 })),
      }),
      write,
      move,
      onChanged: () => () => undefined,
    },
  };
});

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const openOld = () => act(async () => void render(<Explorer settings={settings} workspace={workspace} initialPath={OLD} />));
const type = (text: string) => fireEvent.change(screen.getByLabelText("old.ts"), { target: { value: text } });
const goToOther = () => act(async () => void fireEvent.click(screen.getByText("other.ts")));
const startRename = async () => {
  await act(async () => void fireEvent.click(screen.getByLabelText("More")));
  await act(async () => void fireEvent.click(screen.getByText("Rename")));
  const field = screen.getByLabelText("Rename");
  fireEvent.change(field, { target: { value: "new.ts" } });
  await act(async () => void fireEvent.keyDown(field, { key: "Enter" }));
};

it("writes what was typed during the rename to the new name only", async () => {
  await openOld();
  await startRename();
  type("mine\n");
  await goToOther();
  await act(async () => endRename());
  expect(disk).toEqual({ [NEW]: "mine\n", [OTHER]: "other\n" });
});

it("writes it to the old name when the rename fails", async () => {
  renames = false;
  await openOld();
  await startRename();
  type("mine\n");
  await goToOther();
  await act(async () => endRename());
  expect(disk).toEqual({ [OLD]: "mine\n", [OTHER]: "other\n" });
});

it("writes what was typed during the save before the rename to the new name only", async () => {
  await openOld();
  let land!: () => void;
  write.mockImplementationOnce(async (_workspace: string, path: string, text: string) => {
    await new Promise<void>((resolve) => (land = resolve));
    disk[path] = text;
    return { success: true };
  });
  type("older\n");
  await startRename();
  type("newer\n");
  await goToOther();
  await act(async () => land());
  await act(async () => endRename());
  expect(move).toHaveBeenCalledOnce();
  expect(write.mock.calls.map(([, path, text]) => [path, text])).toEqual([[OLD, "older\n"], [NEW, "newer\n"]]);
  expect(disk).toEqual({ [NEW]: "newer\n", [OTHER]: "other\n" });
});

it("leaves the edits to an editor that opened the file again meanwhile", async () => {
  renames = false;
  await openOld();
  await startRename();
  type("mine\n");
  await goToOther();
  await act(async () => void fireEvent.click(screen.getByText("old.ts")));
  expect((screen.getByLabelText("old.ts") as HTMLTextAreaElement).value).toBe("mine\n");
  type("newer\n");
  await act(async () => void fireEvent.keyDown(screen.getByLabelText("old.ts"), { key: "s", ctrlKey: true }));
  await act(async () => endRename());
  expect(disk[OLD]).toBe("newer\n");
});

it("keeps edits it could not write with the renamed file", async () => {
  await openOld();
  await startRename();
  type("mine\n");
  await goToOther();
  write.mockResolvedValueOnce({ success: false, error: "The disk is full." });
  await act(async () => endRename());
  expect(disk[OLD]).toBeUndefined();
  expect(screen.getByLabelText("other.ts")).toBeTruthy();
  await act(async () => void fireEvent.click(screen.getByText("new.ts")));
  expect((screen.getByLabelText("new.ts") as HTMLTextAreaElement).value).toBe("mine\n");
});
