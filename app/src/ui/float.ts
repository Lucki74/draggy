import React, { useEffect, useLayoutEffect, useRef, useState } from "react";
import { registerOverlay } from "./overlays";

export type PopoverAlign = "start" | "end";
export type PopoverSide = "bottom" | "top";

/** Closes a floating layer on Escape or on a pointer press outside `refs`. Escape is stopped here so
 * only the innermost open layer closes. */
export function useDismiss(
    open: boolean,
    refs: React.RefObject<HTMLElement | null>[],
    onDismiss: (reason: "escape" | "outside") => void,
) {
    const latest = useRef(onDismiss);
    useEffect(() => {
        latest.current = onDismiss;
    });

    useEffect(() => {
        if (!open) return;
        // The last ref is the floating panel itself; the ones before it are what anchors it.
        const panel = refs[refs.length - 1];
        const unregister = registerOverlay(() => panel?.current?.getBoundingClientRect() ?? null);
        const onPointer = (event: PointerEvent) => {
            const target = event.target as Node;
            if (refs.some((ref) => ref.current?.contains(target))) return;
            latest.current("outside");
        };
        const onKey = (event: KeyboardEvent) => {
            if (event.key !== "Escape") return;
            event.stopPropagation();
            latest.current("escape");
        };
        document.addEventListener("pointerdown", onPointer, true);
        document.addEventListener("keydown", onKey, true);
        return () => {
            unregister();
            document.removeEventListener("pointerdown", onPointer, true);
            document.removeEventListener("keydown", onKey, true);
        };
        // The refs array is rebuilt every render; its members are stable.
        // eslint-disable-next-line react-hooks/exhaustive-deps
    }, [open]);
}

export const FLOAT_CLASSES =
    "absolute z-50 min-w-44 rounded-sm bg-surface-base shadow-elev-1 text-[0.8125rem] text-text-primary float-in";

export function floatPosition(align: PopoverAlign, side: PopoverSide) {
    return `${align === "end" ? "end-0" : "start-0"} ${side === "top" ? "bottom-full mb-1.5" : "top-full mt-1.5"}`;
}


export interface Box {
    top: number;
    bottom: number;
    left: number;
    right: number;
}

const GAP = 6;
const MARGIN = 8;

/** Where a fixed menu goes in the window: under its anchor when the whole menu fits there, else
 * above, else shifted to fit. It scrolls only when the window is shorter than the menu. */
export function placeInWindow(anchor: Box, size: { width: number; height: number }, view: { width: number; height: number }, align: PopoverAlign) {
    const maxHeight = view.height - 2 * MARGIN;
    const height = Math.min(size.height, maxHeight);
    let top = anchor.bottom + GAP;
    if (top + height > view.height - MARGIN) top = anchor.top - GAP - height;
    top = Math.max(MARGIN, Math.min(top, view.height - MARGIN - height));
    const wanted = align === "end" ? anchor.right - size.width : anchor.left;
    const left = Math.max(MARGIN, Math.min(wanted, view.width - MARGIN - size.width));
    return { top, left, maxHeight };
}

const windowWidth = () => window.innerWidth;

/** Keeps an open fixed panel beside its anchor while the page scrolls or resizes. Null until it is measured.
 * `rightEdge` stops it short of the window's edge; pass the same function on every render. */
export function usePlaceInWindow(
    open: boolean,
    anchorRef: React.RefObject<HTMLElement | null>,
    panelRef: React.RefObject<HTMLElement | null>,
    align: PopoverAlign = "start",
    rightEdge: (anchor: HTMLElement) => number = windowWidth,
) {
    const [place, setPlace] = useState<ReturnType<typeof placeInWindow> | null>(null);
    useLayoutEffect(() => {
        if (!open) return;
        const measure = (event?: Event) => {
            const anchor = anchorRef.current;
            const panel = panelRef.current;
            // A resize comes from the window, which is no node and which contains() refuses.
            if (!anchor || !panel || (event?.target instanceof Node && panel.contains(event.target))) return;
            setPlace(placeInWindow(anchor.getBoundingClientRect(), { width: panel.offsetWidth, height: panel.scrollHeight }, { width: rightEdge(anchor), height: window.innerHeight }, align));
        };
        measure();
        window.addEventListener("resize", measure);
        // A phone's keyboard moves the anchor without resizing the window.
        window.visualViewport?.addEventListener("resize", measure);
        window.addEventListener("scroll", measure, true);
        return () => {
            setPlace(null);
            window.removeEventListener("resize", measure);
            window.visualViewport?.removeEventListener("resize", measure);
            window.removeEventListener("scroll", measure, true);
        };
    }, [open, anchorRef, panelRef, align, rightEdge]);
    return place;
}
