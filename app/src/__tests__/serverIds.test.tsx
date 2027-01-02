// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, it, vi } from "vitest";
import RemoteServers from "../extensions/RemoteServers";
import { addServer } from "../settings/addServer";
import McpPanel from "../settings/McpPanel";
import { RecipeImportDialog } from "../settings/RecipeImportDialog";
import { translations } from "../translations";
import type { McpServerConfig, Recipe } from "../types";

/** A server that is added never takes the place of one that is already there. */

const t = (key: string) => translations.en[key];
const GITHUB = { id: "github", name: "GitHub", description: "", package: "@acme/github", docs: "", args: [], env: [] };
const entry = (over: Partial<McpServerConfig>): McpServerConfig => ({ enabled: true, env: {}, arguments: {}, ...over });
const listed = (id: string, { name, package: npm, command, args }: McpServerConfig) => ({ ...GITHUB, id, name, package: npm, command, args });

/** A backend that keeps what is saved, and shows added servers in the list as the real one does. */
function backend(config: Record<string, McpServerConfig>, over: Record<string, unknown> = {}) {
  const api = {
    catalogue: async () => ({
      success: true,
      servers: [GITHUB, ...Object.entries(config).filter(([id]) => id !== "github").map(([id, one]) => listed(id, one))],
    }),
    config: async () => ({ success: true, config }),
    running: async () => ({ success: true, servers: [] }),
    enabled: async () => ({ success: true, ids: [] }),
    save: vi.fn(async (id: string, saved: McpServerConfig) => {
      config[id] = saved;
      return { success: true };
    }),
    ...over,
  };
  (window as unknown as { draggy: unknown }).draggy = {
    mcp: api,
    recipes: { render: async () => ({ success: true, prompt: "Go." }) },
  };
  return { api, config };
}
const press = async (name: string) => {
  await act(async () => void fireEvent.click(screen.getByRole("button", { name })));
};
const fill = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });

async function addLocal(name: string, args: string) {
  await press(t("addLocalServer"));
  fill(t("localServerName"), name);
  fill(t("localServerCommand"), "npx");
  fill(t("localServerArgs"), args);
  await press(t("addServer"));
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
});

it("keeps every local server whose name has no Latin letters", async () => {
  const { config } = backend({});
  await act(async () => void render(<McpPanel t={t} />));

  await addLocal("ファイル", "files");
  await addLocal("メモ", "notes");
  await addLocal("Почта", "mail");

  expect(Object.entries(config).map(([id, one]) => [id, one.name, one.args])).toEqual([
    ["local-server", "ファイル", ["files"]],
    ["local-server-2", "メモ", ["notes"]],
    ["local-server-3", "Почта", ["mail"]],
  ]);
});

it("keeps two local servers with the same name, and leaves the first one's id and settings", async () => {
  const first = entry({ name: "Files", command: "npx", args: ["a"], env: { TOKEN: "secret" } });
  const { api, config } = backend({ "local-files": first });
  await act(async () => void render(<McpPanel t={t} />));

  await addLocal("Files", "b");

  expect(config["local-files"]).toBe(first);
  // The mark lets the save refuse when the id was taken in the meantime.
  expect(api.save).toHaveBeenCalledWith("local-files-2", expect.objectContaining({ name: "Files", args: ["b"], isNew: true }));
});

it.each([
  ["Work", "https://b.example/mcp", "work-2"],
  ["GitHub", "https://b.example/mcp", "github-2"],
  ["仕事", "https://b.example/mcp", "remote"],
])("gives a remote server called %s an id of its own", async (name, url, id) => {
  const { api, config } = backend({ work: entry({ name: "Work", url: "https://a.example/mcp" }) });
  render(<RemoteServers config={config} enabled={[]} t={t} onChanged={() => {}} />);

  await press(t("addRemoteServer"));
  fill(t("serverName"), name);
  fill(t("serverAddress"), url);
  await press(t("addServer"));

  expect(api.save).toHaveBeenCalledWith(id, expect.objectContaining({ name, url, isNew: true }));
  expect(config.work.url).toBe("https://a.example/mcp");
});

it("adds no second copy of a registry server, and keeps the settings and keys of the one that is there", async () => {
  const mine = entry({ name: "Weather", package: "weather-mcp", env: { KEY: "secret" } });
  const found = { id: "weather", name: "Weather", description: "Found again", source: "registry", package: "weather-mcp" };
  const { api, config } = backend({ weather: mine }, { search: async () => ({ success: true, entries: [found] }) });
  await act(async () => void render(<McpPanel t={t} />));

  fireEvent.change(screen.getByLabelText(t("mcpSearch")), { target: { value: "weather" } });
  await press(t("addFromRegistry"));
  await press(t("addServer"));

  expect(api.save).toHaveBeenCalledTimes(1);
  expect(config).toEqual({ weather: expect.objectContaining({ ...mine, enabled: true }) });
  expect(screen.queryByRole("dialog")).toBeNull();
});

it("imports a recipe's servers without touching the ones that are there", async () => {
  const github = entry({ env: { TOKEN: "secret" } });
  const docs = entry({ name: "Docs", command: "npx", args: ["mine"] });
  const { config } = backend({ github, docs });
  const recipe = {
    version: 1, name: "Notes", prompt: "Go.",
    mcpServers: { github: { package: "@acme/github", env: ["TOKEN"] }, docs: { command: "npx", args: ["other"] } },
  } as unknown as Recipe;
  const onImported = vi.fn();
  render(<RecipeImportDialog recipe={recipe} onImported={onImported} onClose={() => {}} t={t} />);

  for (const box of screen.getAllByRole("checkbox")) fireEvent.click(box);
  await press(t("recipeImportConfirm"));

  expect(config.github).toBe(github);
  expect(config.docs).toBe(docs);
  expect(config["docs-2"]).toMatchObject({ command: "npx", args: ["other"] });
  expect(onImported).toHaveBeenCalled();
});

it("adds a recipe's server once, also when it got a numbered id the first time", async () => {
  const other = (args: string[]) => entry({ command: "npx", args });
  const { api } = backend({ docs: other(["mine"]), "docs-three": other(["new"]) });
  const wanted = entry({ command: "npx", args: ["theirs"] });
  for (let time = 0; time < 2; time += 1) await addServer(api as never, "docs", wanted, { once: true });
  expect(api.save.mock.calls.map(([id]) => id)).toEqual(["docs-2"]);

  // docs-2 was deleted since, and docs-three has no number.
  const gap = backend({ docs: other(["mine"]), "docs-3": wanted, "docs-three": other(["new"]) });
  await addServer(gap.api as never, "docs", wanted, { once: true });
  expect(gap.api.save).not.toHaveBeenCalled();
  await addServer(gap.api as never, "docs", other(["new"]), { once: true });
  expect(gap.api.save).toHaveBeenCalledWith("docs-2", expect.objectContaining({ args: ["new"] }));
});

it("adds nothing while the saved servers cannot be read", async () => {
  const error = "Draggy could not read the MCP settings. Try again.";
  const { api } = backend({}, { config: async () => ({ success: false, config: {}, error }) });
  render(<RemoteServers config={{}} enabled={[]} t={t} onChanged={() => {}} />);

  await press(t("addRemoteServer"));
  fill(t("serverAddress"), "https://b.example/mcp");
  await press(t("addServer"));

  expect(api.save).not.toHaveBeenCalled();
  expect(screen.getByRole("alert").textContent).toBe(error);
});
