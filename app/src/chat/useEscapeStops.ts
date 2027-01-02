import { useEffect, useEffectEvent } from "react";
import { escapeIsFree } from "../ui/overlays";

/** Escape stops the reply, as the Stop button says. */
export function useEscapeStops(isGenerating: boolean, onStop: () => void) {
  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    // An open menu, image or settings page takes Escape first, even when its listener runs after this one.
    if (event.key === "Escape" && isGenerating && escapeIsFree(event)) onStop();
  });
  useEffect(() => {
    const listen = (event: KeyboardEvent) => onKeyDown(event);
    document.addEventListener("keydown", listen);
    return () => document.removeEventListener("keydown", listen);
  }, []);
}
