// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import Canvas from "../canvas/Canvas";
import { undoByKey } from "../platform/undoKeys";

/** The Linux app's web view leaves Ctrl+Z to the app. The others undo by themselves, and twice would be one too many. */

const LINUX_APP = "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/60.5 Safari/605.1.15";
const OTHERS = {
  Windows: "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36 Edg/140.0.0.0",
  macOS: "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)",
  "Chrome on Linux": "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0.0.0 Safari/537.36",
};

const commands = vi.fn<(command: string) => boolean>(() => true);
let stop = () => {};

function start(agent: string) {
  vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(agent);
  stop = undoByKey();
}

beforeEach(() => {
  document.execCommand = commands;
});
afterEach(() => {
  stop();
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  commands.mockClear();
  delete (document as Partial<Document>).execCommand;
});

/** False when the press was taken, so the web view does nothing of its own with it. */
const press = (field: Element, key: string, extra: object = {}) =>
  fireEvent.keyDown(field, { key, code: `Key${key.toUpperCase()}`, ctrlKey: true, ...extra });
const ran = () => commands.mock.calls.map(([command]) => command);

describe("the undo keys in the Linux app", () => {
  beforeEach(() => start(LINUX_APP));

  it.each([
    ["Ctrl+Z", "z", {}, "undo"],
    ["Ctrl+Shift+Z", "Z", { shiftKey: true }, "redo"],
    ["Ctrl+Y", "y", {}, "redo"],
    ["Ctrl+Я on a Russian keyboard", "я", { code: "KeyZ", keyCode: 0 }, "undo"],
    ["Ctrl+Н on a Russian keyboard", "н", { code: "KeyY", keyCode: 0 }, "redo"],
    ["Ctrl+Z on a German keyboard, where Y is on a US one", "z", { code: "KeyY" }, "undo"],
  ])("%s works in one-line and in long fields", (_name, key, extra, command) => {
    render(<><input aria-label="name" /><textarea aria-label="message" /></>);
    for (const name of ["name", "message"]) expect(press(screen.getByLabelText(name), key, extra)).toBe(false);
    expect(ran()).toEqual([command, command]);
  });

  it("stay out of other keys, and of a word an IME is composing", () => {
    render(<input aria-label="name" />);
    const field = screen.getByLabelText("name");
    press(field, "z", { ctrlKey: false });
    press(field, "z", { altKey: true });
    press(field, "y", { shiftKey: true });
    press(field, "a");
    press(field, "z", { isComposing: true });
    expect(ran()).toEqual([]);
  });

  it("leave a key alone that the field has already used", () => {
    render(<input aria-label="name" onKeyDown={(event) => event.preventDefault()} />);
    press(screen.getByLabelText("name"), "z");
    expect(ran()).toEqual([]);
  });

  it("go to the terminal and the page of the browser pane as before", () => {
    render(
      <>
        <div className="xterm"><textarea aria-label="shell" /></div>
        <div role="application" aria-label="page" tabIndex={0} />
      </>,
    );
    for (const name of ["shell", "page"]) expect(press(screen.getByLabelText(name), "z")).toBe(true);
    expect(ran()).toEqual([]);
  });

  it("leave the code editor as it is", async () => {
    const read = async () => ({ success: true, path: "/project/run.ts", text: "let a = 1;" });
    vi.stubGlobal("draggy", { files: { read, onChanged: () => () => {} } });
    render(<Canvas workspaceId="w1" path="/project/run.ts" t={(key) => key} onClose={() => {}} />);
    expect(press(await screen.findByLabelText("run.ts"), "z")).toBe(true);
    expect(ran()).toEqual([]);
  });
});

it.each(Object.entries(OTHERS))("%s keeps its own undo keys", (_name, agent) => {
  start(agent);
  render(<input aria-label="name" />);
  expect(press(screen.getByLabelText("name"), "z")).toBe(true);
  expect(ran()).toEqual([]);
});
