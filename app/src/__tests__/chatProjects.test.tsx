// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { runAgentTurn } from "../agent/agentLoop";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

vi.mock("../agent/agentLoop", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../agent/agentLoop")>()),
  runAgentTurn: vi.fn(() => new Promise(() => {})),
}));

/** Projects in Chat, walked through in the whole window. */

const VIEW_KEY = "draggy_session_view_chat";
const hour = 60 * 60 * 1000;
const words = translations.en;

const row = (id: string, name: string, extra: Record<string, unknown> = {}) => ({
  id, name, kind: "chat", rootPath: null, permissionMode: "turbo", settings: {}, grants: [], createdAt: 1, updatedAt: 1, ...extra,
});
const chat = (id: string, title: string, workspaceId: string, hoursAgo: number) => ({
  id, title, workspaceId, updatedAt: Date.now() - hoursAgo * hour, isGenerating: false,
  messages: [{ id: `${id}-1`, role: "user", content: `Question in ${title}` }],
});

const everyday = row("default", "");
const thesis = row("thesis", "Thesis");
const code = row("code", "draggy", { kind: "project", rootPath: "/work/draggy", permissionMode: "smart" });
const chats = () => [
  chat("dinner", "Dinner for six", "default", 1),
  chat("outline", "Outline of chapter two", "thesis", 2),
  chat("sources", "Sources on city trees", "thesis", 3),
  chat("fix", "Fix the parser", "code", 4),
];

let api: FakeApi;
let stored: ReturnType<typeof chats>;
let deleted: string[];
/** Where each saved chat was put, and the projects removed, in their order. */
let calls: string[];

beforeEach(() => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  api = installFakeDraggyApi();
  api.workspaces = [everyday, thesis, code];
  stored = chats();
  deleted = [];
  calls = [];
  const db = window.draggy!.db as unknown as Record<string, unknown>;
  db.loadChats = async () => ({ success: true, chats: stored });
  db.saveMessages = async ({ chat: one }: { chat: { id: string; workspaceId: string } }) => {
    calls.push(`${one.id} in ${one.workspaceId}`);
    return { success: true };
  };
  db.deleteChats = async (ids: string[]) => {
    deleted.push(...ids);
    return { success: true };
  };
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
  vi.mocked(runAgentTurn).mockReset().mockImplementation(() => new Promise(() => {}));
});

const sidebar = () => document.querySelector<HTMLElement>("[data-region='sidebar']")!;
const page = () => document.querySelector<HTMLElement>("[data-project-home]");
const listed = () => [...sidebar().querySelectorAll("[data-session-row]")].map((node) => node.textContent);
const press = async (element: HTMLElement) => act(async () => void fireEvent.click(element));

async function openApp() {
  render(<App />);
  await within(sidebar()).findByText("Dinner for six", undefined, FIRST_LOAD);
}

async function openThesis() {
  await openApp();
  await press(within(sidebar()).getByRole("button", { name: "Thesis" }));
}

async function send(text: string) {
  const box = document.querySelector<HTMLTextAreaElement>("form textarea")!;
  fireEvent.change(box, { target: { value: text } });
  await act(async () => void fireEvent.keyDown(box, { key: "Enter" }));
}

describe("a project in Chat", () => {
  it("needs nothing but a name, and opens on its page", async () => {
    const pickFolder = vi.spyOn(window.draggy!.workspaces!, "pickFolder");
    await openApp();
    await press(within(sidebar()).getByRole("button", { name: words.newProject }));
    const name = screen.getByRole("textbox", { name: words.projectName });
    expect(document.activeElement).toBe(name);
    expect(screen.getByRole("button", { name: words.save }).hasAttribute("disabled")).toBe(true);
    fireEvent.change(name, { target: { value: "  Our move " } });
    await act(async () => void fireEvent.keyDown(name, { key: "Enter" }));

    expect(api.savedWorkspaces).toHaveLength(1);
    expect(api.savedWorkspaces[0]).toMatchObject({ name: "Our move", kind: "chat", rootPath: null, permissionMode: "turbo" });
    expect(pickFolder).not.toHaveBeenCalled();
    expect(within(page()!).getByRole("heading", { level: 1, name: "Our move" })).toBeTruthy();
    expect(within(sidebar()).getByRole("button", { name: "Our move" }).getAttribute("aria-current")).toBe("page");
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector("form textarea")));
  });

  it("says so when it could not be made, and stays where it was", async () => {
    window.draggy!.workspaces!.save = async () => ({ success: false, error: "disk full" });
    await openApp();
    await press(within(sidebar()).getByRole("button", { name: words.newProject }));
    const name = screen.getByRole("textbox", { name: words.projectName });
    fireEvent.change(name, { target: { value: "Taxes" } });
    await act(async () => void fireEvent.keyDown(name, { key: "Enter" }));
    expect(await screen.findByText(/could not be created.*disk full/i)).toBeTruthy();
    expect(page()).toBeNull();
  });

  it("shows its own chats on its page, and opens one from there", async () => {
    await openThesis();
    const rows = within(within(page()!).getByRole("region", { name: words.defaultWorkspace })).getAllByRole("button");
    expect(rows.map((button) => button.firstChild?.textContent)).toEqual(["Outline of chapter two", "Sources on city trees"]);
    await press(rows[1]);
    expect(page()).toBeNull();
    expect(await screen.findByText("Question in Sources on city trees")).toBeTruthy();
  });

  it("keeps a chat started on its page", async () => {
    await openThesis();
    await send("Which trees cope with heat?");
    await waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    expect(vi.mocked(runAgentTurn).mock.calls[0][0]).toMatchObject({ workspaceId: "thesis" });
    expect(listed().slice(0, 3)).toEqual(["Which trees cope with heat?", "Outline of chapter two", "Sources on city trees"]);
  });

  it("hands the cursor on to the chat its first message starts", async () => {
    await openThesis();
    document.querySelector<HTMLTextAreaElement>("form textarea")!.focus();
    await send("Which trees cool best?");
    expect(page()).toBeNull();
    await waitFor(() => expect(document.activeElement).toBe(document.querySelector("form textarea")));
  });

  it("holds no temporary chat, which starts in Chat instead", async () => {
    await openThesis();
    expect(screen.queryByRole("button", { name: words.temporaryChat })).toBeNull();
    await press(within(sidebar()).getByRole("button", { name: new RegExp(`^${words.newDiscussion}`) }));
    await press(screen.getByRole("button", { name: words.temporaryChat }));
    await send("A secret");
    await waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    expect(vi.mocked(runAgentTurn).mock.calls[0][0].workspaceId).toBe("default");
    // The chats that were open are saved a moment later with the model they used, so only a new one counts.
    expect(calls.filter((call) => !stored.some((one) => call.startsWith(`${one.id} `)))).toEqual([]);
  });

  it("isn't where New chat starts one", async () => {
    await openThesis();
    await press(within(sidebar()).getAllByRole("button", { name: /^New chat/ })[0]);
    expect(page()).toBeNull();
    await send("What rhymes with orange?");
    await waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    expect(vi.mocked(runAgentTurn).mock.calls[0][0]).toMatchObject({ workspaceId: "default" });
  });

  it("sends its instructions beside the user's own, as they are when each message goes out", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", customInstructions: ["Be brief."] }));
    vi.mocked(runAgentTurn).mockResolvedValue({ steps: [], textContent: "Noted.", content: "Noted." } as unknown as Awaited<ReturnType<typeof runAgentTurn>>);
    const write = async (button: string, text: string) => {
      await press(within(page()!).getByRole("button", { name: button }));
      fireEvent.change(screen.getByRole("textbox", { name: words.projectInstructions }), { target: { value: text } });
      await press(screen.getByRole("button", { name: words.save }));
    };
    const settingsOfTurn = (turn: number) => vi.mocked(runAgentTurn).mock.calls[turn][0].settings;

    await openThesis();
    await write(words.addInstruction, "Cite in APA style.\n");
    expect(api.savedWorkspaces.at(-1)).toMatchObject({ id: "thesis", name: "Thesis", settings: { instructions: "Cite in APA style." } });
    expect(within(page()!).getByText("Cite in APA style.")).toBeTruthy();
    await send("Hello");
    await waitFor(() => expect(runAgentTurn).toHaveBeenCalledTimes(1));
    expect(settingsOfTurn(0)).toMatchObject({ customInstructions: ["Be brief."], projectInstructions: "Cite in APA style." });

    await press(within(sidebar()).getByRole("button", { name: "Thesis" }));
    await write(`${words.edit} ${words.projectInstructions}`, "Cite in MLA style.");
    await press(within(page()!).getByRole("button", { name: /Outline of chapter two/ }));
    await send("And now?");
    await waitFor(() => expect(runAgentTurn).toHaveBeenCalledTimes(2));
    expect(settingsOfTurn(1).projectInstructions).toBe("Cite in MLA style.");

    await press(screen.getByRole("button", { name: /^New chat/ }));
    await send("Something else");
    await waitFor(() => expect(runAgentTurn).toHaveBeenCalledTimes(3));
    expect(settingsOfTurn(2).projectInstructions).toBeUndefined();
  });

  it("takes another name from its menu", async () => {
    await openApp();
    fireEvent.contextMenu(within(sidebar()).getByRole("button", { name: "Thesis" }));
    await press(screen.getByRole("menuitem", { name: words.rename }));
    const name = screen.getByRole("textbox", { name: words.projectName });
    expect((name as HTMLInputElement).value).toBe("Thesis");
    fireEvent.change(name, { target: { value: "Master's thesis" } });
    await press(screen.getByRole("button", { name: words.save }));
    expect(api.savedWorkspaces.at(-1)).toMatchObject({ id: "thesis", name: "Master's thesis" });
    expect(within(sidebar()).getByRole("button", { name: "Master's thesis" })).toBeTruthy();
  });
});

describe("projects in Chat's sidebar", () => {
  it("lists a project's chats under it and nowhere else, and folds them", async () => {
    await openApp();
    expect(listed()).toEqual(["Dinner for six"]);
    const caret = within(sidebar()).getByRole("button", { name: "Chats in Thesis" });
    expect(caret.getAttribute("aria-expanded")).toBe("false");
    await press(caret);
    expect(caret.getAttribute("aria-expanded")).toBe("true");
    expect(listed()).toEqual(["Outline of chapter two", "Sources on city trees", "Dinner for six"]);
    await press(caret);
    expect(listed()).toEqual(["Dinner for six"]);
  });

  it("walks from a project's chats to the others with the arrow keys", async () => {
    await openApp();
    await press(within(sidebar()).getByRole("button", { name: "Chats in Thesis" }));
    const button = (title: string) => within(sidebar()).getByText(title).closest("button")!;
    button("Sources on city trees").focus();
    fireEvent.keyDown(document.activeElement!, { key: "ArrowDown" });
    expect(document.activeElement).toBe(button("Dinner for six"));
  });

  it("tells on a folded project that one of its chats has news", async () => {
    stored = stored.map((one) => (one.id === "sources" ? { ...one, unread: true } : one));
    await openApp();
    const project = within(sidebar()).getByText("Thesis").closest("button")!;
    expect(within(project).getByRole("img", { name: words.unread })).toBeTruthy();
  });

  it("keeps to a filter, which shows the chats that match also in a folded project", async () => {
    localStorage.setItem(VIEW_KEY, JSON.stringify({ tags: { outline: ["draft"] } }));
    api.workspaces = [everyday, thesis, row("garden", "Garden"), code];
    await openApp();
    expect(listed()).toEqual(["Dinner for six"]);
    fireEvent.click(within(sidebar()).getByRole("button", { name: words.filterSessions }));
    fireEvent.click(await screen.findByRole("menuitemradio", { name: "draft" }));
    expect(listed()).toEqual(["Outline of chapter two"]);
    expect(within(sidebar()).queryByRole("button", { name: "Garden" })).toBeNull();
    const caret = within(sidebar()).getByRole("button", { name: "Chats in Thesis" });
    await press(caret);
    expect([caret.getAttribute("aria-expanded"), ...listed()]).toEqual(["false"]);
    await press(caret);
    expect(listed()).toEqual(["Outline of chapter two"]);
    // What deleting the project would take along is still all of it.
    fireEvent.contextMenu(within(sidebar()).getByText("Thesis"));
    await press(screen.getByRole("menuitem", { name: words.deleteProject }));
    expect(screen.getByRole("dialog").textContent).toContain("2 chats");
  });

  it("finds a project's chats in the search by the project's name", async () => {
    await openApp();
    await act(async () => void fireEvent.keyDown(document.body, { key: "k", ctrlKey: true }));
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "thesis" } });
    const found = () => screen.getAllByRole("option").map((option) => option.textContent);
    expect(found()).toEqual(["Thesis", "Outline of chapter twoThesis", "Sources on city treesThesis"]);
    await press(screen.getAllByRole("option")[2]);
    expect(await screen.findByText("Question in Sources on city trees")).toBeTruthy();
  });

  it("makes a project from the search, also while the sidebar is closed", async () => {
    await openApp();
    await act(async () => void fireEvent.keyDown(document.body, { key: "b", ctrlKey: true }));
    expect(sidebar().hasAttribute("inert")).toBe(true);
    await act(async () => void fireEvent.keyDown(document.body, { key: "k", ctrlKey: true }));
    fireEvent.change(screen.getByRole("combobox"), { target: { value: words.newProject } });
    await press(screen.getAllByRole("option")[0]);
    const name = screen.getByRole("textbox", { name: words.projectName });
    expect(name.closest("[inert]")).toBeNull();
    fireEvent.change(name, { target: { value: "Our move" } });
    await act(async () => void fireEvent.keyDown(name, { key: "Enter" }));
    expect(within(page()!).getByRole("heading", { level: 1, name: "Our move" })).toBeTruthy();
  });

  it("leaves Code as it was", async () => {
    await openApp();
    await press(screen.getByRole("radio", { name: "Code" }));
    expect(within(sidebar()).queryByText("Thesis")).toBeNull();
    expect(listed()).toEqual(["Fix the parser"]);
  });
});

describe("moving a chat", () => {
  const menuOf = (title: string) => fireEvent.contextMenu(within(sidebar()).getByText(title));
  const choose = (label: string) => press(screen.getByRole("menuitem", { name: label }));
  const unfoldThesis = () => press(within(sidebar()).getByRole("button", { name: "Chats in Thesis" }));

  it("goes into a project from its menu and out again, to where it was", async () => {
    stored = [...stored, chat("birthday", "Birthday ideas", "default", 5)];
    localStorage.setItem(VIEW_KEY, JSON.stringify({ groups: [{ id: "g1", name: "Family" }], assignments: { birthday: "g1" }, groupBy: "custom" }));
    const view = localStorage.getItem(VIEW_KEY);
    await openApp();
    const before = listed();
    menuOf("Birthday ideas");
    expect(screen.queryByRole("menuitem", { name: words.removeFromProject })).toBeNull();
    await choose(`${words.moveToProject}…`);
    await press(within(screen.getByRole("dialog", { name: words.moveToProject })).getByRole("button", { name: "Thesis" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(listed()).toEqual(["Outline of chapter two", "Sources on city trees", "Birthday ideas", "Dinner for six"]);
    await waitFor(() => expect(calls).toContain("birthday in thesis"));

    menuOf("Birthday ideas");
    await choose(words.removeFromProject);
    await unfoldThesis();
    expect(listed()).toEqual(before);
    await waitFor(() => expect(calls).toContain("birthday in default"));
    expect(localStorage.getItem(VIEW_KEY)).toBe(view);
  });

  it("goes into a project made for it", async () => {
    await openApp();
    menuOf("Dinner for six");
    await choose(`${words.moveToProject}…`);
    await press(within(screen.getByRole("dialog")).getByRole("button", { name: words.newProject }));
    fireEvent.change(screen.getByRole("textbox", { name: words.projectName }), { target: { value: "Wedding" } });
    await press(screen.getByRole("button", { name: words.save }));
    const made = api.savedWorkspaces[0] as { id: string };
    await waitFor(() => expect(calls).toEqual([`dinner in ${made.id}`]));
    expect(within(sidebar()).getByRole("button", { name: "Chats in Wedding" })).toBeTruthy();
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("stays on screen, and goes on under the project's instructions", async () => {
    api.workspaces = [everyday, row("thesis", "Thesis", { settings: { instructions: "Cite in APA style." } }), code];
    await openApp();
    await press(within(sidebar()).getByText("Dinner for six"));
    expect(await screen.findByText("Question in Dinner for six")).toBeTruthy();
    menuOf("Dinner for six");
    await choose(`${words.moveToProject}…`);
    await press(within(screen.getByRole("dialog")).getByRole("button", { name: "Thesis" }));
    expect(screen.getByText("Question in Dinner for six")).toBeTruthy();
    expect(page()).toBeNull();
    await send("And dessert?");
    await waitFor(() => expect(runAgentTurn).toHaveBeenCalled());
    expect(vi.mocked(runAgentTurn).mock.calls[0][0]).toMatchObject({ workspaceId: "thesis", settings: { projectInstructions: "Cite in APA style." } });
  });

  it("can be dragged onto a project and back to the list", async () => {
    await openApp();
    const dataTransfer = { setData: () => {}, effectAllowed: "", dropEffect: "" };
    const drag = async (title: string, target: HTMLElement) => {
      const from = within(sidebar()).getByText(title);
      await act(async () => void fireEvent.dragStart(from, { dataTransfer }));
      const taken = !fireEvent.dragOver(target, { dataTransfer });
      await act(async () => void fireEvent.drop(target, { dataTransfer }));
      fireEvent.dragEnd(from, { dataTransfer });
      return taken;
    };
    expect(await drag("Dinner for six", within(sidebar()).getByText("Thesis"))).toBe(true);
    expect(listed()).toEqual(["Dinner for six", "Outline of chapter two", "Sources on city trees"]);
    await waitFor(() => expect(calls).toEqual(["dinner in thesis"]));
    expect(await drag("Dinner for six", within(sidebar()).getByText("Thesis"))).toBe(false);

    expect(await drag("Sources on city trees", within(sidebar()).getByRole("button", { name: words.viewOptions }))).toBe(true);
    expect(listed()).toEqual(["Dinner for six", "Outline of chapter two", "Sources on city trees"]);
    await waitFor(() => expect(calls).toEqual(["dinner in thesis", "sources in default"]));
  });

  it("leaves the chat on screen alone when a newer one comes out of a project", async () => {
    stored = [...stored.slice(1), chat("dinner", "Dinner for six", "default", 5)];
    await openApp();
    expect(await screen.findByText("Question in Dinner for six")).toBeTruthy();
    await unfoldThesis();
    menuOf("Outline of chapter two");
    await choose(words.removeFromProject);
    expect(listed()).toEqual(["Sources on city trees", "Outline of chapter two", "Dinner for six"]);
    expect(screen.getByText("Question in Dinner for six")).toBeTruthy();
  });

  it("isn't offered in Code", async () => {
    await openApp();
    await press(screen.getByRole("radio", { name: "Code" }));
    menuOf("Fix the parser");
    expect(screen.queryByRole("menuitem", { name: `${words.moveToProject}…` })).toBeNull();
    expect(sidebar().querySelector("[draggable='true']")).toBeNull();
  });
});

describe("deleting a project", () => {
  beforeEach(() => {
    window.draggy!.workspaces!.remove = async (id: string) => {
      calls.push(`remove ${id}`);
      return { success: true, deleted: 0 };
    };
  });

  const askToDelete = async () => {
    fireEvent.contextMenu(within(sidebar()).getByRole("button", { name: "Thesis" }));
    await press(screen.getByRole("menuitem", { name: words.deleteProject }));
    return within(screen.getByRole("dialog"));
  };
  const answer = (dialog: ReturnType<typeof within>, name: string) => press(dialog.getByText(name, { selector: "button" }));

  it("gives its chats back to Chat unless told otherwise, before it is gone", async () => {
    const routine = { id: "r1", name: "Reading list", prompt: "Go on", schedule: "every monday", cron: "0 9 * * 1", workspaceId: "thesis", permissionMode: "plan", enabled: false, createdAt: 1, lastRunAt: null, lastStatus: null, lastChatId: null };
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", routines: [routine] }));
    await openThesis();
    const dialog = await askToDelete();
    expect(dialog.getByText("2 chats go back to Chat.")).toBeTruthy();
    expect(dialog.getAllByRole("radio").map((one) => one.getAttribute("aria-checked"))).toEqual(["true", "false"]);
    await answer(dialog, words.deleteProject);
    await waitFor(() => expect(within(sidebar()).queryByRole("button", { name: "Thesis" })).toBeNull());
    expect(listed()).toEqual(["Dinner for six", "Outline of chapter two", "Sources on city trees"]);
    expect(calls.filter((call) => /outline|sources|remove/.test(call))).toEqual(["outline in default", "sources in default", "remove thesis"]);
    expect(deleted).toEqual([]);
    expect(page()).toBeNull();
    await waitFor(() => expect(JSON.parse(localStorage.getItem(SETTINGS_KEY)!).routines[0].workspaceId).toBe("default"));
  });

  it("deletes the chats too when that is chosen, and only those", async () => {
    await openApp();
    const dialog = await askToDelete();
    await press(dialog.getByRole("radio", { name: new RegExp(words.deleteProjectChats) }));
    expect(dialog.queryByRole("button", { name: words.deleteProject })).toBeNull();
    await answer(dialog, words.deleteProjectAndChats);
    await waitFor(() => expect([...deleted].sort()).toEqual(["outline", "sources"]));
    expect(listed()).toEqual(["Dinner for six"]);
  });

  it("changes nothing when it is called off or fails", async () => {
    window.draggy!.workspaces!.remove = async () => ({ success: false, error: "disk full" });
    await openThesis();
    await answer(await askToDelete(), words.cancel);
    expect(calls).toEqual([]);
    const dialog = await askToDelete();
    await press(dialog.getByRole("radio", { name: new RegExp(words.deleteProjectChats) }));
    await answer(dialog, words.deleteProjectAndChats);
    expect(await screen.findByText(/disk full/)).toBeTruthy();
    expect(listed()).toEqual(["Outline of chapter two", "Sources on city trees", "Dinner for six"]);
    expect(deleted).toEqual([]);
    await waitFor(() => expect(calls.slice(-2).sort()).toEqual(["outline in thesis", "sources in thesis"]));
  });

  it("leaves the chat on screen alone when newer ones come back, and the focus in the sidebar", async () => {
    stored = [...stored.slice(1), chat("dinner", "Dinner for six", "default", 5)];
    await openApp();
    expect(await screen.findByText("Question in Dinner for six")).toBeTruthy();
    await answer(await askToDelete(), words.deleteProject);
    await waitFor(() => expect(within(sidebar()).queryByRole("button", { name: "Thesis" })).toBeNull());
    expect(listed()[0]).toBe("Outline of chapter two");
    expect(screen.getByText("Question in Dinner for six")).toBeTruthy();
    expect(sidebar().contains(document.activeElement)).toBe(true);
  });

  it("asks nothing about chats when there are none", async () => {
    stored = stored.filter((one) => one.workspaceId !== "thesis");
    await openApp();
    expect((await askToDelete()).queryByRole("radio")).toBeNull();
  });
});

describe("a project's files", () => {
  const listing = () => within(page()!).getByRole("region", { name: words.projectFiles });
  const kept = (name: string, extra = {}) => ({ name, whole: true, searchable: false, cut: false, ...extra });
  const dragged = (types: string[], files: File[] = []) => ({ dataTransfer: { types, files, setData: () => {}, dropEffect: "" } });
  let files: ReturnType<typeof kept>[];
  let added: string[][];
  let indexed: unknown[][];

  beforeEach(() => {
    files = [];
    added = [];
    indexed = [];
    window.draggy!.projectFiles = {
      list: async () => ({ success: true, files, folder: "/data/project-files/thesis" }),
      turn: async () => ({ success: true }),
      add: async (project, name, base64) => {
        if (name.endsWith(".zip")) return { success: false, refused: "type" };
        added.push([project, name, atob(base64)]);
        files = [...files, kept(name, name.startsWith("long") ? { whole: false } : {})];
        return { success: true, name };
      },
      remove: async (_, name) => {
        files = files.filter((file) => file.name !== name);
        return { success: true };
      },
    };
    window.draggy!.library.index = async (...args) => {
      indexed.push(args);
      files = files.map((file) => ({ ...file, searchable: true }));
      return { success: true };
    };
  });

  it("go to the project from anywhere on its page, also from over the message box", async () => {
    await openThesis();
    const box = document.querySelector("form textarea")!;
    fireEvent.dragOver(box, dragged(["Files"]));
    expect(screen.getByText(words.dropProjectFiles)).toBeTruthy();
    expect(screen.queryByText(words.dropFiles)).toBeNull();
    const dropped = [new File(["Due on 3 March"], "deadlines.md"), new File(["PK"], "photos.zip")];
    await act(async () => void fireEvent.drop(box, dragged(["Files"], dropped)));
    expect(await within(listing()).findByText("deadlines.md")).toBeTruthy();
    expect(added).toEqual([["thesis", "deadlines.md", "Due on 3 March"]]);
    expect(within(listing()).getByRole("alert").textContent).toBe(`photos.zip - ${words.unsupportedFile}`);
    expect(document.querySelector("form")!.textContent).not.toContain("deadlines.md");
    expect(indexed).toEqual([]);
  });

  it("come from the picker too, and a file that is too large or gone is named", async () => {
    const files = [
      { path: "/home/me/a.md", name: "a.md", size: 1 },
      { path: "/home/me/huge.pdf", name: "huge.pdf", size: 9e9 },
      { path: "/home/me/gone.md", name: "gone.md", size: 1 },
    ];
    const readPicked = vi.fn(async (path: string) => (path === "/home/me/a.md" ? { success: true, data: btoa("A") } : { success: false, error: "gone" }));
    window.draggy!.video = { pick: async () => ({ success: true, files }), readPicked } as unknown as NonNullable<typeof window.draggy>["video"];
    await openThesis();
    await press(within(listing()).getByRole("button", { name: words.addFiles }));
    expect(await within(listing()).findByText("a.md")).toBeTruthy();
    expect(added).toEqual([["thesis", "a.md", "A"]]);
    const problems = within(listing()).getByRole("alert").textContent;
    expect(problems).toContain("huge.pdf is 9 GB, but a document can be at most 20 MB.");
    expect(problems).toContain(`gone.md - ${words.projectFileNotAdded}`);
    expect(readPicked).not.toHaveBeenCalledWith("/home/me/huge.pdf");
  });

  it("are listed as the chosen model would get them", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", fixedContextSize: 4096 }));
    const list = vi.spyOn(window.draggy!.projectFiles, "list");
    await openThesis();
    await waitFor(() => expect(list).toHaveBeenCalledWith("thesis", 4096));
  });

  it("are refused by their size before a dropped one is read", async () => {
    await openThesis();
    const huge = new File(["x"], "scans.pdf");
    Object.defineProperty(huge, "size", { value: 20 * 1024 * 1024 + 1 });
    await act(async () => void fireEvent.drop(document.querySelector("form textarea")!, dragged(["Files"], [huge])));
    expect((await within(listing()).findByRole("alert")).textContent).toMatch(/^scans\.pdf is .+, but a document can be at most 20 MB\.$/);
    expect(added).toEqual([]);
  });

  it("are looked up when they are long, once the search is ready for this project", async () => {
    files = [kept("long interviews.pdf", { whole: false })];
    window.draggy!.gguf!.listModels = async () => [{ filename: "bekko-embedding-v1-a8m-Q8_0.gguf" }] as never;
    await openThesis();
    expect(await within(listing()).findByText(words.projectFileUnread)).toBeTruthy();
    await press(within(listing()).getByRole("button", { name: words.makeSearchable }));
    expect(await within(listing()).findByText(words.projectFileSearched)).toBeTruthy();
    expect(indexed).toHaveLength(1);
    expect([indexed[0][0], indexed[0][2]]).toEqual(["/data/project-files/thesis", "thesis"]);
    expect(within(listing()).queryByRole("button", { name: words.makeSearchable })).toBeNull();
  });

  it("say when one can't be read, and offer no preparing for it", async () => {
    files = [kept("scan.pdf", { whole: false, unreadable: true })];
    await openThesis();
    expect(await within(listing()).findByText(words.projectFileUnreadable)).toBeTruthy();
    expect(within(listing()).queryByRole("button", { name: words.makeSearchable })).toBeNull();
  });

  it("say that long ones aren't read while the Library is off", async () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en", libraryEnabled: false }));
    files = [kept("long interviews.pdf", { whole: false, searchable: true })];
    await openThesis();
    expect(await within(listing()).findByText(words.projectFileUnread)).toBeTruthy();
    expect(within(listing()).getByText(words.projectFilesLibraryOff)).toBeTruthy();
    expect(within(listing()).queryByRole("button", { name: words.makeSearchable })).toBeNull();
  });

  it("are removed after a question that says the person's own file stays", async () => {
    files = [kept("deadlines.md")];
    await openThesis();
    await press(await within(listing()).findByRole("button", { name: `${words.remove} deadlines.md` }));
    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByText(words.projectFileRemoveBody)).toBeTruthy();
    expect(files).toHaveLength(1);
    await press(dialog.getByRole("button", { name: words.remove }));
    await waitFor(() => expect(within(listing()).queryByText("deadlines.md")).toBeNull());
  });

  it("aren't what a chat dragged across a conversation looks like", async () => {
    await openApp();
    await press(within(sidebar()).getByText("Dinner for six"));
    const box = document.querySelector("form textarea")!;
    expect(fireEvent.dragOver(box, dragged(["text/plain"]))).toBe(true);
    expect(screen.queryByText(words.dropFiles)).toBeNull();
    fireEvent.dragOver(box, dragged(["Files"]));
    expect(screen.getByText(words.dropFiles)).toBeTruthy();
  });
});

describe("what people already have", () => {
  const view = {
    groupBy: "custom",
    sortBy: "title",
    groups: [{ id: "g1", name: "Cooking" }, { id: "g2", name: "Empty one" }],
    assignments: { dinner: "g1", gone: "g2" },
  };

  it("keeps groups, their chats and the view, before and after a project is made", async () => {
    const saved = JSON.stringify(view);
    localStorage.setItem(VIEW_KEY, saved);
    api.workspaces = [everyday, code];
    stored = stored.filter((one) => one.workspaceId !== "thesis");
    await openApp();
    const headings = () => [...sidebar().querySelectorAll("span")].map((node) => node.textContent);
    expect(headings()).toEqual(expect.arrayContaining(["Cooking", "Empty one"]));
    expect(listed()).toEqual(["Dinner for six"]);
    expect(api.savedWorkspaces).toEqual([]);
    expect(localStorage.getItem(VIEW_KEY)).toBe(saved);

    await press(within(sidebar()).getByRole("button", { name: words.newProject }));
    fireEvent.change(screen.getByRole("textbox", { name: words.projectName }), { target: { value: "Taxes" } });
    await press(screen.getByRole("button", { name: words.save }));
    expect(headings()).toEqual(expect.arrayContaining(["Taxes", "Cooking", "Empty one"]));
    expect(listed()).toEqual(["Dinner for six"]);
    expect(localStorage.getItem(VIEW_KEY)).toBe(saved);
  });

  it("makes a group a project only when asked, and shows it again as a group once the project is deleted", async () => {
    api.workspaces = [everyday, code];
    stored = [...stored.filter((one) => one.workspaceId !== "thesis"), chat("bread", "Rye bread", "default", 6)];
    const saved = { ...view, assignments: { ...view.assignments, bread: "g1" } };
    localStorage.setItem(VIEW_KEY, JSON.stringify(saved));
    window.draggy!.workspaces!.remove = async () => ({ success: true, deleted: 0 });
    await openApp();
    expect(listed()).toEqual(["Dinner for six", "Rye bread"]);
    expect(api.savedWorkspaces).toEqual([]);

    await press(within(sidebar()).getByRole("button", { name: `${words.makeProject} Cooking` }));
    const made = api.savedWorkspaces[0] as { id: string };
    expect(made).toMatchObject({ name: "Cooking", kind: "chat" });
    await waitFor(() => expect(calls).toEqual(expect.arrayContaining([`dinner in ${made.id}`, `bread in ${made.id}`])));
    expect(within(sidebar()).getAllByText("Cooking")).toHaveLength(1);
    expect(within(sidebar()).getByText("Empty one")).toBeTruthy();
    // An older version reads the same groups and assignments, and shows the group with both chats.
    const after = JSON.parse(localStorage.getItem(VIEW_KEY)!);
    expect(after.assignments).toEqual(saved.assignments);
    expect(after.groups).toEqual([{ ...view.groups[0], projectId: made.id }, view.groups[1]]);

    fireEvent.contextMenu(within(sidebar()).getByRole("button", { name: "Cooking" }));
    await press(screen.getByRole("menuitem", { name: words.deleteProject }));
    await press(within(screen.getByRole("dialog")).getByText(words.deleteProject, { selector: "button" }));
    await waitFor(() => expect(within(sidebar()).getByRole("button", { name: `${words.makeProject} Cooking` })).toBeTruthy());
    expect(listed()).toEqual(["Dinner for six", "Rye bread"]);
  });

  it("leaves a group a group when the project can't be made", async () => {
    localStorage.setItem(VIEW_KEY, JSON.stringify(view));
    window.draggy!.workspaces!.save = async () => ({ success: false, error: "disk full" });
    await openApp();
    await press(within(sidebar()).getByRole("button", { name: `${words.makeProject} Cooking` }));
    expect(await screen.findByText(/disk full/)).toBeTruthy();
    expect(localStorage.getItem(VIEW_KEY)).toBe(JSON.stringify(view));
    expect(within(sidebar()).getByText("Cooking")).toBeTruthy();
  });

  it("offers groups to chats outside projects only", async () => {
    await openApp();
    await press(within(sidebar()).getByRole("button", { name: "Chats in Thesis" }));
    fireEvent.contextMenu(within(sidebar()).getByText("Outline of chapter two"));
    expect(screen.queryByRole("menuitem", { name: words.moveToGroupEllipsis })).toBeNull();
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    fireEvent.contextMenu(within(sidebar()).getByText("Dinner for six"));
    expect(screen.getByRole("menuitem", { name: words.moveToGroupEllipsis })).toBeTruthy();
  });

  it("never remembers a project in Chat as the last place, which an older version could not show", async () => {
    await openThesis();
    expect(localStorage.getItem("draggy_workspace")).toBe("default");
  });

  it.each([
    ["an unnamed chat workspace", row("old", "")],
    ["a project without its folder", row("old", "Lost", { kind: "project" })],
  ])("treats %s of an old build as plain Chat", async (_, old) => {
    api.workspaces = [everyday, old, code];
    stored = [chat("dinner", "Dinner for six", "default", 1), chat("older", "From long ago", "old", 2)];
    await openApp();
    expect(listed()).toEqual(["Dinner for six", "From long ago"]);
    expect(within(sidebar()).queryByRole("button", { name: "Lost" })).toBeNull();
  });

  it.each([
    [words.clearSessions, ["fix"], /every project in Code/],
    [words.clearChats, ["dinner", "outline", "sources"], /also those in projects/],
  ])("%s says what its side lists and deletes that, no more", async (label, gone, said) => {
    await openApp();
    await press(screen.getByRole("button", { name: "Settings" }));
    await press(screen.getByRole("button", { name: words.data }));
    const setting = screen.getByText(label).closest("[data-setting]") as HTMLElement;
    await press(within(setting).getByRole("button", { name: words.delete }));
    expect(setting.textContent).toMatch(said);
    const dialog = within(screen.getByRole("dialog"));
    expect(dialog.getByText(said)).toBeTruthy();
    await press(dialog.getByRole("button", { name: words.delete }));
    await waitFor(() => expect([...deleted].sort()).toEqual(gone));
  });
});
