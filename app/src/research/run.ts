/** The shapes a research run is drawn and saved with, and the plan the model drafts. The run itself lives
 * in the Rust research session; see session.ts. */

export type Depth = "quick" | "standard" | "deep";
export type SourceKind = "web" | "papers" | "wiki" | "code";
export type NoteConfidence = "confirmed" | "single_source" | "disputed";
export type SourceStatus = "reading" | "read" | "skipped" | "blocked" | "failed";
export type RunStatus = "planning" | "gathering" | "verifying" | "writing" | "done" | "cancelled";

export interface DepthSpec {
  wallMs: number;
  toolCalls: number;
  minQuestions: number;
  maxQuestions: number;
  targetSources: number;
  /** Reading stops here, however much time is left. */
  maxSources: number;
  notesPerQuestion: number;
}

/** Wall clock is the main limit, so a slow local model takes fewer steps in the same time. */
export const DEPTHS: Record<Depth, DepthSpec> = {
  quick: { wallMs: 2 * 60_000, toolCalls: 20, minQuestions: 2, maxQuestions: 3, targetSources: 6, maxSources: 12, notesPerQuestion: 1 },
  standard: { wallMs: 10 * 60_000, toolCalls: 80, minQuestions: 4, maxQuestions: 6, targetSources: 20, maxSources: 40, notesPerQuestion: 2 },
  deep: { wallMs: 30 * 60_000, toolCalls: 200, minQuestions: 6, maxQuestions: 8, targetSources: 25, maxSources: 50, notesPerQuestion: 2 },
};

export const DEPTH_IDS = Object.keys(DEPTHS) as Depth[];

/** Brings a depth down to the highest the user allows. An unknown limit allows everything. */
export function clampDepth(depth: Depth, max: string | undefined): Depth {
  const limit = DEPTH_IDS.indexOf(max as Depth);
  return limit >= 0 && DEPTH_IDS.indexOf(depth) > limit ? DEPTH_IDS[limit] : depth;
}
export const SOURCE_KINDS: SourceKind[] = ["web", "papers", "wiki", "code"];

export interface ResearchPlan {
  question: string;
  subQuestions: string[];
  /** A one or two word label per sub-question, for the coverage row. */
  topics?: string[];
  depth: Depth;
  sources: SourceKind[];
}

export interface ResearchSource {
  id: string;
  url: string;
  key: string;
  title: string;
  site?: string;
  published?: string;
  status: SourceStatus;
}

export interface ResearchNote {
  id: string;
  subQuestion: number;
  claim: string;
  quote: string;
  sourceId: string;
  confidence: NoteConfidence;
  verified?: boolean;
}

function isDepth(value: unknown): value is Depth {
  return typeof value === "string" && value in DEPTHS;
}

const FILLER = new Set(
  "what which how why when where who whom whose is are was were does do did can could should would will the a an of for to in on and or its their there".split(" "),
);

/** A two word label drawn from a question, for plans drafted without one. */
function topicOf(text: string): string {
  const words = text.replace(/[?.!,;:()"]/g, " ").split(/\s+/).filter(Boolean);
  const kept = words.filter((word) => !FILLER.has(word.toLowerCase())).slice(0, 2);
  const label = (kept.length > 0 ? kept : words.slice(0, 2)).join(" ");
  return label.charAt(0).toUpperCase() + label.slice(1);
}

/** Trims the plan to what the depth allows, so a model that drafts twelve questions still fits the budget. */
export function readPlan(raw: {
  question?: unknown;
  subQuestions?: unknown;
  topics?: unknown;
  depth?: unknown;
  sources?: unknown;
}): ResearchPlan | null {
  const question = String(raw.question ?? "").trim();
  if (!question) return null;
  const depth: Depth = isDepth(raw.depth) ? raw.depth : "standard";
  const lines = Array.isArray(raw.subQuestions) ? raw.subQuestions.map(String) : String(raw.subQuestions ?? "").split("\n");
  const given = Array.isArray(raw.topics) ? raw.topics : [];
  const pairs = new Map<string, string>();
  lines.forEach((line, index) => {
    const bare = line.replace(/^\s*(?:[-*]|\d+[.)])\s*/, "").trim();
    // "Topic | question" puts a short label before the question.
    const split = bare.match(/^([^|]{1,40}?)\s*\|\s*(.+)$/);
    const text = (split ? split[2] : bare).trim();
    const label = typeof given[index] === "string" && given[index].trim() ? given[index].trim() : split?.[1].trim();
    if (text && !pairs.has(text)) pairs.set(text, label || topicOf(text));
  });
  const kept = [...pairs].slice(0, DEPTHS[depth].maxQuestions);
  const subQuestions = kept.map(([text]) => text);
  const kinds = Array.isArray(raw.sources) ? raw.sources.map(String) : String(raw.sources ?? "").split(/[\s,]+/);
  const sources = SOURCE_KINDS.filter((kind) => kinds.includes(kind));
  return {
    question,
    subQuestions: subQuestions.length > 0 ? subQuestions : [question],
    topics: kept.length > 0 ? kept.map(([, label]) => label) : [topicOf(question)],
    depth,
    sources: sources.length > 0 ? sources : ["web"],
  };
}
