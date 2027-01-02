// @vitest-environment jsdom
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { HookEntry } from "../agent/hooks";
import App from "../App";
import { defaultSettings } from "../app/settings";
import { CommandTrustDialog } from "../chat/CommandTrustDialog";
import { clearCustomCommands, loadCustomCommands } from "../chat/customCommandStore";
import { ResearchResumeBanner } from "../chat/ResearchResumeBanner";
import RemoteServers from "../extensions/RemoteServers";
import FileTree from "../files/FileTree";
import type { RunSummary } from "../research/library";
import type { Routine } from "../routines/store";
import { ServiceKeyRow } from "../settings/GeneralPages";
import HooksPage from "../settings/HooksPage";
import ProvidersPage from "../settings/ProvidersPage";
import RemoteAccessPage from "../settings/RemoteAccessPage";
import { ResearchPage } from "../settings/ResearchPage";
import RoutinesPage from "../settings/RoutinesPage";
import { SavedPromptsGroup } from "../settings/SavedPromptsGroup";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** What can't be brought back asks first: the click alone and Cancel both leave everything as it was. */

const t = (key: string) => translations.en[key];
const later = async <T,>(value: T) => value;

const bridge = (api: unknown) => {
  (window as unknown as { draggy: unknown }).draggy = api;
};

beforeEach(() => {
  localStorage.clear();
  window.confirm = vi.fn(() => true);
});
afterEach(() => {
  cleanup();
  expect(window.confirm).not.toHaveBeenCalled();
  delete (window as unknown as { draggy?: unknown }).draggy;
  vi.restoreAllMocks();
});

const dialog = () => screen.getByRole("dialog");
const answer = (label: string) => fireEvent.click(within(dialog()).getAllByRole("button", { name: label }).at(-1)!);

/** Runs `press` twice: Cancel must leave `gone` uncalled, and the second time `confirm` calls it once. */
async function asksFirst(press: () => void | Promise<void>, title: string, confirm: string, gone: ReturnType<typeof vi.fn>) {
  await press();
  expect(within(dialog()).getByText(title)).toBeTruthy();
  expect(gone).not.toHaveBeenCalled();
  answer(t("cancel"));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(gone).not.toHaveBeenCalled();
  await press();
  answer(confirm);
  await waitFor(() => expect(gone).toHaveBeenCalledTimes(1));
  expect(screen.queryByRole("dialog")).toBeNull();
}

/** Picks an action from the menu at the end of a row in one of the lists in Settings. */
const pick = (row: string, action: string) => () => {
  fireEvent.click(screen.getByRole("button", { name: `${t("more")}: ${row}` }));
  fireEvent.click(screen.getByRole("menuitem", { name: action }));
};
const click = (name: string) => async () => void fireEvent.click(await screen.findByRole("button", { name }));

const remoteStatus = {
  relay: "", defaultRelay: "", enabled: true, running: true, connected: true, error: "", pairing: null,
  devices: [{ id: "d1", name: "Pixel $& 9", online: false, addedAt: 0, lastSeenAt: 0 }],
};
function remotePage() {
  const api = {
    status: () => later(remoteStatus), onStatus: () => () => {},
    revoke: vi.fn(() => later(remoteStatus)), revokeAll: vi.fn(() => later(remoteStatus)),
  };
  bridge({ remote: api });
  render(<RemoteAccessPage t={t} />);
  return api;
}

it("asks before a paired device loses its access", async () => {
  const api = remotePage();
  await asksFirst(click(t("remoteRevoke")), "Revoke Pixel $& 9?", t("remoteRevoke"), api.revoke);
  expect(api.revoke).toHaveBeenCalledWith("d1");
});

it("asks before every paired device loses its access", async () => {
  const api = remotePage();
  await asksFirst(click(t("remoteRevokeAll")), t("remoteRevokeAllTitle"), t("remoteRevokeAll"), api.revokeAll);
});

it("asks before a remote server is deleted", async () => {
  const forget = vi.fn(() => later({ success: true }));
  bridge({ mcp: { forget } });
  render(<RemoteServers config={{ notes: { name: "Notes", url: "https://notes.example" } as never}} enabled={[]} t={t} onChanged={vi.fn()} />);
  const press = async () => {
    await click(t("extensionActions").replace("{name}", "Notes"))();
    fireEvent.click(screen.getByRole("menuitem", { name: t("delete") }));
  };
  await asksFirst(press, t("deleteServerTitle").replace("{name}", "Notes"), t("delete"), forget);
  expect(forget).toHaveBeenCalledWith("notes", false);
});

const provider = (over: object) => ({
  id: "openai", type: "openai", label: "OpenAI", name: "OpenAI", kind: "cloud", protocol: "openai", baseUrl: "https://api.example.com/v1", enabled: true,
  pinnedModels: [], promptProfile: "auto", modelOverrides: {}, hasKey: true, keyHint: "1234", needsKey: true, newModels: [], ...over,
});
function providersPage(over: object) {
  const api = {
    catalog: () => later([{ id: "openai", name: "OpenAI", kind: "cloud", protocol: "openai", keyUrl: null, needsKey: true, available: true, baseUrl: null, editableBaseUrl: false }]),
    list: () => later([provider(over)]), scan: () => later({ success: true, servers: [], checked: 0 }), onScanProgress: () => () => {},
    models: () => later({ success: true, models: [] }), test: () => later({ success: true, count: 0 }),
    setKey: vi.fn(() => later({ success: true, instance: provider({ hasKey: false }) })),
    removeKey: vi.fn(() => later({ success: true, instance: provider({ keys: [] }) })),
  };
  bridge({ providers: api });
  render(<ProvidersPage engineModels={[]} t={t} />);
  return api;
}

it("asks before one of several stored keys is deleted", async () => {
  const api = providersPage({ keys: [{ id: "k1", label: "Work", hint: "1234", active: true }] });
  await click("OpenAI")();
  await asksFirst(click(t("removeKeyNamed").replace("{name}", "Work")), "Remove Work?", t("remove"), api.removeKey);
  expect(api.removeKey).toHaveBeenCalledWith("openai", "k1");
});

it("asks before a provider's only key is deleted", async () => {
  const api = providersPage({});
  await click("OpenAI")();
  // The key's own button comes before the one that removes the whole provider.
  const press = async () => void fireEvent.click((await screen.findAllByRole("button", { name: t("remove") }))[0]);
  await asksFirst(press, `Remove ${t("apiKeyLabel")} (OpenAI)?`, t("remove"), api.setKey);
  expect(api.setKey).toHaveBeenCalledWith("openai", "");
});

it("asks before a service's key is deleted", async () => {
  const setServiceKey = vi.fn(() => later({ hasKey: false, keystore: true }));
  bridge({ serviceKeyStatus: () => later({ hasKey: true, keystore: true }), setServiceKey });
  render(<ServiceKeyRow id="github" label="GitHub token" t={t} />);
  await asksFirst(click(t("remove")), "Remove GitHub token?", t("remove"), setServiceKey);
});

const routine = (id: string, name: string) =>
  ({
    id, name, prompt: "Summarize", schedule: "0 9 * * *", cron: "0 9 * * *", workspaceId: "default", permissionMode: "ask",
    enabled: true, createdAt: 0, lastRunAt: null, lastStatus: null, lastChatId: null,
  }) satisfies Routine;

it("asks before a routine is deleted, and keeps what changed while it asked", async () => {
  const onUpdate = vi.fn();
  const page = (routines: Routine[]) => (
    <RoutinesPage settings={{ ...defaultSettings, routines }} onUpdate={onUpdate} workspaces={[]} model="" onRunNow={vi.fn()} onOpenChat={vi.fn()} t={t} />
  );
  const { rerender } = render(page([routine("r1", "Digest")]));
  await asksFirst(pick("Digest", t("routineDelete")), t("deleteServerTitle").replace("{name}", "Digest"), t("routineDelete"), onUpdate);
  expect(onUpdate).toHaveBeenLastCalledWith({ routines: [] });

  pick("Digest", t("routineDelete"))();
  const added = routine("r2", "Backup");
  rerender(page([routine("r1", "Digest"), added]));
  answer(t("routineDelete"));
  expect(onUpdate).toHaveBeenLastCalledWith({ routines: [added] });
});

it("asks before a hook is deleted", async () => {
  const hook = { event: "Stop", matcher: "", command: "npm test", timeout: 60, enabled: true } as HookEntry;
  const kept = { ...hook, command: "npm run lint" };
  const onUpdate = vi.fn();
  render(<HooksPage settings={{ ...defaultSettings, hooks: [hook, kept] }} onUpdate={onUpdate} projects={[]} t={t} />);
  await asksFirst(pick("npm test", t("hooksDelete")), t("hooksDeleteTitle"), t("hooksDelete"), onUpdate);
  expect(onUpdate).toHaveBeenCalledWith({ hooks: [kept] });
});

const run: RunSummary = {
  id: "run-1", workspaceId: null, chatId: "c1", question: "Which battery lasts longest?", depth: "standard",
  status: "gathering", startedAt: 0, endedAt: null, sourceCount: 0, noteCount: 0,
};

it("asks before the chat gives up an interrupted research run", async () => {
  const discard = vi.fn();
  render(<ResearchResumeBanner run={run} onResume={vi.fn()} onDiscard={discard} t={t} />);
  await asksFirst(click(t("researchDiscard")), t("researchDiscardTitle"), t("researchDiscard"), discard);
});

it("asks before Settings gives up an interrupted research run", async () => {
  const cancel = vi.fn(() => later({ success: true }));
  bridge({ research: { list: () => later({ runs: [] }), resumable: () => later({ runs: [run] }), onRunUpdated: () => () => {}, session: { cancel } } });
  render(<ResearchPage sessions={[]} onFollowUp={vi.fn()} onResume={vi.fn()} t={t} />);
  await asksFirst(click(t("researchDiscard")), t("researchDiscardTitle"), t("researchDiscard"), cancel);
  expect(cancel).toHaveBeenCalledWith("run-1");
});

function treeWith(entries: { name: string; path: string; isDirectory: boolean }[]) {
  const api = {
    list: vi.fn(async (_id: string, folder: string) => ({ success: true, entries: folder === "/work" ? entries : [] })),
    remove: vi.fn(() => later({ success: true })), watch: () => later({ success: true }), unwatch: () => later({ success: true }), onChanged: () => () => {},
  };
  bridge({ files: api });
  render(<FileTree workspaceId="p1" root="/work" selected={null} onSelect={vi.fn()} t={t} act={async (_failure, _path, change) => (await change()).success} />);
  return api;
}

it("asks in the app's own dialog before a file is deleted", async () => {
  const api = treeWith([{ name: "notes.md", path: "/work/notes.md", isDirectory: false }]);
  const press = async () => {
    fireEvent.contextMenu(await screen.findByRole("button", { name: /notes\.md/ }));
    fireEvent.click(screen.getByRole("menuitem", { name: t("delete") }));
  };
  await asksFirst(press, t("deleteFileTitle").replace("{name}", "notes.md"), t("delete"), api.remove);
  expect(api.remove).toHaveBeenCalledWith("p1", "/work/notes.md");
});

const agentFile = { name: "review.md", path: ".draggy/agents/review.md", isDirectory: false };

it("asks in the app's own dialog whether a folder's agents may run, once while the question is open", async () => {
  const read = vi.fn(() => later({ success: true, text: "---\ndescription: Reviews\n---\nCheck." }));
  bridge({ files: { list: () => later({ success: true, entries: [agentFile] }), read } });
  render(<CommandTrustDialog t={t} />);
  let loads: Promise<unknown> = Promise.resolve();
  await act(async () => {
    loads = Promise.all([loadCustomCommands("w1", "/work/one"), loadCustomCommands("w1", "/work/one")]);
  });
  await act(async () => void (loads = Promise.all([loads, loadCustomCommands("w1", "/work/one")])));
  expect(within(dialog()).getByText("/work/one")).toBeTruthy();
  expect(read).not.toHaveBeenCalled();
  await act(async () => answer(t("commandTrustYes")));
  await act(async () => void (await loads));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(read).toHaveBeenCalled();
  expect(localStorage.getItem("commandTrust:w1")).toBe("yes");
});

const ask = async (workspaceId: string, folder: string) => {
  let load: Promise<unknown> = Promise.resolve();
  await act(async () => void (load = loadCustomCommands(workspaceId, folder)));
  return () => act(async () => void (await load));
};

it.each([
  ["Escape", () => fireEvent.keyDown(document.activeElement!, { key: "Escape" })],
  ["the X", () => fireEvent.click(within(dialog()).getByRole("button", { name: t("closeDialog") }))],
  ["a click beside it", () => fireEvent.click(dialog().previousElementSibling!)],
])("takes %s as not now: untrusted, and asked again only when the folder is opened again", async (way, close) => {
  const read = vi.fn(() => later({ success: true, text: "Check." }));
  bridge({ files: { list: () => later({ success: true, entries: [agentFile] }), read } });
  render(<CommandTrustDialog t={t} />);
  const loaded = await ask(way, "/work/two");
  await act(async () => void close());
  await loaded();
  expect(localStorage.getItem(`commandTrust:${way}`)).toBeNull();

  // The window getting the focus back only reads the folder again.
  await (await ask(way, "/work/two"))();
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(read).not.toHaveBeenCalled();

  act(clearCustomCommands);
  const again = await ask(way, "/work/two");
  expect(within(dialog()).getByText("/work/two")).toBeTruthy();
  vi.spyOn(performance, "now").mockReturnValue(performance.now() + 1000);
  await act(async () => answer(t("commandTrustNo")));
  await again();
  expect(localStorage.getItem(`commandTrust:${way}`)).toBe("no");
  expect(read).not.toHaveBeenCalled();
});

it("never lets the answer for one folder answer for the next", async () => {
  bridge({ files: { list: () => later({ success: true, entries: [agentFile] }), read: () => later({ success: true, text: "Check." }) } });
  render(<CommandTrustDialog t={t} />);
  const clock = vi.spyOn(performance, "now").mockReturnValue(10_000);
  await ask("w5", "/work/five");
  await ask("w6", "/work/six");
  const trust = within(dialog()).getByRole("button", { name: t("commandTrustYes") });
  trust.focus();
  await act(async () => void fireEvent.click(trust));
  expect(within(dialog()).getByText("/work/six")).toBeTruthy();
  expect(document.activeElement?.textContent).not.toBe(t("commandTrustYes"));

  // The second click of a double-click lands on the same place.
  clock.mockReturnValue(10_200);
  await act(async () => answer(t("commandTrustYes")));
  expect(within(dialog()).getByText("/work/six")).toBeTruthy();
  expect(localStorage.getItem("commandTrust:w6")).toBeNull();

  clock.mockReturnValue(11_000);
  await act(async () => answer(t("commandTrustYes")));
  expect(screen.queryByRole("dialog")).toBeNull();
  expect(localStorage.getItem("commandTrust:w6")).toBe("yes");
});

it("shows that question in the running app", async () => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  installFakeDraggyApi();
  render(<App />);
  await screen.findByRole("radio", { name: "Chat" });
  Object.assign(window.draggy!, { files: { ...window.draggy!.files, list: () => later({ success: true, entries: [agentFile] }) } });
  act(() => void loadCustomCommands("w3", "/work/three"));
  expect(await screen.findByRole("dialog", { name: t("commandTrustTitle") })).toBeTruthy();
  cleanup();
  clearFakeDraggyApi();
});

it("a saved prompt", async () => {
  const onChange = vi.fn();
  render(<SavedPromptsGroup prompts={[{ name: "letter", body: "Write it." }, { name: "plain", body: "Say it." }]} onChange={onChange} t={t} />);
  await asksFirst(pick("/letter", t("remove")), "Delete /letter?", t("remove"), onChange);
  expect(onChange).toHaveBeenCalledWith([{ name: "plain", body: "Say it." }]);
});
