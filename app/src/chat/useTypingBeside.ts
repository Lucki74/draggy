import { useEffect, useEffectEvent, useRef, type RefObject } from "react";
import { flushSync } from "react-dom";
import { isTyping, underLayer } from "../ui/overlays";
import { composing } from "../ui/shortcuts";
import { pastes, writes } from "./typeAnywhere";

const MESSAGE_BOX = "[data-region='composer'] form textarea";

/** While a question is `asked` in the place of the message box, typing is never lost: a letter goes into the
 * question's own field, or into the message box, brought back first when it is `away`. */
export function useTypingBeside(asked: boolean, away: boolean, screen: RefObject<HTMLElement | null>, bringBack: () => void) {
  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (event.defaultPrevented || event.repeat || composing(event)) return;
    if ((!writes(event) && !pastes(event)) || isTyping(event.target)) return;
    const place = screen.current?.querySelector("[data-ask-place]");
    if (!place || underLayer(place)) return;
    // With the box on screen, typing from anywhere but the card reaches it without this.
    if (!away && !place.contains(document.activeElement)) return;
    // A digit answers the card. Before the card takes any, it is the start of a message like every other key.
    if (/\d/.test(event.key) && !place.querySelector("[inert]")) return;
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
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [asked]);

  // The box takes the focus again when its place is free, unless something else has it.
  const wasAway = useRef(false);
  useEffect(() => {
    if (!away && wasAway.current && document.activeElement === document.body) screen.current?.querySelector<HTMLElement>(MESSAGE_BOX)?.focus({ preventScroll: true });
    wasAway.current = away;
  }, [away, screen]);
}
