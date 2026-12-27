// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it } from "vitest";
import { cleanup, fireEvent, render, screen, within } from "@testing-library/react";
import SettingsPage from "../settings/SettingsPage";
import { defaultSettings } from "../app/settings";
import type { SettingsTab } from "../settings/pages";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";

/** Settings stay mounted while they are closed, so what opening them again shows is up to the page itself. */

const scrolled: Element[] = [];
const noop = () => {};

const settings = (tab: SettingsTab, id: number, active = true) => (
  <SettingsPage
    settings={{ ...defaultSettings, language: "en" }}
    chatModel=""
    request={{ tab, id }}
    onUpdate={noop}
    onSelectChatModel={noop}
    projects={[]}
    activeProjectId={null}
    onAddProject={async () => null}
    onRenameProject={noop}
    onSetPermissionMode={noop}
    onRevokeGrant={noop}
    onRemoveProject={noop}
    onClearChats={noop}
    onClearSessions={noop}
    active={active}
  />
);

beforeEach(() => {
  installFakeDraggyApi();
  scrolled.length = 0;
  Element.prototype.scrollIntoView = function () {
    scrolled.push(this);
  };
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
});

it("scrolls the list to the page that is open", () => {
  const { rerender } = render(settings("general", 0));
  const list = within(screen.getByRole("navigation", { name: "Settings" }));
  rerender(settings("sandbox", 1));
  expect(scrolled.at(-1)).toBe(list.getByRole("button", { name: "Sandbox" }));

  rerender(settings("sandbox", 1, false));
  scrolled.length = 0;
  rerender(settings("sandbox", 1));
  expect(scrolled).toContain(list.getByRole("button", { name: "Sandbox" }));
});

it("starts with an empty search", () => {
  const { rerender } = render(settings("general", 0));
  const box = screen.getByRole<HTMLInputElement>("combobox", { name: "Search settings" });
  fireEvent.change(box, { target: { value: "theme" } });
  rerender(settings("general", 0, false));
  rerender(settings("general", 1));
  expect(box.value).toBe("");
  expect(screen.queryByRole("listbox")).toBeNull();
});
