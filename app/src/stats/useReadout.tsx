import { useCallback, useState } from "react";
import { Floating } from "./Readout";
import type React from "react";

/** One readout for every chart on the page: it follows the pointer and stays inside the window. */
export interface ReadoutApi {
  /** The hovered mark's key, so its chart can keep it at full strength and step the rest back. */
  hot: string | null;
  show: (event: React.MouseEvent, key: string, content: React.ReactNode) => void;
  hide: () => void;
}

export function useReadout(): { api: ReadoutApi; element: React.ReactNode } {
  const [state, setState] = useState<{ key: string; x: number; y: number; content: React.ReactNode } | null>(null);
  const show = useCallback((event: React.MouseEvent, key: string, content: React.ReactNode) => {
    setState({ key, x: event.clientX, y: event.clientY, content });
  }, []);
  const hide = useCallback(() => setState(null), []);
  return {
    api: { hot: state?.key ?? null, show, hide },
    element: state ? <Floating x={state.x} y={state.y}>{state.content}</Floating> : null,
  };
}
