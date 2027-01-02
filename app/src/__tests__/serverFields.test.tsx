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
