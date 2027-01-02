// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, createEvent, fireEvent, render, screen } from "@testing-library/react";
import ReactMarkdown from "react-markdown";

const invoke = vi.hoisted(() => vi.fn(async (_command: string, _args?: unknown) => undefined));
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

import { MARKDOWN_COMPONENTS, REHYPE_PLUGINS, REMARK_PLUGINS } from "../chat/markdown";
import { sendModifierClicksOut } from "../platform/externalLinks";
import { provideFileLinkOpener, stayInApp } from "../platform/stayInApp";

/** A link to the app's own host, or a file dropped on the window, used to load over the app and its unsent text. */

const opened = vi.fn();
let stops: (() => void)[] = [];

beforeEach(() => {
  opened.mockClear();
  invoke.mockClear();
  stops = [stayInApp(), sendModifierClicksOut(), provideFileLinkOpener(opened)];
});
afterEach(() => {
  stops.forEach((stop) => stop());
  cleanup();
});

const answer = (text: string) =>
  render(
    <ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>
      {text}
    </ReactMarkdown>,
  );

/** True when the web view would still follow the link. */
const follows = (keys: MouseEventInit = {}) => fireEvent.click(document.querySelector("a[href]")!, keys);

describe("a link in an answer", () => {
  it.each([
    ["[plane](plane.html)", "plane.html"],
    ["[plane](./out/plane.html)", "./out/plane.html"],
    ["[page](report.html?print=1#top)", "report.html"],
    ["[plane](/home/me/plane.html)", "/home/me/plane.html"],
    ["[plane](my%20plane.html)", "my plane.html"],
    ["[plane](100%.html)", "100%.html"],
    [`[plane](${location.origin}/plane.html)`, "plane.html"],
    // An empty address means the page itself, which would reload the app.
    ["[plane.html]()", "plane.html"],
  ])("%s opens the file and never loads over the app", (text, path) => {
    answer(text);
    expect(follows()).toBe(false);
    expect(opened.mock.calls).toEqual([[path]]);
  });

  it("stays in the app with any modifier, the middle button and a handler that stops the click", () => {
    answer("[plane](plane.html)");
    const link = screen.getByRole("link");
    link.addEventListener("click", (event) => event.stopPropagation());
    for (const keys of [{ metaKey: true }, { ctrlKey: true }, { shiftKey: true }, { altKey: true }]) expect(follows(keys)).toBe(false);
    const middle = new MouseEvent("auxclick", { button: 1, bubbles: true, cancelable: true });
    expect(fireEvent(link, middle)).toBe(false);
    expect(opened).toHaveBeenCalledTimes(5);
    expect(invoke).not.toHaveBeenCalled();
  });

  it("opens nothing for the right button, which asks for the menu", () => {
    answer("[plane](plane.html)");
    fireEvent(screen.getByRole("link"), new MouseEvent("auxclick", { button: 2, bubbles: true, cancelable: true }));
    expect(opened).not.toHaveBeenCalled();
  });

  it("does nothing when no one opens files", () => {
    stops.pop()?.();
    answer("[plane](plane.html)");
    expect(follows()).toBe(false);
  });

  // On Windows the app's own page is http as well, so only the host tells them apart.
  it.each(["https://example.com/plane.html", "http://example.com/plane.html", "//example.com/plane.html"])("still leads to the web page %s", (address) => {
    answer(`[site](${address})`);
    expect(follows()).toBe(true);
    expect(opened).not.toHaveBeenCalled();
  });

  it("still jumps to a footnote, but never opens a second app for one", () => {
    answer("[note](#note)");
    expect(follows()).toBe(true);
    expect(follows({ ctrlKey: true })).toBe(false);
    expect(opened).not.toHaveBeenCalled();
    expect(invoke).not.toHaveBeenCalled();
  });

  it("is caught inside a drawing too", () => {
    render(
      <svg>
        <a href="plane.html">
          <text>plane</text>
        </a>
      </svg>,
    );
    expect(fireEvent.click(screen.getByText("plane"))).toBe(false);
    expect(opened).toHaveBeenCalledWith("plane.html");
  });
});

describe("something dragged onto the window", () => {
  const drag = (kind: "dragOver" | "drop", target: Element, types: string[]) => {
    const event = createEvent[kind](target, { dataTransfer: { types, dropEffect: "copy" } });
    fireEvent(target, event);
    return event;
  };

  it("does nothing where nobody takes files", () => {
    render(<p>text</p>);
    for (const kind of ["dragOver", "drop"] as const) {
      expect(drag(kind, screen.getByText("text"), ["Files"]).defaultPrevented).toBe(true);
      expect(drag(kind, screen.getByText("text"), ["text/uri-list", "text/plain"]).defaultPrevented).toBe(true);
    }
  });

  it("never loads a file dropped on a text field, which still takes text and addresses", () => {
    render(<input aria-label="field" />);
    const field = screen.getByLabelText("field");
    expect(drag("drop", field, ["Files"]).defaultPrevented).toBe(true);
    expect(drag("drop", field, ["text/plain"]).defaultPrevented).toBe(false);
    expect(drag("drop", field, ["text/uri-list", "text/plain"]).defaultPrevented).toBe(false);
  });

  it("leaves the app's own drop targets and drags alone", () => {
    const taken = vi.fn((event: React.DragEvent) => event.preventDefault());
    render(
      <>
        <p onDragOver={taken}>target</p>
        <p>elsewhere</p>
      </>,
    );
    expect((drag("dragOver", screen.getByText("target"), ["Files"]) as DragEvent).dataTransfer?.dropEffect).toBe("copy");
    expect(drag("dragOver", screen.getByText("elsewhere"), ["text/plain"]).defaultPrevented).toBe(false);
  });
});
