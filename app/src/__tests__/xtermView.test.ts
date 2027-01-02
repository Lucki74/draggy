// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import { createTerminalView } from "../terminal/xtermView";
import { copyText } from "../utils";

type KeyHandler = (event: Partial<KeyboardEvent>) => boolean;
const terminal = vi.hoisted(() => ({ selected: "", onKey: (() => true) as KeyHandler }));

vi.mock("../utils", async (importOriginal) => ({ ...(await importOriginal<typeof import("../utils")>()), copyText: vi.fn(async () => true) }));
vi.mock("@xterm/xterm/css/xterm.css", () => ({}));
vi.mock("@xterm/addon-fit", () => ({ FitAddon: class {} }));
vi.mock("@xterm/xterm", () => ({
  Terminal: class {
    loadAddon = () => {};
    open = () => {};
    onData = () => {};
    hasSelection = () => terminal.selected !== "";
    getSelection = () => terminal.selected;
    attachCustomKeyEventHandler = (handler: KeyHandler) => (terminal.onKey = handler);
  },
}));

it("copies the selection with Ctrl+Shift+C and leaves every other key to the shell", async () => {
  await createTerminalView(document.createElement("div"), { onInput: () => {}, onLink: () => {} });
  const press = (over: Partial<KeyboardEvent> = {}) => {
    const event = { type: "keydown", key: "C", code: "KeyC", ctrlKey: true, shiftKey: true, isTrusted: true, preventDefault: vi.fn(), ...over };
    return { shell: terminal.onKey(event), event };
  };

  expect(press().shell).toBe(true);
  expect(copyText).not.toHaveBeenCalled();

  terminal.selected = "npm run dev";
  const copied = press();
  expect(copied.shell).toBe(false);
  expect(copied.event.preventDefault).toHaveBeenCalledOnce();
  expect(copyText).toHaveBeenCalledExactlyOnceWith("npm run dev");

  expect(press({ key: "c", shiftKey: false }).shell).toBe(true);
  expect(press({ isTrusted: false }).shell).toBe(false);
  expect(copyText).toHaveBeenCalledOnce();
});
