/** The renderer side of the research library: the saved shapes and the live session channels. */
import type { ResearchNote, ResearchPlan, ResearchSource, RunStatus } from "./run";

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

/** A note as the live session keeps it. */
export interface SessionNote extends ResearchNote {
  contradicts?: string[];
  supersedes?: string;
}

/** What `verify_report` made of a finished report's citations. */
export interface ReportCheck {
  citations: number;
  supported: number;
  dangling: string[];
  malformed: string[];
  unverified: string[];
  disputed: string[];
  uncited: string[];
  citationPrecision: number;
  citationRecall: number;
  passed: boolean;
}

/** What a call on a live Rust research run answers. The run fields come with every answer that succeeded;
 * the rest belong to one call each. */
export interface ResearchSessionReply {
  success: boolean;
  error?: string;
  runId?: string;
  status?: RunStatus;
  run?: import("./runView").ResearchRunView;
  footer?: string;
  /** spend: gathering is over, report that instead of working. */
  stop?: boolean;
  /** repeatSearch: what the earlier search found, or null for a new search. */
  urls?: string[] | null;
  /** recordRead: the source to cite, or null once gathering is over. */
  source?: (import("./runView").RunViewSource & { canonicalUrl?: string }) | null;
  /** addNote: the kept note, or why it was turned back. contradiction: why it could not be recorded. */
  note?: SessionNote;
  rejected?: string;
  contradiction?: import("./runView").RunContradiction;
  /** searchNotes. */
  notes?: SessionNote[];
  /** nudge: what to tell a model that answered mid-run, or null when it may write. */
  nudge?: string | null;
  /** finish: turned back, held, or the brief to write the report from. */
  outcome?: "refused" | "held" | "ready";
  text?: string;
  dropped?: number;
  /** complete. */
  check?: ReportCheck;
  stopped?: boolean;
  cancelled?: boolean;
  /** prepareWire: the entries sent, with receipts in place and stale footers cut. */
  wire?: { role: string; content: string }[];
  receipts?: number;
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
  /** Whether the store can take a run now. Writes nothing. */
  ready: () => Promise<ResearchSessionReply>;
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
