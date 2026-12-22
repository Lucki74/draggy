import type { ApprovalAnswer } from "../types";
import type { ApprovalRequest } from "../agent/agentLoop";
import { logSwallow } from "../logger";

/** The answer a device's button gives. Only one-time approval exists on a device: nothing is remembered. */
export function answerFor(allow: boolean): ApprovalAnswer {
  return allow ? "once" : "no";
}

/** The question shown above the Allow and Deny buttons on the device. */
export function approvalText(approval: ApprovalRequest, labels: { ask: string }): string {
  const target = approval.target ? `\n${approval.target.slice(0, 600)}` : "";
  return `${labels.ask} ${approval.tool}${target}\n${approval.reason}`.slice(0, 1500);
}

/** Which Draggy chat a paired device talks to. Kept so a restart carries on in the same chat. */
export type ChatMap = Record<string, string>;

export function readChatMap(raw: string | null): ChatMap {
  try {
    const value = raw ? JSON.parse(raw) : null;
    if (!value || typeof value !== "object") return {};
    const out: ChatMap = {};
    for (const [key, id] of Object.entries(value)) if (typeof id === "string") out[key] = id;
    return out;
  } catch (error) {
    logSwallow("remote", error, "stored chat map is unreadable; starting empty");
    return {};
  }
}

/** The chat for a device: the mapped one, or the new id when there is none yet or `fresh` asks. */
export function resolveChat(map: ChatMap, deviceId: string, newId: string, fresh = false): { chatId: string; created: boolean; map: ChatMap } {
  const known = map[deviceId];
  if (known && !fresh) return { chatId: known, created: false, map };
  return { chatId: newId, created: true, map: { ...map, [deviceId]: newId } };
}

/** The device a Draggy chat belongs to, if any. */
export function deviceOf(map: ChatMap, chatId: string): string | null {
  return Object.keys(map).find((key) => map[key] === chatId) ?? null;
}

/** Drops the chats of devices that are no longer paired. */
export function keepPaired(map: ChatMap, paired: string[]): ChatMap {
  const out: ChatMap = {};
  for (const id of paired) if (map[id]) out[id] = map[id];
  return out;
}

/** The QR code as an image. The SVG comes from the app's own encoder, and an <img> never runs it. */
export function qrSource(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}
