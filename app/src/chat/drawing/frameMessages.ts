/** What a drawing with scripts may tell the app. The page can send any of this itself, so nothing here may do more than
 * change its height or show a line below it. */

export interface Trouble {
  /** The error of the page's script. */
  text: string;
  /** The page was stopped because it never paused. */
  isSlow: boolean;
  /** The page wanted to make code from text that may not become code. */
  isRefused: boolean;
}

/** `ready`: the page is laid out and its scripts have run. `started`: it shows what the draft showed, and moves on from
 * there. `touched`: someone uses it. */
export type FrameMessage = { type: "resize"; height: number } | { type: "ready" | "started" | "touched" } | ({ type: "trouble" } & Trouble);

const MAX_TEXT = 300;

/** Reads a message of a drawing, or rejects it. Nothing here trusts its shape. */
export function readFrameMessage(data: unknown): FrameMessage | null {
  if (!data || typeof data !== "object") return null;
  const message = data as Record<string, unknown>;
  if (message.type === "resize") {
    const { height } = message;
    return typeof height === "number" && Number.isFinite(height) && height > 0 ? { type: "resize", height } : null;
  }
  if (message.type === "ready" || message.type === "started" || message.type === "touched") return { type: message.type };
  if (message.type !== "trouble") return null;
  const text = typeof message.text === "string" ? message.text.replace(/\s+/g, " ").trim().slice(0, MAX_TEXT) : "";
  return { type: "trouble", text, isSlow: message.isSlow === true, isRefused: message.isRefused === true };
}
