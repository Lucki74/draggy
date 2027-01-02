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

type Command = "undo" | "redo";

/** WebKitGTK's history as measured with real keys: one for the whole window, which keeps the steps of a field
 * that has left the page and moves a refused step to the other side. */
const history: Record<Command, Element[]> = { undo: [], redo: [] };
let edits: string[] = [];

function execCommand(command: string): boolean {
  const from = command as Command;
  const field = history[from].pop();
  if (!field) return false;
  history[from === "undo" ? "redo" : "undo"].push(field);
  const step = new InputEvent("beforeinput", { inputType: `history${from}`, bubbles: true, cancelable: true });
  if (field.dispatchEvent(step) && field.isConnected) edits.push(`${from} ${field.getAttribute("aria-label")}`);
  return true;
}

let stop = () => {};

function start(agent: string) {
  vi.spyOn(window.navigator, "userAgent", "get").mockReturnValue(agent);
  stop = undoByKey();
}

beforeEach(() => {
  document.execCommand = execCommand;
});
afterEach(() => {
  stop();
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  history.undo = [];
  history.redo = [];
  edits = [];
  delete (document as Partial<Document>).execCommand;
});

/** False when the press was taken, so the web view does nothing of its own with it. */
const press = (field: Element, key: string, extra: object = {}) =>
  fireEvent.keyDown(field, { key, code: `Key${key.toUpperCase()}`, ctrlKey: true, ...extra });
const field = (name: string) => screen.getByLabelText(name);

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
    for (const name of ["name", "message"]) {
      history[command as Command] = [field(name)];
      expect(press(field(name), key, extra)).toBe(false);
    }
    expect(edits).toEqual([`${command} name`, `${command} message`]);
  });

  it("stay out of other keys, and of a word an IME is composing", () => {
    render(<input aria-label="name" />);
    const name = field("name");
    history.undo = [name];
    history.redo = [name];
    press(name, "z", { ctrlKey: false });
    press(name, "z", { altKey: true });
    press(name, "y", { shiftKey: true });
    press(name, "a");
    press(name, "z", { isComposing: true });
    expect(edits).toEqual([]);
  });

  it("leave a key alone that the field has already used", () => {
    render(<input aria-label="name" onKeyDown={(event) => event.preventDefault()} />);
    history.undo = [field("name")];
    press(field("name"), "z");
    expect(edits).toEqual([]);
  });

  it("follow the focus when the press moved it from a button into a field", () => {
    render(<><textarea aria-label="message" /><button aria-label="web" onKeyDown={() => field("message").focus()} /><button aria-label="other" /></>);
    history.undo = [field("message")];
    field("web").focus();
    expect(press(field("web"), "z")).toBe(false);
    expect(edits).toEqual(["undo message"]);
    history.undo = [field("message")];
    field("other").focus();
    expect(press(field("other"), "z")).toBe(true);
    expect(edits).toEqual(["undo message"]);
  });

  it("go to the terminal and the page of the browser pane as before", () => {
    render(
      <>
        <div className="xterm"><textarea aria-label="shell" /></div>
        <div role="application" aria-label="page" tabIndex={0} />
      </>,
    );
    history.undo = [field("shell")];
    for (const name of ["shell", "page"]) expect(press(field(name), "z")).toBe(true);
    expect(edits).toEqual([]);
  });

  it("work in the code editor", async () => {
    const read = async () => ({ success: true, path: "/project/run.ts", text: "let a = 1;" });
    vi.stubGlobal("draggy", { files: { read, onChanged: () => () => {} } });
    render(<Canvas workspaceId="w1" path="/project/run.ts" t={(key) => key} onClose={() => {}} />);
    const editor = await screen.findByLabelText("run.ts");
    history.undo = [editor];
    press(editor, "z");
    expect(edits).toEqual(["undo run.ts"]);
  });

  it("never change another field, which may be out of sight, and leave its edit to be undone there", () => {
    render(<><input aria-label="search" /><div hidden><textarea aria-label="file" /></div></>);
    history.undo = [field("search"), field("file")];
    press(field("search"), "z");
    press(field("search"), "z");
    expect(edits).toEqual([]);
    press(field("file"), "z");
    press(field("search"), "z");
    press(field("search"), "z", { shiftKey: true });
    press(field("search"), "z", { shiftKey: true });
    press(field("file"), "z", { shiftKey: true });
    expect(edits).toEqual(["undo file", "undo search", "redo search", "redo file"]);
  });

  it("pass over the edits of a field that is gone", () => {
    const { rerender } = render(<><input aria-label="message" /><input aria-label="new name" /></>);
    history.undo = [field("message"), field("new name"), field("new name"), field("new name")];
    rerender(<input aria-label="message" />);
    press(field("message"), "z");
    expect(edits).toEqual(["undo message"]);
    press(field("message"), "z");
    press(field("message"), "z", { shiftKey: true });
    expect(edits).toEqual(["undo message", "redo message"]);
  });
});

it.each(Object.entries(OTHERS))("%s keeps its own undo keys", (_name, agent) => {
  start(agent);
  render(<input aria-label="name" />);
  history.undo = [field("name")];
  expect(press(field("name"), "z")).toBe(true);
  expect(edits).toEqual([]);
});
