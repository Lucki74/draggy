// @vitest-environment jsdom
import { useState, type ComponentType } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import App from "../App";
import { ErrorBoundary } from "../ErrorBoundary";
import { SETTINGS_KEY } from "../storage";
import { translations } from "../translations";
import { clearFakeDraggyApi, installFakeDraggyApi } from "./helpers/draggyApi";
import { FIRST_LOAD } from "./helpers/waits";

/** Breaks a mounted part of the app the way a bug would: it throws while it renders. */
const breakPart = vi.hoisted(() => ({}) as Record<string, () => void>);

function breakable(name: string, Part: ComponentType<object>) {
  return function Breakable(props: object) {
    const [broken, setBroken] = useState(false);
    breakPart[name] = () => setBroken(true);
    if (broken) throw new Error(`${name} broke`);
    return <Part {...props} />;
  };
}

type Parts = Record<string, ComponentType<object>>;
/** A module with one of its components made breakable. */
async function withBreakable(original: () => Promise<unknown>, component: string, name: string) {
  const parts = (await original()) as Parts;
  return { ...parts, [component]: breakable(name, parts[component]) };
}
vi.mock("../app/Sidebar", (original) => withBreakable(original, "Sidebar", "sidebar"));
vi.mock("../app/Dock", (original) => withBreakable(original, "Dock", "side panel"));
vi.mock("../app/MainColumn", (original) => withBreakable(original, "MainColumn", "chat"));
vi.mock("../app/AppShell", (original) => withBreakable(original, "default", "window"));
vi.mock("../settings/GeneralPages", (original) => withBreakable(original, "GeneralPage", "settings page"));

const en = translations.en;
const composer = () => waitFor(() => {
  const found = document.querySelector<HTMLTextAreaElement>("form textarea");
  expect(found).toBeTruthy();
  return found!;
}, FIRST_LOAD);

/** The app as main.tsx puts it in the window, with something typed in the composer. */
async function openAndType() {
  render(<ErrorBoundary scope="window"><App /></ErrorBoundary>);
  fireEvent.change(await composer(), { target: { value: "Rename the parser" } });
}

const broken = (title: string) => within(screen.getByText(title).closest<HTMLElement>("[role=alert]")!);

beforeEach(() => {
  localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "qwen3:8b", language: "en" }));
  installFakeDraggyApi();
  // Only what a test breaks on purpose is kept quiet.
  const report = console.error;
  vi.spyOn(console, "error").mockImplementation((...args: unknown[]) => {
    if (!args.some((arg) => String(arg).includes(" broke"))) report(...args);
  });
});

afterEach(() => {
  cleanup();
  clearFakeDraggyApi();
  localStorage.clear();
  vi.restoreAllMocks();
});

describe("a part of the app that breaks", () => {
  it.each(["sidebar", "side panel"])("leaves the chat and what was typed alone: %s", async (part) => {
    await openAndType();
    act(() => breakPart[part]());

    expect(broken(en.errorAreaTitle).getByText(en.errorAreaBody)).toBeTruthy();
    expect((await composer()).value).toBe("Rename the parser");

    fireEvent.click(broken(en.errorAreaTitle).getByRole("button", { name: en.retry }));
    expect(screen.queryByText(en.errorAreaTitle)).toBeNull();
  });

  it("keeps the sidebar when the chat breaks, and gives the typed text back", async () => {
    await openAndType();
    act(() => breakPart.chat());
    expect(document.querySelector("[data-region='sidebar']")).toBeTruthy();

    fireEvent.click(broken(en.errorAreaTitle).getByRole("button", { name: en.retry }));
    expect((await composer()).value).toBe("Rename the parser");
  });

  it("keeps the other settings pages when one breaks", async () => {
    await openAndType();
    fireEvent.click(screen.getByRole("button", { name: en.settings }));
    const pages = within(screen.getByRole("navigation", { name: en.settings }));
    fireEvent.click(pages.getAllByRole("button", { name: en.general })[0]);
    act(() => breakPart["settings page"]());

    expect(broken(en.errorAreaTitle)).toBeTruthy();
    fireEvent.click(pages.getByRole("button", { name: en.appearance }));
    expect(screen.queryByText(en.errorAreaTitle)).toBeNull();
    expect((await composer()).value).toBe("Rename the parser");
  });

  it("copies the details, with the error in them", async () => {
    const writeText = vi.fn(async () => {});
    Object.defineProperty(navigator, "clipboard", { value: { writeText }, configurable: true });
    await openAndType();
    act(() => breakPart.sidebar());
    await act(async () => void fireEvent.click(broken(en.errorAreaTitle).getByRole("button", { name: en.errorCopy })));
    await waitFor(() => expect(writeText).toHaveBeenCalledWith(expect.stringContaining("sidebar broke")));
    Reflect.deleteProperty(navigator, "clipboard");
  });
});

describe("an error that reaches the whole window", () => {
  it("says so in place of an empty window, and gives the typed text back", async () => {
    await openAndType();
    act(() => breakPart.window());

    expect(broken(en.errorWindowTitle).getByText(en.errorWindowBody)).toBeTruthy();
    expect(broken(en.errorWindowTitle).getByRole("button", { name: en.errorReload })).toBeTruthy();
    fireEvent.click(broken(en.errorWindowTitle).getByRole("button", { name: en.retry }));
    expect((await composer()).value).toBe("Rename the parser");
  });
});
