import type { Terminal } from "@xterm/xterm";
import { logSwallow } from "../logger";
import { letterKey, onMac } from "../ui/shortcuts";
import { copyText } from "../utils";

/** One xterm instance on a container. Kept apart from the pane so the pane can be tested with this
 * module replaced. */

export interface TerminalView {
  write: (data: string) => void;
  focus: () => void;
  /** Fits to the container and returns the new size, or null when it has no size yet. */
  fit: () => { cols: number; rows: number } | null;
  size: () => { cols: number; rows: number };
  selection: () => string;
  /** The line the cursor is on, from its first column. */
  cursorLine: () => string;
  dispose: () => void;
}

export interface TerminalViewOptions {
  onInput: (data: string) => void;
  /** Only addresses with these schemes are followed. */
  onLink: (uri: string) => void;
  fontSize?: number;
}

const LINK_SCHEMES = /^https?:\/\//i;

export async function createTerminalView(container: HTMLElement, options: TerminalViewOptions): Promise<TerminalView> {
  const [{ Terminal: XTerm }, { FitAddon }] = await Promise.all([
    import("@xterm/xterm"),
    import("@xterm/addon-fit"),
    import("@xterm/xterm/css/xterm.css"),
  ]);
  const fitAddon = new FitAddon();
  // xterm takes pixels, so 13 is scaled by the root size the text size setting sets.
  const fontSize = () => options.fontSize ?? Math.round((13 * parseFloat(getComputedStyle(document.documentElement).fontSize)) / 16);
  const terminal: Terminal = new XTerm({
    cursorBlink: true,
    scrollback: 5000,
    fontFamily: '"JetBrains Mono Variable", Consolas, monospace',
    fontSize: fontSize(),
    allowProposedApi: false,
    linkHandler: {
      activate: (_event, uri) => {
        if (LINK_SCHEMES.test(uri)) options.onLink(uri);
      },
    },
  });
  terminal.loadAddon(fitAddon);
  terminal.open(container);

  terminal.attachCustomKeyEventHandler((event) => {
    // Only a person's keys reach the shell. A script that dispatches a key event is not one.
    if (!event.isTrusted) return false;
    // Ctrl+C belongs to the shell, so copying takes Shift with it, as in other terminals. A Mac has Command for it.
    if (onMac() || !event.ctrlKey || !event.shiftKey || event.altKey || letterKey(event) !== "c" || !terminal.hasSelection()) return true;
    event.preventDefault();
    if (event.type === "keydown") void copyText(terminal.getSelection());
    return false;
  });
  terminal.onData((data) => options.onInput(data));

  return {
    write: (data) => terminal.write(data),
    focus: () => terminal.focus(),
    fit: () => {
      try {
        // A text size change resizes the pane, so the fit that follows takes the new size.
        terminal.options.fontSize = fontSize();
        fitAddon.fit();
        return terminal.cols > 0 && terminal.rows > 0 ? { cols: terminal.cols, rows: terminal.rows } : null;
      } catch (error) {
        logSwallow("terminal", error, "the container has no size while hidden");
        return null;
      }
    },
    size: () => ({ cols: terminal.cols, rows: terminal.rows }),
    selection: () => terminal.getSelection(),
    cursorLine: () => {
      const buffer = terminal.buffer.active;
      let row = buffer.baseY + buffer.cursorY;
      let text = buffer.getLine(row)?.translateToString() ?? "";
      while (buffer.getLine(row)?.isWrapped) text = (buffer.getLine(--row)?.translateToString() ?? "") + text;
      return text;
    },
    dispose: () => terminal.dispose(),
  };
}
