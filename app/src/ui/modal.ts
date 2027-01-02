import React, { useEffect, useRef } from "react";
import { registerOverlay, topModal, wholeWindow } from "./overlays";
import { composing, isTab } from "./shortcuts";

const FOCUSABLE = 'button:not([disabled]), [href], input:not([disabled]), select:not([disabled]), textarea:not([disabled]), video[controls], audio[controls], [tabindex]:not([tabindex="-1"])';

/** The keyboard side of a modal layer. Focus moves into the box, Tab stays inside, Escape closes, and
 * focus goes to `returnTo`, or back to whatever had it before. */
export function useModal(
    open: boolean,
    boxRef: React.RefObject<HTMLElement | null>,
    onClose: () => void,
    returnTo?: React.RefObject<HTMLElement | null>,
) {
    const latestClose = useRef(onClose);
    useEffect(() => {
        latestClose.current = onClose;
    });

    useEffect(() => {
        if (!open) return;
        const backTo = returnTo?.current ?? (document.activeElement as HTMLElement | null);
        const box = boxRef.current;
        const first = box?.querySelector<HTMLElement>("[data-autofocus]") ?? box?.querySelector<HTMLElement>(FOCUSABLE);
        (first ?? box)?.focus();
        const unregister = registerOverlay(wholeWindow, () => boxRef.current);

        const onKey = (event: KeyboardEvent) => {
            // With one dialog on another, the keys belong to the one on top.
            if (topModal() !== box) return;
            if (event.key === "Escape") {
                // An IME takes Escape to drop its candidate, not to close what is being typed into.
                if (composing(event)) return;
                event.stopPropagation();
                latestClose.current();
                return;
            }
            if (!isTab(event) || !box) return;
            const nodes = Array.from(box.querySelectorAll<HTMLElement>(FOCUSABLE)).filter((node) => node.tabIndex >= 0);
            if (!nodes.length) return;
            const head = nodes[0];
            const tail = nodes[nodes.length - 1];
            // Focus falls to the page when the focused button goes away or is switched off, so Tab brings it back in.
            const outside = !box.contains(document.activeElement) || document.activeElement === box;
            // What takes the first focus may itself be no stop, and going back from it would leave the box.
            const first = !outside && Boolean(head.compareDocumentPosition(document.activeElement!) & Node.DOCUMENT_POSITION_PRECEDING);
            if (event.shiftKey && (outside || first || document.activeElement === head)) {
                event.preventDefault();
                tail.focus();
            } else if (!event.shiftKey && (outside || document.activeElement === tail)) {
                event.preventDefault();
                head.focus();
            }
        };
        document.addEventListener("keydown", onKey, true);
        return () => {
            unregister();
            document.removeEventListener("keydown", onKey, true);
            backTo?.focus?.();
        };
    }, [open, boxRef, returnTo]);
}
