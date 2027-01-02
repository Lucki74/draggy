/** The insert command takes longer the more lines there are, those already in the field included: 5,000 took
 * up to 0.9 s in the Linux app. */
const MOST_UNDOABLE_LINES = 5000;

const asHtml = (text: string) => text.replaceAll("&", "&amp;").replaceAll("<", "&lt;").replaceAll(">", "&gt;");

/** Inserts as HTML, the way a real paste goes in. The insertText command takes 17 s for 2,000 lines in the Linux app. */
function insertByCommand(field: HTMLTextAreaElement, text: string): void {
  const start = field.selectionStart;
  const body = text.replace(/\n+$/, "");
  // HTML loses the line breaks at its end, so those go in first and the rest goes in front of them.
  if (body !== text) {
    document.execCommand("insertText", false, text.slice(body.length));
    field.setSelectionRange(start, start);
  }
  if (body) document.execCommand("insertHTML", false, asHtml(body));
}

/** Writes over the selection the way typing does. The browser's own command keeps undo working, which a value
 * set from code would empty, so only a text too long for it is set that way. */
export function replaceSelection(field: HTMLTextAreaElement, text: string): void {
  field.focus();
  const { value, selectionStart, selectionEnd } = field;
  const wanted = value.slice(0, selectionStart) + text + value.slice(selectionEnd);
  if (typeof document.execCommand === "function" && wanted.split("\n").length <= MOST_UNDOABLE_LINES) {
    if (text) insertByCommand(field, text);
    else document.execCommand("delete");
  }
  if (field.value !== wanted) {
    field.setRangeText(wanted, 0, field.value.length);
    field.dispatchEvent(new Event("input", { bubbles: true }));
  }
  const caret = selectionStart + text.length;
  field.setSelectionRange(caret, caret);
}
