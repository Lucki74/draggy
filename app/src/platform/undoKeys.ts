import { composing, letterKey } from "../ui/shortcuts";

/** WebKitGTK, which draws the Linux app, can undo but has no key for it. WebView2, Chrome and macOS have their own. */
function hasNoUndoKeys(agent: string): boolean {
  return /X11/.test(agent) && /AppleWebKit/.test(agent) && !/Chrome/.test(agent);
}

function commandFor(event: KeyboardEvent): "undo" | "redo" | null {
  if (!event.ctrlKey || event.altKey || event.metaKey || composing(event)) return null;
  const letter = letterKey(event);
  if (letter === "z") return event.shiftKey ? "redo" : "undo";
  return letter === "y" && !event.shiftKey ? "redo" : null;
}

const isField = (target: EventTarget | null) => target instanceof HTMLInputElement || target instanceof HTMLTextAreaElement;

const OPPOSITE = { undo: "redo", redo: "undo" } as const;

/** Far more steps than anyone leaves behind in a closed dialog, so the search below always ends. */
const MOST_STEPS = 1000;

/** WebKitGTK keeps one history for the whole window. A step of another field, which may be hidden, is refused
 * and put back, so it can still be undone there. */
function runIn(field: Element, command: "undo" | "redo"): void {
  const step: { target: EventTarget | null } = { target: null };
  const onStep = (event: InputEvent) => {
    if (!event.inputType.startsWith("history")) return;
    step.target = event.target;
    if (event.target !== field) event.preventDefault();
  };
  document.addEventListener("beforeinput", onStep, true);
  // Steps of a field that has left the page change nothing and send no event here, so they are passed over.
  for (let left = MOST_STEPS; left > 0 && document.execCommand(command) && !step.target; left--);
  if (step.target && step.target !== field) document.execCommand(OPPOSITE[command]);
  document.removeEventListener("beforeinput", onStep, true);
}

/** Lets Ctrl+Z, Ctrl+Shift+Z and Ctrl+Y work in the app's text fields on Linux. A field that took the key itself keeps it. */
export function undoByKey(target: Window = window): () => void {
  if (!hasNoUndoKeys(target.navigator.userAgent)) return () => {};
  const onKeyDown = (event: KeyboardEvent) => {
    // Beside the message box the press has just moved the focus into it.
    const field = isField(event.target) ? event.target : document.activeElement;
    if (event.defaultPrevented || !isField(field)) return;
    const command = commandFor(event);
    // The terminal gives these keys to its shell.
    if (!command || field.closest(".xterm")) return;
    // Should a later WebKitGTK learn these keys, this keeps it from undoing a second time.
    event.preventDefault();
    runIn(field, command);
  };
  target.addEventListener("keydown", onKeyDown);
  return () => target.removeEventListener("keydown", onKeyDown);
}
