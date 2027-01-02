import { useContext, useEffect, useRef, useState, type ReactNode } from "react";
import { Icon } from "../ui";
import { isTyping, underLayer } from "../ui/overlays";
import { AskPlaceContext } from "./askPlace";
import { RailContext } from "./railContext";

/** The card appears where the user was typing or clicking a moment ago. It takes no key and no press until it has
 * been there, and the keyboard has been still, for this long. */
const SETTLE_MS = 500;

/** A request in the place of the message box. Needs a key per request, so each one settles anew. */
export function AtMessageBox({ children }: { children: ReactNode }) {
  const [settled, setSettled] = useState(false);
  const box = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let timer = window.setTimeout(() => setSettled(true), SETTLE_MS);
    const wait = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => setSettled(true), SETTLE_MS);
    };
    if (!settled) window.addEventListener("keydown", wait, true);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", wait, true);
    };
  }, [settled]);

  useEffect(() => {
    if (!settled || isTyping(document.activeElement) || underLayer(box.current)) return;
    box.current?.querySelector<HTMLElement>("[data-approval]")?.focus({ preventScroll: true });
  }, [settled]);

  return (
    <div
      ref={box}
      inert={!settled}
      className="ask-grow flex max-h-[max(60vh,min(24rem,100vh-6.5rem))] flex-col rounded-lg shadow-elev-1 [&>*]:mb-0 [&>*]:min-h-0 [&>*]:rounded-lg"
    >
      {children}
    </div>
  );
}

/** Where a request came up: a line about it while it is asked at the message box, else the card itself. */
export function AskedHere({ id, t, children }: { id: string; t: (key: string) => string; children: ReactNode }) {
  const at = useContext(AskPlaceContext)?.indexOf(id) ?? -1;
  const onRail = useContext(RailContext);
  if (at < 0) return children;
  return (
    <div className="rail-row flex min-h-6 items-center gap-[7px] text-[0.8125rem] text-text-tertiary">
      {!onRail && <Icon name={at === 0 ? "caret-down" : "clock"} size={16} className="flex-shrink-0" />}
      <span>{t(at === 0 ? "askWaiting" : "askInLine")}</span>
    </div>
  );
}
