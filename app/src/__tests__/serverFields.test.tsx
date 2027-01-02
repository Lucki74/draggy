// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import McpPanel from "../settings/McpPanel";
import { translations } from "../translations";
import type { McpServerConfig } from "../types";

/** The fields of a server, from what is typed to what is saved. */

const t = (key: string) => translations.en[key];
const FILES = {
  id: "files", name: "Files", description: "", package: "files-mcp", docs: "", source: "registry", args: [],
  arguments: [{ key: "folders", label: "Folders", multiple: true, required: true }, { key: "mode", label: "Mode" }],
  env: [{ key: "KEY", label: "Key", secret: true }, { key: "SECOND", label: "Second", secret: true }],
};

async function open(over: Partial<McpServerConfig> = {}, more: Record<string, unknown> = {}) {
  let quit: (() => unknown) | undefined;
  const api = {
    catalogue: async () => ({ success: true, servers: [FILES] }),
    config: vi.fn(async () => ({ success: true, config: { files: { enabled: false, env: {}, arguments: {}, ...over } } })),
    running: async () => ({ success: true, servers: [] }),
    enabled: async () => ({ success: true, ids: [] }),
    setEnabled: vi.fn(async () => ({ success: true })),
    start: async () => ({ success: true }),
    save: vi.fn(async (_id: string, _entry: McpServerConfig) => ({ success: true })),
    ...more,
  };
  (window as unknown as { draggy: unknown }).draggy = {
    mcp: api,
    onBeforeQuit: (handler: () => unknown) => {
      quit = handler;
      return () => {};
    },
  };
  const page = render(<McpPanel t={t} />);
  await act(async () => {});
  await act(async () => void fireEvent.click(screen.getByRole("button", { name: /Actions for .*Files/ })));
  await act(async () => void fireEvent.click(screen.getByRole("menuitem", { name: t("mcpConfigure") })));
  return { api, page, quit: () => quit?.() };
}
const field = (label: string) => screen.getByLabelText<HTMLInputElement | HTMLTextAreaElement>(new RegExp(`^${label}`));
const type = (label: string, value: string) => fireEvent.change(field(label), { target: { value } });
const leave = async (label: string) => {
  await act(async () => void fireEvent.blur(field(label)));
};

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

it("takes several values, one per line", async () => {
  const { api } = await open({ arguments: { folders: ["/home/me/Notes", "/home/me/Work"] } });
  expect(field("Folders").value).toBe("/home/me/Notes\n/home/me/Work");

  // A new line stays while it is still empty, or there would be no way to begin the next value.
  type("Folders", "/home/me/Notes\n/home/me/Work\n");
  expect(field("Folders").value).toBe("/home/me/Notes\n/home/me/Work\n");
  type("Folders", "/home/me/Notes\n/home/me/Work\n /srv/shared \n\n");
  await leave("Folders");

  const folders = ["/home/me/Notes", "/home/me/Work", "/srv/shared"];
  expect(api.save).toHaveBeenLastCalledWith("files", expect.objectContaining({ arguments: { folders } }));
});

it("saves a key once, when its field is left", async () => {
  const { api } = await open();
  for (const value of ["s", "sk", "sk-1"]) type("Key", value);
  await act(async () => {});
  expect(api.save).not.toHaveBeenCalled();

  await leave("Key");
  await leave("Key");

  expect(api.save).toHaveBeenCalledTimes(1);
  expect(api.save).toHaveBeenCalledWith("files", expect.objectContaining({ env: { KEY: "sk-1" } }));
});

it("saves on Enter", async () => {
  const { api } = await open();
  type("Key", "sk-1");
  await act(async () => void fireEvent.keyDown(field("Key"), { key: "Enter" }));
  expect(api.save).toHaveBeenCalledTimes(1);
});

it("does not save half a key when only the window loses the focus", async () => {
  const { api } = await open();
  field("Key").focus();
  type("Key", "sk-");
  await leave("Key");
  expect(api.save).not.toHaveBeenCalled();
  expect(field("Key").value).toBe("sk-");
});

it("saves what was typed when the page closes, and only then", async () => {
  const { api, page } = await open();
  type("Key", "sk-1");
  await act(async () => page.unmount());
  expect(api.save).toHaveBeenCalledTimes(1);
  expect(api.save).toHaveBeenCalledWith("files", expect.objectContaining({ env: { KEY: "sk-1" } }));
});

it("holds a quit until what was typed is saved", async () => {
  let done = () => {};
  const save = vi.fn(() => new Promise((resolve) => (done = () => resolve({ success: true }))));
  const { quit } = await open({}, { save });
  type("Key", "sk-1");

  const answered = vi.fn();
  const waiting = Promise.resolve(quit()).then(answered);
  await act(async () => {});
  expect(save).toHaveBeenCalledTimes(1);
  expect(answered).not.toHaveBeenCalled();

  done();
  await waiting;
});

it("saves the field first and the switch after it", async () => {
  const saves: [McpServerConfig, () => void][] = [];
  const save = vi.fn((_id: string, entry: McpServerConfig) => new Promise((resolve) => saves.push([entry, () => resolve({ success: true })])));
  await open({ arguments: { folders: ["/a"] } }, { save });

  type("Key", "sk-1");
  await leave("Key");
  await act(async () => void fireEvent.click(screen.getByRole("switch", { name: "Files" })));

  // The switch waits, as the two could otherwise be written the other way round.
  expect(saves).toHaveLength(1);
  await act(async () => saves[0][1]());
  expect(saves.map(([entry]) => [entry.enabled, entry.env.KEY])).toEqual([[false, "sk-1"], [true, "sk-1"]]);
});

it("keeps what is being typed when the saved keys arrive", async () => {
  const { api } = await open({ keysUnread: true });
  type("Key", "sk-1");
  let done = () => {};
  api.save.mockImplementationOnce(() => new Promise((resolve) => (done = () => resolve({ success: true }))));
  await leave("Key");
  type("Second", "typed meanwhile");
  await act(async () => done());
  expect(field("Second").value).toBe("typed meanwhile");
});
