// Types for session.mjs.
import type { ResearchRunUpdate, ResearchSessionApi, RunSummary, SavedRun } from "../../src/research/library";

/** A run as the stand-in keeps it; tests read it, nothing writes to it from outside. */
export type MemoryRun = {
  id: string;
  status: string;
  plan: { question: string; subQuestions: string[]; depth: string };
  sources: { id: string; url: string; status: string; oaProvider?: string }[];
  notes: { id: string; sourceId: string; quote: string; claim: string; supersedes?: string }[];
  contradictions: { id: string; noteIds: [string, string]; summary: string }[];
  endedAt?: number;
};

export function memoryResearch(): {
  runs: Map<string, MemoryRun>;
  live: Set<string>;
  updates: ResearchRunUpdate[];
  session: ResearchSessionApi;
  resumable: () => Promise<{ success: boolean; runs: RunSummary[] }>;
  onRunUpdated: (callback: (update: ResearchRunUpdate) => void) => () => void;
  list: () => Promise<{ success: boolean; runs: RunSummary[] }>;
  get: (id: string) => Promise<{ success: boolean; run: SavedRun | null }>;
  search: () => Promise<{ success: boolean; hits: never[] }>;
  save: () => Promise<{ success: boolean }>;
  remove: (id: string) => Promise<{ success: boolean }>;
};
