import { useSyncExternalStore } from "react";
import type { ApiSampling, ChatSession, SamplingPreset } from "../types";

/** The values a preset can hold. One left empty keeps the model's own. */
export const PRESET_FIELDS = [
  { key: "temperature", label: "apiTemperature", min: 0, max: 2, integer: false },
  { key: "top_p", label: "apiTopP", min: 0, max: 1, integer: false },
  { key: "top_k", label: "apiTopK", min: 0, max: 1000, integer: true },
  { key: "min_p", label: "apiMinP", min: 0, max: 1, integer: false },
  { key: "repeat_penalty", label: "apiRepeatPenalty", min: 0, max: 2, integer: false },
  { key: "seed", label: "apiSeed", min: -2_147_483_648, max: 2_147_483_647, integer: true },
] as const;

export type SamplingValues = Pick<ApiSampling, (typeof PRESET_FIELDS)[number]["key"]>;

/** Stored presets, with anything unreadable or out of range left out. */
export function sanitizePresets(stored: unknown): SamplingPreset[] {
  if (!Array.isArray(stored)) return [];
  return stored.flatMap((entry) => {
    const source = (entry ?? {}) as Record<string, unknown>;
    if (typeof source.id !== "string" || !source.id || typeof source.name !== "string") return [];
    const preset: SamplingPreset = { id: source.id, name: source.name };
    for (const { key, min, max, integer } of PRESET_FIELDS) {
      const value = source[key];
      if (typeof value !== "number" || value < min || value > max) continue;
      if (integer && !Number.isInteger(value)) continue;
      preset[key] = value;
    }
    return [preset];
  });
}

/** The request fields for a chat's preset. Undefined for no preset, a deleted one or an empty one. */
export function samplingFor(presets: SamplingPreset[] | undefined, presetId: string | undefined): SamplingValues | undefined {
  const preset = presets?.find((entry) => entry.id === presetId);
  if (!preset) return undefined;
  const values: SamplingValues = {};
  for (const { key } of PRESET_FIELDS) if (preset[key] !== undefined) values[key] = preset[key];
  return Object.keys(values).length ? values : undefined;
}

// A chat with no message yet has no session, so its pick waits here until one exists.
const pending = new Map<string, string>();
const listeners = new Set<() => void>();
let version = 0;

function changed() {
  version++;
  for (const listener of listeners) listener();
}

export function setPendingPreset(chatId: string, presetId: string | undefined): void {
  if (presetId) pending.set(chatId, presetId);
  else pending.delete(chatId);
  changed();
}

/** The waiting pick, for the session's first saved generation. Removed once taken. */
export function takePendingPreset(chatId: string): { preset?: string } {
  const preset = pending.get(chatId);
  if (!preset) return {};
  pending.delete(chatId);
  changed();
  return { preset };
}

export function presetIdOf(chatId: string, session: ChatSession | undefined): string | undefined {
  return session?.generation ? session.generation.preset : pending.get(chatId);
}

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

/** Re-renders the caller when a waiting pick changes. */
export function usePendingPreset(): number {
  return useSyncExternalStore(subscribe, () => version);
}
