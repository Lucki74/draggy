// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

const invoke = vi.hoisted(() => vi.fn(async (_command: string, _args?: unknown) => undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import StarNotice, { STAR_AFTER } from "../chat/StarNotice";
import { translations } from "../translations";
import type { Message } from "../types";

const t = (key: string) => translations.en[key] || key;
const card = () => screen.queryByText(translations.en.starNotice);

const chat = (ending: Partial<Message> = {}): Message[] => [
  { id: "u", role: "user", content: "Hi" },
  { id: "a", role: "assistant", content: "Hello", ...ending },
];

const idle = (messages: Message[]) => <StarNotice generating={false} messages={messages} t={t} />;
const writing = () => <StarNotice generating messages={chat()} t={t} />;

/** Runs one generation per entry to its end, the way the composer flips its prop. */
function endings(list: Partial<Message>[], view = render(idle([]))) {
  for (const ending of list) {
    view.rerender(writing());
    view.rerender(idle(chat(ending)));
  }
  return view;
}

const finish = (replies: number) => endings(Array<Partial<Message>>(replies).fill({}));

beforeEach(() => localStorage.clear());
afterEach(cleanup);

describe("the GitHub star card", () => {
  it("waits for a few finished replies", () => {
    finish(STAR_AFTER - 1);
    expect(card()).toBeNull();
  });

  it("shows after enough replies, but not while one is being written", () => {
    const view = finish(STAR_AFTER);
    expect(card()).toBeTruthy();
    view.rerender(writing());
    expect(card()).toBeNull();
  });

  it("links to the repository", () => {
    finish(STAR_AFTER);
    const link = screen.getByRole("link", { name: "Star on GitHub" });
    expect(link.getAttribute("href")).toBe("https://github.com/Lucki74/draggy");
  });

  it("opens the repository in the system browser and goes away", () => {
    finish(STAR_AFTER);
    fireEvent.click(screen.getByRole("link", { name: "Star on GitHub" }));
    expect(invoke).toHaveBeenCalledWith("plugin:opener|open_url", { url: "https://github.com/Lucki74/draggy" });
    expect(card()).toBeNull();
  });

  it("is shown once: dismissed or clicked, it never comes back", () => {
    finish(STAR_AFTER);
    fireEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(card()).toBeNull();

    cleanup();
    finish(STAR_AFTER);
    expect(card()).toBeNull();
  });

  it("waits while the composer is too narrow for it", () => {
    finish(STAR_AFTER);
    const row = card()!.parentElement!;
    expect(row.className).toMatch(/(^| )hidden /);
    expect(row.className).toContain("@md:flex");
    expect(row.parentElement!.className).toContain("@container");
  });

  it.each<[string, Partial<Message>]>([
    ["failed", { failed: true, error: "No credit left" }],
    ["was stopped", { stopped: true }],
    ["was cut off", { cut: true }],
    ["came to nothing", { ending: "nothing" }],
    ["was interrupted", { interrupted: true }],
  ])("does not count a reply that %s", (_how, ending) => {
    endings([{}, ending, {}, ending]);
    expect(localStorage.getItem("draggy_star_replies")).toBe("2");
  });

  it("stays away under an error and right after one", () => {
    const view = finish(STAR_AFTER);
    endings([{ failed: true }], view);
    expect(card()).toBeNull();
    endings([{}], view);
    expect(card()).toBeNull();
    endings([{}], view);
    expect(card()).toBeTruthy();
  });

  it("stays away in a chat that was opened on an error", () => {
    finish(STAR_AFTER);
    cleanup();
    const view = render(idle(chat({ failed: true })));
    expect(card()).toBeNull();
    endings([{}], view);
    expect(card()).toBeNull();
  });

  it("remembers the count across launches", () => {
    finish(STAR_AFTER - 1);
    cleanup();
    finish(1);
    expect(card()).toBeTruthy();
  });
});
