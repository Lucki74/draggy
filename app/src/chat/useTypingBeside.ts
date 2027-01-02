import { useEffect, useEffectEvent, useLayoutEffect, useRef, useState, type RefObject } from "react";
import { flushSync } from "react-dom";
import { isTyping, underLayer } from "../ui/overlays";
import { composing } from "../ui/shortcuts";
import { pastes, writes } from "./typeAnywhere";

const MESSAGE_BOX = "[data-region='composer'] form textarea";
/** A question this soon after the last answer belongs to the same row of them, so a number answers it too. */
const SAME_ROW_MS = 5000;

/** While a question is `asked` in the place of the message box, typing is never lost: a letter goes into the
 * question's own field, or into the message box, brought back first when it is `away`. Returns whether a digit does too:
 * the box had the keys when it went away, and the person has not turned to the card since. */
export function useTypingBeside(asked: boolean, away: boolean, screen: RefObject<HTMLElement | null>, bringBack: () => void): boolean {
  const [digitsWrite, setDigitsWrite] = useState(false);
  // When the box last got the focus from here, until the person types or clicks anything.
  const handedBackAt = useRef(-SAME_ROW_MS);
  useEffect(() => {
    const used = () => {
      handedBackAt.current = -SAME_ROW_MS;
    };
    for (const type of ["keydown", "pointerdown"]) window.addEventListener(type, used, true);
    return () => {
      for (const type of ["keydown", "pointerdown"]) window.removeEventListener(type, used, true);
    };
  }, []);

  useLayoutEffect(() => {
    // Hidden a moment ago, the box still has the focus here.
    const hadKeys = screen.current?.querySelector("[data-region='composer']")?.contains(document.activeElement) ?? false;
    setDigitsWrite(away && hadKeys && performance.now() - handedBackAt.current >= SAME_ROW_MS);
  }, [away, screen]);

  useEffect(() => {
    const place = screen.current?.querySelector("[data-ask-place]");
    if (!digitsWrite || !place) return;
    const turned = (event: Event) => {
      // The card takes the focus by itself, which says nothing about the person. A press counts once it is over:
      // the numbers that then appear would move a button from under it.
      if (event.type === "click" || (event.target as Element).matches(":focus-visible:not([data-approval])")) setDigitsWrite(false);
    };
    for (const type of ["click", "focusin"]) place.addEventListener(type, turned);
    return () => {
      for (const type of ["click", "focusin"]) place.removeEventListener(type, turned);
    };
  }, [digitsWrite, screen]);

  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.defaultPrevented || event.repeat || composing(event)) return;
    if ((!writes(event) && !pastes(event)) || isTyping(event.target)) return;
    const place = screen.current?.querySelector("[data-ask-place]");
    if (!place || underLayer(place)) return;
    // With the box on screen, typing from anywhere but the card reaches it without this.
    if (!away && !place.contains(document.activeElement)) return;
    // A digit answers the card. Before the card takes any, it is the start of a message like every other key.
    if (/\d/.test(event.key) && !digitsWrite && !place.querySelector("[inert]")) return;
    let field = place.querySelector<HTMLTextAreaElement>("textarea");
    if (!field || field.closest("[inert]")) {
      if (away) flushSync(bringBack);
      field = screen.current!.querySelector<HTMLTextAreaElement>(MESSAGE_BOX);
    }
    // Focused while the key goes down, the field gets the character from the browser itself.
    field?.focus();
    field?.setSelectionRange(field.value.length, field.value.length);
  });

  useEffect(() => {
    if (!asked) return;
    // Ahead of the card while a digit is not its to take.
    window.addEventListener("keydown", onKeyDown, digitsWrite);
    return () => window.removeEventListener("keydown", onKeyDown, digitsWrite);
  }, [asked, digitsWrite]);

  // The box takes the focus again when its place is free, unless something else has it.
  const wasAway = useRef(false);
  useEffect(() => {
    if (!away && wasAway.current && document.activeElement === document.body) {
      screen.current?.querySelector<HTMLElement>(MESSAGE_BOX)?.focus({ preventScroll: true });
      handedBackAt.current = performance.now();
    }
    wasAway.current = away;
  }, [away, screen]);

  return digitsWrite;
}
