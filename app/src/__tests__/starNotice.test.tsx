// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

const invoke = vi.hoisted(() => vi.fn(async (_command: string, _args?: unknown) => undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import StarNotice, { STAR_AFTER } from "../chat/StarNotice";
import { translations } from "../translations";

const t = (key: string) => translations.en[key] || key;
const card = () => screen.queryByText(translations.en.starNotice);

/** Runs `replies` generations to the end, the way the composer flips its prop. */
function finish(replies: number) {
  const view = render(<StarNotice generating={false} t={t} />);
  for (let i = 0; i < replies; i++) {
    view.rerender(<StarNotice generating t={t} />);
    view.rerender(<StarNotice generating={false} t={t} />);
  }
  return view;
}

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
    view.rerender(<StarNotice generating t={t} />);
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

  it("remembers the count across launches", () => {
    finish(STAR_AFTER - 1);
    cleanup();
    finish(1);
    expect(card()).toBeTruthy();
  });
});
