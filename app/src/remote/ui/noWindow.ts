import type { ReactNode } from "react";

/** Stands in for `app/windowChrome` and `app/WindowControls` in this bundle: the browser owns the window and its buttons. */
export const NATIVE_CONTROLS = false;
export const TITLE_BAR_HEIGHT = "h-10 border-b border-rule";
export const SIDEBAR_SURFACE = "bg-surface-canvas";
export const SIDEBAR_EDGE = "border-e";
export const TITLE_IN_TOP_ROW = true;
export const TITLE_BAR_END = "pe-3";
export const useTitleBarStart = (): string => "ps-3";

export function WindowControls(): null {
  return null;
}

/** The frame around a screen of its own, which here needs no bar to move or close a window by. */
export const WindowFrame = ({ children }: { children: ReactNode }): ReactNode => children;
