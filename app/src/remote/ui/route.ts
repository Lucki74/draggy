import { useCallback, useEffect, useState } from "react";
import type { AppMode } from "../../app/modes";

export type Tab = AppMode | "models" | "extensions";

export interface Route {
  tab: Tab;
  /** A chat being read, or one about to start when it has no id yet. */
  open: { chatId: string | null; workspaceId: string } | null;
}

const HOME: Route = { tab: "chat", open: null };

const stored = (): Route => (history.state as { draggy?: Route } | null)?.draggy ?? HOME;

/** Where the person is, kept in the browser's history so the phone's own back gesture leaves a chat. */
export function useRoute() {
  const [route, setRoute] = useState(stored);

  useEffect(() => {
    const onBack = () => setRoute(stored());
    window.addEventListener("popstate", onBack);
    return () => window.removeEventListener("popstate", onBack);
  }, []);

  const go = useCallback((next: Route, how: "push" | "replace") => {
    if (how === "push") history.pushState({ draggy: next, inside: true }, "");
    // Another tab's list is not one step back, so leaving a chat there must not use the history.
    else history.replaceState({ draggy: next, inside: stored().tab === next.tab && Boolean(history.state?.inside) }, "");
    setRoute(next);
  }, []);

  /** Back to the list, by the same history step the phone's gesture takes when there is one. */
  const leave = useCallback(() => {
    if ((history.state as { inside?: boolean } | null)?.inside) history.back();
    else go({ ...stored(), open: null }, "replace");
  }, [go]);

  return { route, go, leave };
}
