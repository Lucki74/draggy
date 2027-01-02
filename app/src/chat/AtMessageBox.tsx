import { useContext, useEffect, useRef, type ReactNode } from "react";
import { Icon } from "../ui";
import { isTyping, underLayer } from "../ui/overlays";
import { AskPlaceContext } from "./askPlace";
import { RailContext } from "./railContext";
import { useSettled } from "./useSettled";

/** A request in the place of the message box. */
export function AtMessageBox({ id, children }: { id: string; children: ReactNode }) {
  const settled = useSettled(id);
  const box = useRef<HTMLDivElement>(null);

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
