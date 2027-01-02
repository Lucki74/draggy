// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import SettingsPage from "../settings/SettingsPage";
import { defaultSettings } from "../app/settings";
import { SETTINGS_GROUPS, type SettingsTab } from "../settings/pages";
import { searchSettings } from "../settings/search";
import { translations } from "../translations";
import type { AppSettings } from "../types";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { PROJECT, fillSettingsWorld } from "./helpers/settingsWorld";

/** Search against the pages as they are drawn: nothing on them it cannot find, and every result leads there. */

const scrolled: Element[] = [];

function open(tab: SettingsTab, settings: Partial<AppSettings> = {}, setting?: string) {
  const onClose = vi.fn();
  render(
    <SettingsPage
      settings={{ ...defaultSettings, language: "en", libraryEnabled: true, ...settings }}
      chatModel="qwen3:8b"
      request={{ tab, target: setting ? { setting } : undefined, id: 0 }}
      onUpdate={() => {}}
      onSelectChatModel={() => {}}
      projects={[PROJECT]}
      activeProjectId="weather"
      onAddProject={async () => null}
      onRenameProject={() => {}}
      onSetPermissionMode={() => {}}
      onRevokeGrant={() => {}}
      onRemoveProject={() => {}}
      onClearChats={() => {}}
      onClearSessions={() => {}}
      onClose={onClose}
    />,
  );
  return { onClose };
}

const box = () => screen.getByRole("combobox", { name: "Search settings" });
const type = (query: string) => fireEvent.change(box(), { target: { value: query } });
const press = (key: string) => fireEvent.keyDown(box(), { key });
const chosen = () => document.getElementById(box().getAttribute("aria-activedescendant") ?? "");
const settle = () => act(async () => void (await new Promise((resolve) => setTimeout(resolve, 20))));

beforeEach(() => {
  installFakeDraggyApi();
  fillSettingsWorld();
  scrolled.length = 0;
  Element.prototype.scrollIntoView = function () {
    scrolled.push(this);
  };
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

describe("every setting on a page", () => {
  const english = new Set(Object.values(translations.en));
  // A status line, a product name, an empty list and the user's own project: nothing to look for.
  const notSettings = new Set(["Checking for updates…", "Draggy", "No models installed", PROJECT.name]);
  const states: Partial<AppSettings>[] = [{}, { voiceEngine: "neural", budgets: { enabled: true, global: { dailyMicros: null, monthlyMicros: null }, providers: {} } }];

  it.each(SETTINGS_GROUPS.flatMap((group) => group.pages.map((page) => page.id)))("on %s is found by its own name", async (tab) => {
    const lost: string[] = [];
    let seen = 0;
    for (const settings of states) {
      open(tab, settings);
      await settle();
      const names = [...document.querySelectorAll<HTMLElement>("main [data-setting]")].map((element) => element.dataset.setting ?? "");
      for (const name of names) {
        if (notSettings.has(name)) continue;
        // "Everything: Daily limit" is found as "Daily limit".
        const label = english.has(name) ? name : (name.split(": ").at(-1) ?? name);
        seen++;
        if (!searchSettings(label, "en").slice(0, 5).some((result) => result.page === tab && result.name === label)) lost.push(label);
      }
      cleanup();
    }
    expect(lost).toEqual([]);
    expect(seen).toBeGreaterThan(0);
  });
});

describe("a setting that moved to another page", () => {
  it.each([
    ["chat", "allowMaxInChat", "Allow Max effort in Chat"],
    ["web", "browserActions", "Browser actions"],
    ["library", "embeddingModel", "Local embedding model"],
    ["permissions", "defaultPermission", "New projects start in"],
  ] as const)("a link to %s lands on %s", async (tab, setting, name) => {
    open(tab, {}, setting);
    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe(name));
    expect(document.querySelector("main")?.contains(document.activeElement)).toBe(true);
  });

  it.each([
    ["chat", ["Agent browser", "Browser actions", "Trusted sites"]],
    ["models", ["Local embedding model"]],
    ["code", ["New projects start in"]],
  ] as const)("is no longer on %s", async (tab, names) => {
    open(tab);
    await settle();
    const shown = [...document.querySelectorAll<HTMLElement>("main [data-setting]")].map((element) => element.dataset.setting);
    expect(shown.filter((name) => (names as readonly string[]).includes(name ?? ""))).toEqual([]);
  });

  it.each([
    ["providers", /Where your models run/],
    ["models", /Download and remove the models/],
    ["api", /Other programs on this computer/],
  ] as const)("%s says at the top what it is for", async (tab, line) => {
    open(tab);
    await settle();
    expect(document.querySelector("main header p")?.textContent).toMatch(line);
  });
});

describe("the search box", () => {
  it("lists settings with their place, moves with the arrows and opens the one chosen", async () => {
    open("general");
    type("text size");
    const list = screen.getByRole("listbox", { name: "Search settings" });
    const options = within(list).getAllByRole("option");
    expect(options[0].textContent).toContain("App › Appearance");
    expect(chosen()).toBe(options[0]);
    press("ArrowUp");
    expect(chosen()).toBe(options.at(-1));
    press("ArrowDown");
    press("Enter");

    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Text size"));
    expect(screen.getByRole("heading", { name: "Appearance" })).toBeTruthy();
    expect(screen.queryByRole("listbox")).toBeNull();
    expect(scrolled).toContain(document.activeElement);
    expect(document.activeElement?.hasAttribute("data-sought")).toBe(true);
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Text size");
  });

  it("opens a result with the mouse too", async () => {
    open("general");
    type("clear chat history");
    await act(async () => screen.getAllByRole("option")[0].click());
    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Clear chat history"));
  });

  it("clears with one Escape and leaves settings with the next", () => {
    const { onClose } = open("general");
    box().focus();
    type("theme");
    press("Escape");
    expect((box() as HTMLInputElement).value).toBe("");
    expect(onClose).not.toHaveBeenCalled();
    press("Escape");
    expect(onClose).toHaveBeenCalledTimes(1);
  });

  it.each(["f", "а"])("takes the focus on Ctrl+F when the key types %s", (key) => {
    open("general");
    fireEvent.keyDown(window, { key, code: "KeyF", ctrlKey: true });
    expect(document.activeElement).toBe(box());
  });

  it("offers a way on when nothing matches", () => {
    open("general");
    type("zzqx");
    expect(screen.getByText(/zzqx/).getAttribute("role")).toBe("status");
    fireEvent.click(screen.getByRole("button", { name: "Theme" }));
    expect(screen.getAllByRole("option")[0].textContent).toContain("Theme");
  });
});

describe("a setting that is out of sight", () => {
  it("is unfolded when it sits behind a button or on another tab", async () => {
    open("general");
    type("custom relay");
    press("Enter");
    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Custom relay"));

    type("skills");
    fireEvent.click(screen.getAllByRole("option").find((option) => option.textContent?.includes("Extensions"))!);
    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Skills"));
    expect(screen.getByRole("tab", { name: "Skills" }).getAttribute("aria-selected")).toBe("true");
  });

  it("counts a button that is on the page as showing", async () => {
    open("general");
    type("add routine");
    press("Enter");
    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Add routine"));
    expect(within(document.activeElement as HTMLElement).getByRole("button", { name: "Add routine" })).toBeTruthy();
  });

  it("leads to its card with a word on why when the page does not show it", async () => {
    open("general", { voiceEngine: "system" });
    type("voice pack");
    press("Enter");
    await waitFor(() => expect(document.activeElement?.getAttribute("data-setting")).toBe("Voice"), { timeout: 3000 });
    expect(screen.getByText(/“Local voice pack” isn’t showing right now/)).toBeTruthy();
    await act(async () => screen.getByRole("button", { name: "General" }).click());
    expect(screen.queryByText(/isn’t showing right now/)).toBeNull();
  });
});
