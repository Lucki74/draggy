// @vitest-environment jsdom
import { readFileSync, readdirSync } from "node:fs";
import { join, sep } from "node:path";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";

const invoke = vi.hoisted(() => vi.fn(async (_command: string, _args?: unknown) => undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { ExternalLink } from "../ui/ExternalLink";
import { sendModifierClicksOut } from "../platform/externalLinks";

/** The opener plugin's link script is off, so the main window sends its system-browser links out itself. */

const SRC = join(__dirname, "..");
const opened = () => invoke.mock.calls.filter(([command]) => command === "plugin:opener|open_url").map(([, args]) => (args as { url: string }).url);

beforeEach(() => invoke.mockClear());
afterEach(cleanup);

describe("links to the system browser", () => {
  it("opens an external link through the opener and not in the window", () => {
    const clicked = vi.fn();
    render(<ExternalLink href="https://example.com/key" onClick={clicked}>Get a key</ExternalLink>);
    const link = screen.getByRole("link", { name: "Get a key" });
    expect(fireEvent.click(link)).toBe(false);
    expect(clicked).toHaveBeenCalledOnce();
    expect(opened()).toEqual(["https://example.com/key"]);
  });

  it("sends a Ctrl or Shift click on a web, mail or phone link out, and leaves other clicks alone", () => {
    const stop = sendModifierClicksOut();
    render(
      <>
        <a href="https://example.com/a">web</a>
        <a href="mailto:someone@example.com">mail</a>
        <a href="draggy://settings">app</a>
      </>,
    );
    const click = (name: string, keys: MouseEventInit) => fireEvent.click(screen.getByRole("link", { name }), keys);
    click("web", { ctrlKey: true });
    click("mail", { shiftKey: true });
    click("web", {});
    click("web", { metaKey: true, ctrlKey: true });
    click("app", { ctrlKey: true });
    stop();
    expect(opened()).toEqual(["https://example.com/a", "mailto:someone@example.com"]);
  });

  it("sends no link of the app's own to the Browser pane when it meant the system browser", () => {
    const blank = /\btarget\s*=\s*\{?\s*["'`]_blank["'`]/;
    const files = (readdirSync(SRC, { recursive: true }) as string[])
      .map((file) => file.split(sep).join("/"))
      .filter((file) => /\.tsx?$/.test(file) && !file.includes("__tests__") && !file.includes("gallery"));
    const found = files.flatMap((file) =>
      readFileSync(join(SRC, file), "utf8")
        .split("\n")
        .filter((line) => blank.test(line))
        .map((line) => `${file}: ${line.trim()}`),
    );
    // Search results keep the attribute for its look; their own click handler opens them in the Browser pane.
    expect(found).toEqual(['chat/WorkBlock.tsx: target="_blank"']);
  });
});
