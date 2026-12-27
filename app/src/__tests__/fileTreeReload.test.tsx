// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import Explorer from "../files/Explorer";
import FilesPane from "../files/FilesPane";
import { Channel } from "./helpers/draggyApi";
import type { AppSettings, DirectoryEntry, Workspace } from "../types";

/** What the project tree reads again when something on disk changes, and what it shows meanwhile. */

type Change = { workspaceId: string; path?: string; from?: string };

const t = (key: string) => key;
const settings = { language: "en" } as unknown as AppSettings;

let changes: Channel<Change>;
/** The disk: each folder's path and what is in it. A name ending in a slash is a folder. */
let disk: Record<string, string[]>;
let listDelay: number;
let list: ReturnType<typeof vi.fn<typeof listDisk>>;

const entriesOf = (folder: string): DirectoryEntry[] => {
  const separator = folder.includes("\\") ? "\\" : "/";
  return disk[folder].map((item) => {
    const name = item.replace(/\/$/, "");
    return { name, path: `${folder}${separator}${name}`, isDirectory: item.endsWith("/"), size: 1, modified: 0 };
  });
};

async function listDisk(_workspace: string, folder: string) {
  const answer = disk[folder] ? { success: true, path: folder, entries: entriesOf(folder) } : { success: false, error: "gone" };
  if (listDelay) await new Promise((resolve) => setTimeout(resolve, listDelay));
  return answer;
}

beforeEach(() => {
  vi.useFakeTimers();
  changes = new Channel<Change>();
  disk = {};
  listDelay = 0;
  list = vi.fn(listDisk);
  (window as unknown as { draggy: unknown }).draggy = { files: { list, onChanged: changes.subscribe } };
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

const pass = (ms: number) => act(async () => void (await vi.advanceTimersByTimeAsync(ms)));
const emit = (path?: string, from?: string) => act(async () => changes.emit({ workspaceId: "w", path, from }));
const row = (name: string) => screen.queryByTitle(name);
const readFolders = () => list.mock.calls.map((call) => String(call[1]));

const pane = (rootPath: string, workspaceId = "w") => <FilesPane workspaceId={workspaceId} rootPath={rootPath} t={t} />;
const explorer = (rootPath: string, workspaceId = "w") => (
  <Explorer settings={settings} workspace={{ id: workspaceId, rootPath } as unknown as Workspace} />
);

/** Renders the tree, opens these folders and forgets the reads that took. */
async function show(screenOf: typeof pane, root: string, folders: string[]) {
  const view = render(screenOf(root));
  await pass(500);
  for (const folder of folders) {
    fireEvent.click(row(folder)!);
    await pass(500);
  }
  list.mockClear();
  return view;
}

const FOLDERS = Array.from({ length: 10 }, (_, index) => `d${index}`);
const manyFolders = () => {
  disk["/p"] = [...FOLDERS.map((name) => `${name}/`), "target/"];
  for (const name of FOLDERS) disk[`/p/${name}`] = [`${name}-first.ts`, `${name}-second.ts`];
};

describe.each([
  ["the Files pane", pane],
  ["the Explorer", explorer],
])("%s when files change", (_name, screenOf) => {
  it("reads nothing for a burst in a folder that is not open", async () => {
    manyFolders();
    await show(screenOf, "/p", FOLDERS);

    for (let index = 0; index < 100; index++) await emit(`/p/target/debug/deps/x${index}.o`);
    await pass(1000);
    expect(list).not.toHaveBeenCalled();
  });

  it("gathers a burst across open folders, keeps every row meanwhile and ends on what is on disk", async () => {
    manyFolders();
    await show(screenOf, "/p", FOLDERS);
    listDelay = 5;

    for (let index = 0; index < 100; index++) {
      const name = FOLDERS[index % FOLDERS.length];
      disk[`/p/${name}`] = [`${name}-first.ts`, `${name}-second.ts`, `${name}-new${index}.ts`];
      await emit(`/p/${name}/${name}-new${index}.ts`);
      await pass(1);
      for (const folder of FOLDERS) expect(row(`${folder}-second.ts`), `${folder} after change ${index}`).toBeTruthy();
    }
    await pass(1000);

    for (const [index, name] of FOLDERS.entries()) expect(row(`${name}-new${90 + index}.ts`)).toBeTruthy();
    // One read at once, then every changed folder at 100 ms and again for the last changes.
    expect(list.mock.calls.length).toBeLessThanOrEqual(1 + 2 * FOLDERS.length);
  });

  it("reads every open folder once for changes that name no path", async () => {
    disk = { "/p": ["src/", "docs/"], "/p/src": ["a.ts"], "/p/docs": ["b.md"] };
    await show(screenOf, "/p", ["src", "docs"]);

    disk["/p/docs"] = ["c.md"];
    await emit();
    expect(readFolders().sort()).toEqual(["/p", "/p/docs", "/p/src"]);
    expect(row("c.md")).toBeTruthy();

    await emit("");
    await emit();
    expect(list).toHaveBeenCalledTimes(3);
    await pass(100);
    expect(list).toHaveBeenCalledTimes(6);
  });

  it("matches a Windows path with the verbatim prefix to the open folder", async () => {
    const root = "C:\\project";
    disk = { [root]: ["src/", "docs/"], [`${root}\\src`]: ["a.ts"], [`${root}\\docs`]: ["b.md"] };
    await show(screenOf, root, ["src", "docs"]);

    disk[`${root}\\src`] = ["a.ts", "new.ts"];
    await emit("\\\\?\\C:\\project\\src\\new.ts");
    expect(row("new.ts")).toBeTruthy();
    expect(readFolders()).toEqual([`${root}\\src`]);
  });

  it("shows a subfolder that is made, renamed and deleted", async () => {
    disk = { "/p": ["src/"], "/p/src": ["a.ts"] };
    await show(screenOf, "/p", ["src"]);

    disk["/p/src"] = ["a.ts", "made/"];
    await emit("/p/src/made");
    expect(row("made")).toBeTruthy();
    await pass(100);

    disk["/p/src"] = ["a.ts"];
    disk["/p"] = ["src/", "renamed/"];
    await emit("/p/renamed", "/p/src/made");
    expect(row("made")).toBeNull();
    expect(row("renamed")).toBeTruthy();
    await pass(100);

    disk["/p"] = ["src/"];
    await emit("/p/renamed");
    expect(row("renamed")).toBeNull();
    expect(row("a.ts")).toBeTruthy();
  });

  it("drops what was waiting when another project opens, and shows that one", async () => {
    disk = { "/p": ["src/"], "/p/src": ["a.ts"], "/other": ["other.ts"] };
    const view = await show(screenOf, "/p", ["src"]);

    await emit("/p/src/a.ts");
    await emit("/p/src/b.ts");
    list.mockClear();
    view.rerender(screenOf("/other", "w2"));
    await pass(1000);

    expect(readFolders()).toEqual(["/other"]);
    expect(row("other.ts")).toBeTruthy();
  });

  it("reads nothing more once it is closed", async () => {
    disk = { "/p": ["a.ts"] };
    const view = await show(screenOf, "/p", []);
    await emit("/p/a.ts");
    await emit("/p/b.ts");
    list.mockClear();
    view.unmount();
    await pass(1000);
    expect(list).not.toHaveBeenCalled();
    expect(changes.count).toBe(0);
  });
});

describe("the tree while the disk is busy", () => {
  it("follows a project opened through a link, whose listings answer with real paths", async () => {
    disk = { "/real": ["src/"], "/real/src": ["a.ts"] };
    list.mockImplementation((workspace, folder) => listDisk(workspace, folder.replace(/^\/link/, "/real")));
    await show(pane, "/link", ["src"]);

    disk["/real/src"] = ["a.ts", "new.ts"];
    await emit("/link/src/new.ts");
    expect(row("new.ts")).toBeTruthy();
    expect(readFolders()).toEqual(["/real/src"]);

    await pass(100);
    list.mockClear();
    await emit("/link/target/debug/x.o");
    await pass(100);
    expect(list).not.toHaveBeenCalled();
  });

  it("reads the open folders inside one that was replaced", async () => {
    disk = { "/p": ["src/"], "/p/src": ["ui/"], "/p/src/ui": ["old.ts"] };
    await show(pane, "/p", ["src", "ui"]);

    disk["/p/src/ui"] = ["new.ts"];
    await emit("/p/src");
    expect(row("new.ts")).toBeTruthy();
    expect(row("old.ts")).toBeNull();
  });

  it("keeps up with a long burst when a listing takes longer than the reload interval", async () => {
    disk = { "/p": ["first.ts"] };
    await show(pane, "/p", []);
    listDelay = 250;

    for (let index = 0; index < 20; index++) {
      disk["/p"] = ["first.ts", `new${index}.ts`];
      await emit(`/p/new${index}.ts`);
      await pass(50);
    }
    // Still in the burst: a listing newer than the first one is already shown.
    expect(row("first.ts")).toBeTruthy();
    expect(screen.queryByTitle(/^new\d+\.ts$/)).toBeTruthy();

    await pass(1000);
    expect(row("new19.ts")).toBeTruthy();
  });

  it("does not go back to a read begun before the last revision", async () => {
    disk = { "/p": ["src/"], "/p/src": ["a.ts"] };
    const at = (revision: number) => <FilesPane workspaceId="w" rootPath="/p" t={t} revision={revision} />;
    const view = render(at(1));
    await pass(500);
    fireEvent.click(row("src")!);
    await pass(500);

    listDelay = 300;
    await emit("/p/src/a.ts");
    fireEvent.click(row("src")!);
    listDelay = 0;
    view.rerender(at(2));
    await pass(100);
    expect(row("src")).toBeTruthy();
    await pass(1000);
    expect(row("src")).toBeTruthy();
  });
});
