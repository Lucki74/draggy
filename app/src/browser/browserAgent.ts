import { useEffect, useState } from "react";
import type { BrowserAgentState } from "../types";

export const IDLE_AGENT: BrowserAgentState = { active: false, step: null, mode: "idle" };

/** The most tabs the pane keeps, as `pane::MAX_TABS` in Rust. */
export const MAX_BROWSER_TABS = 8;

/** The step names main sends, mapped to their status line. Steps without one read as working. */
export const AGENT_STEP_KEYS: Record<string, string> = {
  navigating: "browserAgentNavigating",
  reading: "browserAgentReading",
  clicking: "browserAgentClicking",
  typing: "browserAgentTyping",
  pressing: "browserAgentPressing",
};

/** On Windows the agent's tab is a real view in the pane; elsewhere its Chrome has no window, so it shows as a picture. */
export function agentTabIsNative(): boolean {
  return typeof navigator !== "undefined" && /Windows/i.test(navigator.userAgent);
}

/** Follows what the agent is doing in the browser. Off while `enabled` is false. */
export function useBrowserAgent(enabled = true): BrowserAgentState {
  const [agent, setAgent] = useState<BrowserAgentState>(IDLE_AGENT);
  useEffect(() => {
    const api = window.draggy?.browserAgent;
    if (!enabled || !api) return;
    return api.onState(setAgent);
  }, [enabled]);
  return agent;
}

/** An address split for the bar: the host stands out and the rest is muted. */
export function splitAddress(url: string): { secure: boolean; host: string; rest: string } | null {
  try {
    const parsed = new URL(url);
    if (!/^https?:$/.test(parsed.protocol)) return null;
    return {
      secure: parsed.protocol === "https:",
      host: parsed.host,
      rest: `${parsed.pathname === "/" ? "" : parsed.pathname}${parsed.search}`,
    };
  } catch {
    return null;
  }
}

/** The host of an address, or empty when it has none. */
export function hostOf(url: string | undefined): string {
  return splitAddress(url ?? "")?.host ?? "";
}
