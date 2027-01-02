import { useEffect, type RefObject } from "react";
import { inPlainView, isTyping } from "../ui/overlays";
import { composing, modHeld, onMac } from "../ui/shortcuts";

/** Whether the press writes a character, as Option on macOS and AltGr elsewhere also do. Space scrolls
 * the page or presses a button, so it never counts. */
export function writes(event: KeyboardEvent): boolean {
  if (event.key !== "Dead" && [...event.key.trim()].length !== 1) return false;
  if (event.metaKey) return false;
  return event.getModifierState("AltGraph") || (!event.ctrlKey && (!event.altKey || onMac()));
}

/** Mod+V, by key code, since a Cyrillic layout names the key "м". */
export const pastes = (event: KeyboardEvent): boolean => modHeld(event) && !event.altKey && event.keyCode === 86;

/** The keys that walk the focus from one control to the next. */
const WALKS = /^(Tab|Arrow.+|Home|End|F6)$/;

/** Follows which controls the user got to with the mouse. A click leaves the focus on a button nobody types
 * into, while one reached with the keyboard or a screen reader keeps its keys. */
function followFocus() {
  const clicked = new WeakSet<EventTarget>();
  let lastKey = "";
  const onKeyDown = (event: KeyboardEvent) => {
    lastKey = event.key;
  };
  // WebKit does not focus a clicked button, yet a menu it opened hands the focus to it on Escape.
  const onPointerDown = (event: PointerEvent) => event.composedPath().forEach((target) => clicked.add(target));
  // Asked when the focus arrives: the first key press turns the ring on for a clicked button too.
  const onFocus = () => {
    const focused = document.activeElement;
    if (!focused) return;
    if (!focused.matches(":focus-visible")) clicked.add(focused);
    else if (WALKS.test(lastKey)) clicked.delete(focused);
  };
  onFocus();
  window.addEventListener("keydown", onKeyDown, true);
  window.addEventListener("pointerdown", onPointerDown, true);
  document.addEventListener("focusin", onFocus);
  return {
    /** Whether no control holds the keys. */
    isFree(): boolean {
      const focused = document.activeElement;
      if (!focused || focused === document.body) return true;
      return !isTyping(focused) && (clicked.has(focused) || focused.matches("[data-region]"));
    },
    stop() {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("pointerdown", onPointerDown, true);
      document.removeEventListener("focusin", onFocus);
    },
  };
}

function focusAtEnd(field: HTMLTextAreaElement) {
  field.focus({ preventScroll: true });
  field.setSelectionRange(field.value.length, field.value.length);
}

/** Typing or pasting with nothing else focused goes to the end of this field. Moving the focus while the
 * key goes down is enough: the browser then writes the character there itself. */
export function useTypeAnywhere(fieldRef: RefObject<HTMLTextAreaElement | null>) {
  useEffect(() => {
    const focus = followFocus();
    const onKeyDown = (event: KeyboardEvent) => {
      // A held key repeats after the card it answered is gone, and must not start a message then.
      if (event.defaultPrevented || event.repeat || composing(event)) return;
      if (!writes(event) && !pastes(event)) return;
      const field = fieldRef.current;
      if (!field || field.disabled || !focus.isFree() || !inPlainView(field)) return;
      focusAtEnd(field);
    };
    // Added again on every press, so it runs after all other listeners and knows whether one took the key.
    const runLast = () => {
      window.removeEventListener("keydown", onKeyDown);
      window.addEventListener("keydown", onKeyDown);
    };
    window.addEventListener("keydown", runLast, true);
    return () => {
      focus.stop();
      window.removeEventListener("keydown", runLast, true);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [fieldRef]);
}

/** The box a message is written in. A queued message being changed has a field of its own in the same form. */
const CHAT_BOX = "textarea[data-chat-box]";

export const isChatBox = (element: Element): boolean => element.matches(CHAT_BOX);

/** Puts the caret in the chat box after another chat was asked for, once the screen with the box is drawn. */
export function focusChatBox() {
  requestAnimationFrame(() => {
    const field = document.querySelector<HTMLTextAreaElement>(CHAT_BOX);
    if (field && field !== document.activeElement && inPlainView(field)) focusAtEnd(field);
  });
}
