import { useCallback, useEffect, useState } from "react";
import type { AppMode } from "../../app/modes";
import type { RemoteConnection, RemoteRoute } from "./connection";

export type Tab = AppMode | "models" | "extensions";
export type Route = RemoteRoute;

const HOME: Route = { tab: "chat", open: null };

const stored = (bridge?: RemoteConnection["route"]): Route => bridge?.current() ?? (history.state as { draggy?: Route } | null)?.draggy ?? HOME;

/** Where the person is, kept in the browser's history so the phone's own back gesture leaves a chat. */
export function useRoute(bridge?: RemoteConnection["route"]) {
  const [route, setRoute] = useState(() => stored(bridge));

  useEffect(() => {
    const onBack = () => setRoute(stored(bridge));
    if (bridge) return bridge.subscribe(onBack);
    window.addEventListener("popstate", onBack);
    return () => window.removeEventListener("popstate", onBack);
  }, [bridge]);

  const go = useCallback(
    (next: Route, how: "push" | "replace") => {
      if (bridge) {
        bridge.go(next, how);
      } else if (how === "push") {
        history.pushState({ draggy: next, inside: true }, "");
      } else {
        // Another tab's list is not one step back, so leaving a chat there must not use the history.
        history.replaceState({ draggy: next, inside: stored().tab === next.tab && Boolean(history.state?.inside) }, "");
      }
      setRoute(next);
    },
    [bridge],
  );

  /** Back to the list, by the same history step the phone's gesture takes when there is one. */
  const leave = useCallback(() => {
    const inside = bridge ? bridge.inside() : Boolean((history.state as { inside?: boolean } | null)?.inside);
    if (inside) {
      if (bridge) bridge.back();
      else history.back();
    } else {
      go({ ...stored(bridge), open: null }, "replace");
    }
  }, [bridge, go]);

  return { route, go, leave };
}
