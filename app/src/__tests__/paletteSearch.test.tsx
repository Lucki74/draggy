// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { CommandPalette, type PaletteItem } from "../ui/CommandPalette";
import { matchItems } from "../ui/paletteSearch";
import { PalettePreview } from "../app/PalettePreview";
import { translations } from "../translations";
import type { ChatSession, Message, SearchStep } from "../types";

const t = (key: string) => translations.en[key] || key;
const entry = (id: string, label: string, category: string, rest: Partial<PaletteItem> = {}): PaletteItem => ({ id, label, category, onSelect: vi.fn(), ...rest });

afterEach(cleanup);

const commands = [
  entry("new", "New chat", "Actions"),
  entry("mode", "Switch to Code mode", "Actions"),
  entry("s-chat", "Preferences", "Settings", { meta: "Chat" }),
  entry("s-code", "Preferences", "Settings", { meta: "Code" }),
  entry("s-models", "Models", "Settings"),
  entry("c1", "Fix the crash on boot", "Chats", { meta: "draggy" }),
  entry("c2", "New parser for models", "Chats"),
];
const recent = [entry("c1", "Fix the crash on boot", "Today"), entry("c2", "New parser for models", "Yesterday")];
const names = () => screen.getAllByRole("option").map((row) => row.textContent);

describe("what the search dialog shows before anything is typed", () => {
  it("lists the recent chats alone, and Enter opens the first", () => {
    render(<CommandPalette open onClose={vi.fn()} items={commands} recent={recent} t={t} />);
    expect(names()).toEqual(["Fix the crash on boot", "New parser for models"]);
    fireEvent.keyDown(screen.getByRole("combobox"), { key: "Enter" });
    expect(recent[0].onSelect).toHaveBeenCalledTimes(1);
  });

  it("lists the commands when there is no chat to go to", () => {
    render(<CommandPalette open onClose={vi.fn()} items={commands} recent={[]} t={t} />);
    expect(names()).toHaveLength(commands.length);
  });

  it("keeps the first entry highlighted when it opens under a resting mouse", () => {
    render(<CommandPalette open onClose={vi.fn()} items={commands} recent={recent} t={t} />);
    const second = screen.getAllByRole("option")[1];
    fireEvent.mouseEnter(second);
    expect(second.getAttribute("aria-selected")).toBe("false");
    fireEvent.mouseMove(second);
    expect(second.getAttribute("aria-selected")).toBe("true");
  });
});

describe("a search that finds hundreds of chats", () => {
  const many = Array.from({ length: 400 }, (_, i) => entry(`m${i}`, `Item ${i}`, "Chats"));
  const rows = () => screen.getAllByRole("option");
  const press = (key: string) => fireEvent.keyDown(screen.getByRole("combobox"), { key });
  const search = () => {
    render(<CommandPalette open onClose={vi.fn()} items={many} recent={recent} t={t} />);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "item" } });
  };

  it("draws the first of them and tells a screen reader how many there are", () => {
    search();
    expect(rows().length).toBeLessThan(100);
    expect(rows()[0].getAttribute("aria-setsize")).toBe("400");
    expect(rows()[1].getAttribute("aria-posinset")).toBe("2");
  });

  it("reaches the last one with the up arrow, and Enter opens it", () => {
    search();
    press("ArrowUp");
    const chosen = rows().find((row) => row.getAttribute("aria-selected") === "true");
    expect(chosen?.textContent).toBe("Item 399");
    expect(screen.getByRole("combobox").getAttribute("aria-activedescendant")).toBe(chosen?.id);
    press("Enter");
    expect(many[399].onSelect).toHaveBeenCalledTimes(1);
  });

  it("always has the highlighted one drawn on the way down", () => {
    search();
    for (let i = 1; i <= 130; i++) press("ArrowDown");
    expect(rows().find((row) => row.getAttribute("aria-selected") === "true")?.textContent).toBe("Item 130");
  });

  it("draws more while the list is scrolled, and starts over with the next letter", () => {
    search();
    const before = rows().length;
    const list = screen.getByRole("listbox");
    Object.defineProperties(list, { clientHeight: { value: 400 }, scrollHeight: { value: 2000 } });
    fireEvent.scroll(list, { target: { scrollTop: 100 } });
    expect(rows()).toHaveLength(before);
    fireEvent.scroll(list, { target: { scrollTop: 1500 } });
    expect(rows().length).toBeGreaterThan(before);
    fireEvent.change(screen.getByRole("combobox"), { target: { value: "ite" } });
    expect(rows()).toHaveLength(before);
  });
});

describe("what typing finds", () => {
  const found = (query: string) => matchItems(commands, query).map((item) => item.id);

  it("finds chats, settings and commands", () => {
    expect(found("crash")).toEqual(["c1"]);
    expect(found("settings")).toEqual(["s-chat", "s-code", "s-models"]);
    expect(found("settings: mo")).toEqual(["s-models"]);
    expect(found("switch")).toEqual(["mode"]);
    expect(found("draggy")).toEqual(["c1"]);
  });

  it("finds an entry by another name it had, which the row does not show", () => {
    const moved = entry("s-look", "Appearance", "Settings", { words: "Theme" });
    expect(matchItems([...commands, moved], "theme")).toEqual([moved]);
    render(<CommandPalette open onClose={vi.fn()} items={[moved]} initialQuery="theme" t={t} />);
    expect(names()).toEqual(["Appearance"]);
  });

  it("puts the group with the best match first and keeps the order between equals", () => {
    expect(found("models")).toEqual(["s-models", "c2"]);
    expect(found("new")).toEqual(["new", "c2"]);
    expect(found("code")).toEqual(["mode", "s-code"]);
  });

  it("finds a name without its accents, and one without them by a word that has them", () => {
    const chats = [entry("es", "Árboles para calles calurosas", "Chats"), entry("fr", "Résilier le bail", "Chats"), entry("ru", "Всё о ремонте", "Projects"), entry("en", "Cafe opening hours", "Chats")];
    const found = (typed: string) => matchItems(chats, typed).map((item) => item.id);
    expect(found("arb")).toEqual(["es"]);
    expect(found("resilier")).toEqual(["fr"]);
    expect(found("все о")).toEqual(["ru"]);
    expect(found("café")).toEqual(["en"]);
  });
});

describe("the preview beside the list", () => {
  const chatWith = (messages: Partial<Message>[], more: Partial<ChatSession> = {}) =>
    ({ id: "c1", title: "Crash", messages, updatedAt: Date.now(), isGenerating: false, ...more }) as ChatSession;
  const shown = (chat: ChatSession) => render(<PalettePreview item={recent[0]} chat={chat} language="en" t={t} />).container.textContent;

  it("shows the last question and its answer", () => {
    const text = shown(
      chatWith([
        { id: "1", role: "user", content: "An older question" },
        { id: "2", role: "assistant", content: "An older answer" },
        { id: "3", role: "user", content: "Why does it crash?" },
        { id: "4", role: "assistant", content: "The **config** is read too early." },
      ]),
    );
    expect(text).toContain("Why does it crash?");
    expect(text).toContain("The config is read too early.");
    expect(text).not.toContain("older");
  });

  it("says what a reply without words did, and what a running one is doing", () => {
    const ran = { id: "s", type: "command", content: "npm test", isComplete: true, tool: "run_command" } as SearchStep;
    const messages = [{ id: "1", role: "user" as const, content: "Test it" }, { id: "2", role: "assistant" as const, content: "", steps: [ran] }];
    expect(shown(chatWith(messages))).toMatch(/Ran 1 command/i);
    cleanup();
    expect(shown(chatWith([messages[0], { id: "2", role: "assistant", content: "" }], { isGenerating: true }))).toContain("Working");
  });

  it("shows a chat nothing was said in like any other entry", () => {
    expect(shown(chatWith([]))).toBe(`${recent[0].label}${recent[0].category}`);
  });

  it("keeps where a chat stopped readable for a screen reader", () => {
    const where = [{ ...recent[0], detail: <span>Edited 2 files</span> }];
    render(<CommandPalette open onClose={() => {}} items={[]} recent={where} preview={() => null} t={t} />);
    expect(screen.getByRole("option", { name: /Edited 2 files/ })).toBeTruthy();
  });
});
