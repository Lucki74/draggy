import { useEffect, useState } from "react";

/** A request appears where the user was typing or clicking a moment ago. It takes no key and no press until it has
 * been there, and the keyboard has been still, for this long. */
const SETTLE_MS = 500;

/** Whether the request with this id may be answered yet. */
export function useSettled(id: string): boolean {
  const [settledId, setSettledId] = useState<string | null>(null);
  const settled = settledId === id;

  useEffect(() => {
    if (settled) return;
    let timer = window.setTimeout(() => setSettledId(id), SETTLE_MS);
    const wait = () => {
      window.clearTimeout(timer);
      timer = window.setTimeout(() => setSettledId(id), SETTLE_MS);
    };
    window.addEventListener("keydown", wait, true);
    return () => {
      window.clearTimeout(timer);
      window.removeEventListener("keydown", wait, true);
    };
  }, [id, settled]);

  return settled;
}
