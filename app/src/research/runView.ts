/** The part of a research run the screen needs, as the Rust session sends it: plain data, safe to keep on a step and in the saved chat. */
import type { Depth, SourceStatus } from "./run";

export interface RunViewSource {
  id: string;
  url: string;
  title: string;
  site?: string;
  published?: string;
  status: SourceStatus;
  /** The open-access service whose copy was read in place of `url`, when the page was rescued. */
  oaProvider?: string;
  rescuedUrl?: string;
}

export interface RunViewNote {
  id: string;
  sourceId: string;
  quote: string;
  verified?: boolean;
  /** 1-based; absent in chats saved before notes carried it. */
  subQuestion?: number;
}

export interface ResearchRunView {
  id: string;
  depth: Depth;
  /** Moved forward by the time the run was closed or the computer slept, so the time since then is time spent. */
  startedAt: number;
  endedAt?: number;
  wallMs: number;
  /** True while the model may still search; false once Stop was pressed or the report is being written. */
  gathering: boolean;
  questions: { text: string; topic?: string; notes: number }[];
  sources: RunViewSource[];
  notes: RunViewNote[];
  hosts: string[];
  /** Pairs of notes recorded as disagreeing; absent when there are none. */
  contradictions?: RunContradiction[];
}

export interface RunContradiction {
  id: string;
  noteIds: [string, string];
  summary: string;
}

/** Dates arrive as the page wrote them; a full timestamp is cut to its day. */
export function dayOf(published: string): string {
  return /^\d{4}-\d{2}-\d{2}/.test(published) ? published.slice(0, 10) : published;
}

export interface ResolvedCitation {
  /** The number shown on the chip: the source's place in the list of sources that have notes. */
  n: number;
  source: RunViewSource;
  quote: string;
  verified: boolean;
}

/** Sources that have at least one note, in the order they were read: the report's source list. */
export function citedSources(view: ResearchRunView): RunViewSource[] {
  const withNotes = new Set(view.notes.map((note) => note.sourceId));
  return view.sources.filter((source) => withNotes.has(source.id));
}

/** `n3` is a note id; a bare `2` is the second source in the report's list. Unknown refs give null. */
export function resolveCitation(view: ResearchRunView, ref: string): ResolvedCitation | null {
  const cited = citedSources(view);
  const noteRef = /^n\d+$/.test(ref);
  const note = noteRef
    ? view.notes.find((entry) => entry.id === ref)
    : view.notes.find((entry) => entry.sourceId === cited[Number(ref) - 1]?.id);
  const source = note && cited.find((entry) => entry.id === note.sourceId);
  if (!note || !source) return null;
  return { n: cited.indexOf(source) + 1, source, quote: note.quote, verified: note.verified === true };
}
