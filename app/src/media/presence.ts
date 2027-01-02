import { useEffect, useState } from "react";

/** After this a leaving viewer is gone. */
export const LEAVE_MS = 140;

/** Whether movement should be left out. Without a way to ask, such as in tests, it is. */
export const prefersStill = () =>
    typeof window === "undefined" || (window.matchMedia?.("(prefers-reduced-motion: reduce)").matches ?? true);

/** Keeps a closed layer on screen while it leaves. Focus and keys belong to `open`, never to `present`. */
export function usePresence(open: boolean): { present: boolean; leaving: boolean } {
    const [shown, setShown] = useState(open);
    if (open && !shown) setShown(true);

    useEffect(() => {
        if (open || !shown) return;
        const timer = setTimeout(() => setShown(false), LEAVE_MS);
        return () => clearTimeout(timer);
    }, [open, shown]);

    const leaving = !open && shown && !prefersStill();
    return { present: open || leaving, leaving };
}
