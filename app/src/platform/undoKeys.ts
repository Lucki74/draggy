import { composing, letterKey } from "../ui/shortcuts";

/** WebKitGTK, which draws the Linux app, can undo but has no key for it. WebView2, Chrome and macOS have their own. */
function hasNoUndoKeys(agent: string): boolean {
  return /X11/.test(agent) && /AppleWebKit/.test(agent) && !/Chrome/.test(agent);
}

/** The terminal gives these keys to its shell, and the code editor of the files pane is left as it is. */
const KEEPS_ITS_KEYS = ".xterm, [data-code-editor]";

function commandFor(event: KeyboardEvent): "undo" | "redo" | null {
  if (!event.ctrlKey || event.altKey || event.metaKey || composing(event)) return null;
  const letter = letterKey(event);
  if (letter === "z") return event.shiftKey ? "redo" : "undo";
  return letter === "y" && !event.shiftKey ? "redo" : null;
}

/** Lets Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y work in the app's text fields on Linux. A field that took the key itself keeps it. */
export function undoByKey(target: Window = window): () => void {
  if (!hasNoUndoKeys(target.navigator.userAgent)) return () => {};
  const onKeyDown = (event: KeyboardEvent) => {
    const field = event.target;
    if (event.defaultPrevented || !(field instanceof HTMLInputElement || field instanceof HTMLTextAreaElement)) return;
    const command = commandFor(event);
    if (!command || field.closest(KEEPS_ITS_KEYS)) return;
    // Should a later WebKitGTK learn these keys, this keeps it from undoing a second time.
    event.preventDefault();
    document.execCommand(command);
  };
  target.addEventListener("keydown", onKeyDown);
  return () => target.removeEventListener("keydown", onKeyDown);
}
