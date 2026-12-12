/** The renderer side of the research library: the saved shapes and the record a finished run becomes. */
import type { ResearchNote, ResearchPlan, ResearchRun, ResearchSource, RunStatus } from "./run";

export interface RunSummary {
  id: string;
  workspaceId: string | null;
  chatId: string | null;
  question: string;
  depth: ResearchPlan["depth"];
  status: RunStatus;
  startedAt: number;
  endedAt: number | null;
  sourceCount: number;
  noteCount: number;
}

export interface SavedSource {
  id: string;
  url: string;
  canonicalUrl: string;
  title: string;
  site: string | null;
  author: string | null;
  published: string | null;
  fetchedAt: number | null;
  status: ResearchSource["status"];
  snapshotHash: string | null;
}

export interface SavedRun extends RunSummary {
  plan: ResearchPlan;
  budgetUsed: number;
  contactedHosts: string[];
  reportRef: string | null;
  sources: SavedSource[];
  notes: ResearchNote[];
}

export interface RunHit {
  runId: string;
  kind: "run" | "source" | "note";
  ref: string;
  snippet: string;
}

export interface RunRecord {
  id: string;
  workspaceId?: string;
  chatId?: string;
  status: RunStatus;
  startedAt: number;
  endedAt?: number;
  budgetUsed: number;
  contactedHosts: string[];
  reportRef?: string;
  plan: ResearchPlan;
  sources: (ResearchSource & { text?: string })[];
  notes: ResearchNote[];
}

/** Builds what the library stores from a run and the page texts read during it. */
export function toRecord(
  run: ResearchRun,
  pages: Map<string, string>,
  extra: { workspaceId?: string; chatId?: string; reportRef?: string; budgetUsed: number; now: number },
): RunRecord {
  return {
    id: run.id,
    ...(extra.workspaceId ? { workspaceId: extra.workspaceId } : {}),
    ...(extra.chatId ? { chatId: extra.chatId } : {}),
    ...(extra.reportRef ? { reportRef: extra.reportRef } : {}),
    status: run.status === "cancelled" ? "cancelled" : "done",
    startedAt: run.startedAt,
    endedAt: run.endedAt ?? extra.now,
    budgetUsed: extra.budgetUsed,
    contactedHosts: run.contactedHosts,
    plan: run.plan,
    sources: run.sources.map((source) => {
      const text = pages.get(source.id);
      return text ? { ...source, text } : source;
    }),
    notes: run.notes,
  };
}

/** What a call on a live Rust research run answers. The run fields come with every answer that succeeded. */
export interface ResearchSessionReply {
  success: boolean;
  error?: string;
  runId?: string;
  status?: RunStatus;
  run?: import("./runView").ResearchRunView;
  footer?: string;
  [field: string]: unknown;
}

/** Pushed on `research:run-updated` after a live run changed. */
export interface ResearchRunUpdate {
  runId: string;
  status: RunStatus;
  run: import("./runView").ResearchRunView;
}

/** A page a live run is told about, as `recordRead` takes it. */
export interface ResearchPageRead {
  url: string;
  title?: string;
  text?: string;
  site?: string;
  published?: string;
  author?: string;
  kind?: string;
  ok: boolean;
  oaProvider?: string;
  rescuedUrl?: string;
}

/** The research runs kept by the Rust session in draggy.db, one call per step of a run. */
export interface ResearchSessionApi {
  start: (options: { id?: string; plan: ResearchPlan; workspaceId?: string; chatId?: string }) => Promise<ResearchSessionReply>;
  approve: (runId: string, plan?: ResearchPlan) => Promise<ResearchSessionReply>;
  resume: (runId: string) => Promise<ResearchSessionReply>;
  spend: (runId: string) => Promise<ResearchSessionReply>;
  repeatSearch: (runId: string, query: string, kind?: string) => Promise<ResearchSessionReply>;
  recordSearch: (runId: string, query: string, kind: string, urls: string[]) => Promise<ResearchSessionReply>;
  recordReading: (runId: string, url: string) => Promise<ResearchSessionReply>;
  recordRead: (runId: string, page: ResearchPageRead) => Promise<ResearchSessionReply>;
  addNote: (runId: string, args: Record<string, unknown>) => Promise<ResearchSessionReply>;
  recordContradiction: (runId: string, firstNote: string, secondNote: string, summary: string) => Promise<ResearchSessionReply>;
  searchNotes: (runId: string, query: string) => Promise<ResearchSessionReply>;
  nudge: (runId: string) => Promise<ResearchSessionReply>;
  finish: (runId: string) => Promise<ResearchSessionReply>;
  complete: (runId: string, report: string, reportRef?: string) => Promise<ResearchSessionReply>;
  stop: (runId: string) => Promise<ResearchSessionReply>;
  cancel: (runId: string) => Promise<ResearchSessionReply>;
  detach: (runId: string) => Promise<ResearchSessionReply>;
  prepareWire: (runId: string, wire: { role: string; content: string }[]) => Promise<ResearchSessionReply>;
}
