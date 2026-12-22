import { useSyncExternalStore } from "react";
import type { ChatSession } from "../types";

export interface NoLimitsFlag {
    noLimits: boolean;
    /** The model the chat was on before No limits put an unrestricted build in its place. */
    limitedModel?: string;
}

// A chat with no message yet has no session to keep the flag on, so it waits here until the first
// message creates one.
const pending = new Map<string, NoLimitsFlag>();
const listeners = new Set<() => void>();
let version = 0;

function changed() {
    version++;
    for (const listener of listeners) listener();
}

export function setPendingNoLimits(chatId: string, flag: NoLimitsFlag | null): void {
    if (flag) pending.set(chatId, flag);
    else pending.delete(chatId);
    changed();
}

/** The waiting flag, for the session's first saved generation. Removed once taken. */
export function takePendingNoLimits(chatId: string): Partial<NoLimitsFlag> {
    const flag = pending.get(chatId);
    if (!flag) return {};
    pending.delete(chatId);
    changed();
    return flag;
}

/** No limits for a chat: its saved generation once it has one, else what waits for its first message. */
export function noLimitsOf(chatId: string, session: ChatSession | undefined): NoLimitsFlag {
    const saved = session?.generation;
    if (saved) return { noLimits: Boolean(saved.noLimits), limitedModel: saved.limitedModel };
    return pending.get(chatId) ?? { noLimits: false };
}

function subscribe(listener: () => void) {
    listeners.add(listener);
    return () => listeners.delete(listener);
}

/** Re-renders the caller when a waiting flag changes. */
export function usePendingNoLimits(): number {
    return useSyncExternalStore(subscribe, () => version);
}
