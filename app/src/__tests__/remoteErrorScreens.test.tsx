// @vitest-environment jsdom
import { useState, type ComponentType } from "react";
import { act, cleanup, fireEvent, screen, waitFor, within } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { RemoteConnection } from "../remote/ui/connection";
import { mount } from "../remote/ui/main";
import { translations } from "../translations";

/** Breaks a mounted part of the phone page the way a bug would: it throws while it renders. */
const breakPart = vi.hoisted(() => ({}) as Record<string, () => void>);

async function withBreakable(original: () => Promise<unknown>, component: string) {
  const parts = (await original()) as Record<string, ComponentType<object>>;
  const Part = parts[component];
  function Breakable(props: object) {
    const [broken, setBroken] = useState(false);
    breakPart[component] = () => setBroken(true);
    if (broken) throw new Error(`${component} broke`);
    return <Part {...props} />;
  }
  return { ...parts, [component]: Breakable };
}
vi.mock("../remote/ui/Session", (original) => withBreakable(original, "Session"));
vi.mock("../remote/ui/Lists", (original) => withBreakable(original, "ChatList"));
vi.mock("../remote/ui/RemoteApp", (original) => withBreakable(original, "RemoteApp"));

const en = translations.en;
const ignore = () => undefined;
const CHOICE = { model: "", effort: "low", webMode: "off" };
const STATE = { language: "en", defaultWorkspaceId: "default", projects: [], composer: { chat: CHOICE, code: CHOICE } };
const ANSWERS: Record<string, unknown> = { start: { state: STATE, chats: [] }, "models.list": [] };

/** Opens the page as the relay's loader does. */
async function open(route?: object) {
  history.replaceState(route ? { draggy: route } : null, "");
  const connection = { status: "connected", onStatus: () => ignore, on: () => ignore, retry: ignore, call: async (name: string) => ANSWERS[name] };
  const root = document.body.appendChild(document.createElement("div"));
  await act(async () => mount(root, connection as unknown as RemoteConnection));
}

const broken = () => within(screen.getByText(en.errorAreaTitle).closest<HTMLElement>("[role=alert]")!);
const messageBox = () => waitFor(() => {
  const found = document.querySelector("textarea");
  expect(found).toBeTruthy();
  return found!;
});

beforeEach(() => {
  vi.stubGlobal("matchMedia", () => ({ matches: false, addEventListener: ignore, removeEventListener: ignore }));
  // Only what a test breaks on purpose is kept quiet.
  const report = console.error;
  vi.spyOn(console, "error").mockImplementation((...args: unknown[]) => {
    if (!args.some((arg) => String(arg).includes(" broke"))) report(...args);
  });
});

afterEach(() => {
  cleanup();
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

describe("a part of the phone page that breaks", () => {
  it("gives the typed message back once a broken chat is tried again", async () => {
    await open({ tab: "chat", open: { chatId: null, workspaceId: "default" } });
    fireEvent.change(await messageBox(), { target: { value: "Rename the parser" } });
    act(() => breakPart.Session());

    expect(broken().getByText(en.errorAreaBody)).toBeTruthy();
    expect(screen.getByRole("navigation")).toBeTruthy();
    fireEvent.click(broken().getByRole("button", { name: en.retry }));
    expect((await messageBox()).value).toBe("Rename the parser");
  });

  it("keeps the other pages when the list of chats breaks", async () => {
    await open();
    act(() => breakPart.ChatList());
    expect(broken()).toBeTruthy();
    await act(async () => void fireEvent.click(screen.getByRole("button", { name: en.models })));
    expect(screen.queryByText(en.errorAreaTitle)).toBeNull();
  });

  it("shows the screen in place of an empty page when all of it breaks", async () => {
    await open();
    act(() => breakPart.RemoteApp());
    fireEvent.click(broken().getByRole("button", { name: en.retry }));
    await waitFor(() => expect(screen.getByRole("navigation")).toBeTruthy());
  });
});
