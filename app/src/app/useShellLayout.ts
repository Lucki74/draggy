import { useCallback, useState } from "react";

const TREE_WIDTH = 224;
const MIN_SIDE_WIDTH = 280;
const CHAT_WIDTH_BESIDE_TREE = 460;
const CHAT_MIN_WIDTH = 420;
const MIN_PANE_WIDTH = 260;

export interface ShellLayoutOptions {
    canvasPath: string | null;
    initialRightPaneWidth?: number;
    onRightPaneWidthChange?: (width: number) => void;
}

/* Manages panel sizing, column constraints and drag resizing handlers. */
export function useShellLayout({
    canvasPath,
    initialRightPaneWidth,
    onRightPaneWidthChange,
}: ShellLayoutOptions) {
    const [treeOpen, setTreeOpen] = useState(true);
    const [workAreaWidth, setWorkAreaWidth] = useState(Infinity);
    const [treeWidth, setTreeWidth] = useState(TREE_WIDTH);
    const [rightPaneWidth, setRightPaneWidth] = useState(initialRightPaneWidth ?? 500);

    const observeWorkArea = useCallback((area: HTMLDivElement | null) => {
        if (!area || typeof ResizeObserver === "undefined") return;
        const observer = new ResizeObserver(([entry]) => setWorkAreaWidth(Math.round(entry.contentRect.width)));
        observer.observe(area);
        return () => observer.disconnect();
    }, []);

    const startResizeTree = useCallback((e: React.MouseEvent) => {
        e.preventDefault();
        const startX = e.clientX;
        const startW = treeWidth;
        // The chat beside the tree keeps its 340px minimum, so the tree never pushes it off the window.
        const maxW = Math.max(startW, Math.min(480, workAreaWidth - 340));
        const onMouseMove = (moveEvent: MouseEvent) => {
            const delta = moveEvent.clientX - startX;
            setTreeWidth(Math.max(160, Math.min(maxW, startW + delta)));
        };
        const onMouseUp = () => {
            window.removeEventListener("mousemove", onMouseMove);
            window.removeEventListener("mouseup", onMouseUp);
        };
        window.addEventListener("mousemove", onMouseMove);
        window.addEventListener("mouseup", onMouseUp);
    }, [treeWidth, workAreaWidth]);

    // Window width only: the dock itself shrinks the work area, so using that would flip the dock to an overlay mid-drag.
    const isNarrow = typeof window !== "undefined" && window.innerWidth < 1100;
    const treeFits = workAreaWidth >= TREE_WIDTH + CHAT_WIDTH_BESIDE_TREE + (!isNarrow && canvasPath ? MIN_SIDE_WIDTH : 0);
    // The work area holds both the chat and the docked pane. The pane floats only when even its minimum would squeeze the chat.
    const dockOverlay = isNarrow || workAreaWidth - MIN_PANE_WIDTH < CHAT_MIN_WIDTH;
    // A docked pane gives way to the chat, as when the window shrinks after a wide drag.
    const paneWidth = dockOverlay
        ? rightPaneWidth
        : Math.max(MIN_PANE_WIDTH, Math.min(rightPaneWidth, workAreaWidth - CHAT_MIN_WIDTH));

    // The pane grows only into room the chat can give up, never past the window's edge.
    const paneRoom = Math.min(typeof window === "undefined" ? Infinity : window.innerWidth, workAreaWidth) - CHAT_MIN_WIDTH;
    const maxPaneWidth = Math.max(dockOverlay ? paneWidth : MIN_PANE_WIDTH, MIN_PANE_WIDTH, paneRoom);

    const resizeRightPane = useCallback((width: number) => {
        setRightPaneWidth(width);
        onRightPaneWidthChange?.(width);
    }, [onRightPaneWidthChange]);

    const startResizeRightPane = useCallback((e: React.PointerEvent) => {
        e.preventDefault();
        // Capture keeps the drag alive over the chat, a browser pane or anything else under the cursor.
        e.currentTarget.setPointerCapture?.(e.pointerId);
        document.body.style.userSelect = "none";
        document.body.style.cursor = "col-resize";
        const startX = e.clientX;
        const startW = paneWidth;
        let lastWidth = startW;
        const onMouseMove = (moveEvent: PointerEvent) => {
            const delta = startX - moveEvent.clientX;
            lastWidth = Math.max(MIN_PANE_WIDTH, Math.min(maxPaneWidth, startW + delta));
            setRightPaneWidth(lastWidth);
        };
        const onMouseUp = () => {
            document.body.style.userSelect = "";
            document.body.style.cursor = "";
            window.removeEventListener("pointercancel", onMouseUp);
            window.removeEventListener("pointermove", onMouseMove);
            window.removeEventListener("pointerup", onMouseUp);
            onRightPaneWidthChange?.(lastWidth);
        };
        window.addEventListener("pointermove", onMouseMove);
        window.addEventListener("pointerup", onMouseUp);
        window.addEventListener("pointercancel", onMouseUp);
    }, [paneWidth, maxPaneWidth, onRightPaneWidthChange]);

    return {
        treeOpen,
        setTreeOpen,
        treeFits,
        treeWidth,
        rightPaneWidth: paneWidth,
        dockOverlay,
        observeWorkArea,
        startResizeTree,
        paneResize: { min: MIN_PANE_WIDTH, max: maxPaneWidth, onStart: startResizeRightPane, onResize: resizeRightPane },
    };
}

