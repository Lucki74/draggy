/** Ties a research run to one turn's tool context. The run lives in the Rust research session, kept in
 * draggy.db; a turn holds only a handle to it in ctx.memo and mirrors its view onto the run's step. */
import type { ToolContext } from "../tools/registry";
import { logRendererEvent, logSwallow, swallowed } from "../logger";
import { DEPTHS, clampDepth, readPlan, type ResearchPlan, type RunStatus, type SourceKind } from "./run";
import type { ReportCheck, ResearchPageRead, ResearchSessionApi, ResearchSessionReply, SavedRun, SessionNote } from "./library";
import type { ResearchRunView, RunContradiction, RunViewSource } from "./runView";

const HANDLE_KEY = "research:run";
const APPROVE = "approve";

/** The live run of this turn, as the last answer or push left it. */
export interface RunHandle {
  runId: string;
  status: RunStatus;
  view: ResearchRunView;
  /** The run state for the model, starting with a blank line, as the last answer gave it. */
  footer: string;
  /** The turn's pass cap while the run is open: its call budget with room to write. */
  loopLimit: number;
  stepId?: string;
  unsubscribe?: () => void;
}

type Memo = Pick<ToolContext, "memo">;
type RunScreen = Memo & Partial<Pick<ToolContext, "pushStep" | "patchStep" | "syncSteps" | "newId" | "t" | "workspaceId" | "chatId">>;

const sessionApi = (): ResearchSessionApi | undefined => globalThis.window?.draggy?.research?.session;
const isSettled = (status: RunStatus) => status === "done" || status === "cancelled";

export function liveRun(ctx: Memo): RunHandle | null {
  return (ctx.memo.get(HANDLE_KEY) as RunHandle | undefined) ?? null;
}

/** The pass cap for this turn: a run carries its own call budget, so the cap rises while one is open. */
export function loopLimit(ctx: Memo, base: number): number {
  const handle = liveRun(ctx);
  return handle ? Math.max(base, handle.loopLimit) : base;
}

/** The run state as a tool-result footer, or nothing outside a run. */
export function runFooter(ctx: Memo): string {
  return liveRun(ctx)?.footer ?? "";
}

/** Where the run-state footer starts in a research tool result. */
const FOOTER = "\n\nRESEARCH: ";

/** `text` without its run-state footer, which is stale as soon as the next result arrives. */
export function withoutFooter(text: string): string {
  const start = text.lastIndexOf(FOOTER);
  return start === -1 ? text : text.slice(0, start);
}

function syncStep(ctx: RunScreen, handle: RunHandle, done = isSettled(handle.status)): void {
  if (!handle.stepId || !ctx.patchStep) return;
  ctx.patchStep(handle.stepId, { researchRun: handle.view, isComplete: done });
  ctx.syncSteps?.();
}

function absorb(ctx: RunScreen, handle: RunHandle, reply: Pick<ResearchSessionReply, "status" | "run" | "footer">): void {
  if (reply.status) handle.status = reply.status;
  if (reply.run) handle.view = reply.run;
  if (typeof reply.footer === "string") handle.footer = reply.footer;
  syncStep(ctx, handle);
}

function failed(reply: ResearchSessionReply | null): null {
  if (reply) logRendererEvent("research", "WARN", "research session call failed", { error: reply.error });
  return null;
}

/** One call on this turn's open run. Null without a run or a bridge, or when the call failed. */
async function call(
  ctx: RunScreen,
  send: (api: ResearchSessionApi, runId: string) => Promise<ResearchSessionReply>,
): Promise<ResearchSessionReply | null> {
  const handle = liveRun(ctx);
  const api = sessionApi();
  if (!handle || !api || isSettled(handle.status)) return null;
  const reply = await send(api, handle.runId).catch(swallowed("research", "the call counts as failed", null));
  if (!reply?.success) return failed(reply);
  absorb(ctx, handle, reply);
  return reply;
}

/** Keeps the answer to start or resume as this turn's run. */
function adopt(ctx: RunScreen, reply: ResearchSessionReply | null): RunHandle | null {
  if (!reply?.success || !reply.runId || !reply.run || !reply.status) return failed(reply);
  const handle: RunHandle = {
    runId: reply.runId,
    status: reply.status,
    view: reply.run,
    footer: reply.footer ?? "",
    loopLimit: DEPTHS[reply.run.depth].toolCalls + 20,
  };
  ctx.memo.set(HANDLE_KEY, handle);
  return handle;
}

/** Shows the run block, and follows pushes for the run, such as the card's Stop button, while the turn runs. */
function openStep(ctx: RunScreen, handle: RunHandle): void {
  if (!handle.stepId && ctx.pushStep && ctx.newId) {
    handle.stepId = ctx.newId();
    ctx.pushStep({
      id: handle.stepId,
      type: "research_run",
      content: ctx.t?.("researchRunTitle") ?? "",
      isComplete: false,
      researchRun: handle.view,
    });
    ctx.syncSteps?.();
  }
  handle.unsubscribe ??= globalThis.window?.draggy?.research?.onRunUpdated((update) => {
    if (update.runId === handle.runId) absorb(ctx, handle, update);
  });
}

function release(handle: RunHandle): void {
  handle.unsubscribe?.();
  handle.unsubscribe = undefined;
}

export function planText(plan: ResearchPlan): string {
  const spec = DEPTHS[plan.depth];
  const lines = plan.subQuestions.map((text, index) => `${index + 1}. ${text}`);
  return [
    plan.question,
    ...lines,
    `${plan.depth}, up to ${Math.round(spec.wallMs / 60_000)} min, sources: ${plan.sources.join(", ")}`,
  ].join("\n");
}

/** The card sends the edited plan back as JSON; anything unreadable keeps the draft. */
export function editedPlan(text: string, drafted: ResearchPlan): ResearchPlan {
  try {
    return readPlan({ ...JSON.parse(text), question: drafted.question }) ?? drafted;
  } catch (error) {
    logSwallow("research", error, "drafted plan unreadable, the draft is used");
    return drafted;
  }
}

/** The user's answer to a drafted plan: the plan to run, or why there is none. */
async function askApproval(ctx: ToolContext, drafted: ResearchPlan): Promise<ResearchPlan | "cancelled" | "declined"> {
  if (ctx.approveResearch) return (await ctx.approveResearch(drafted)) ?? "cancelled";
  if (!ctx.askUser) return drafted;
  const id = ctx.newId();
  const question = { id, text: planText(drafted), options: [APPROVE], multiple: false };
  ctx.pushStep({ id, type: "research_plan", content: ctx.t("researchPlanTitle"), isComplete: false, question, researchPlan: drafted, researchMaxDepth: ctx.environment?.researchMaxDepth });
  ctx.syncSteps();
  const reply = await ctx.askUser(question);
  ctx.patchStep(id, { reply: reply ?? "cancelled", isComplete: true });
  ctx.syncSteps();
  return reply && reply.choices.includes(APPROVE) ? editedPlan(reply.text, drafted) : "declined";
}

export type StartOutcome = "approved" | "cancelled" | "declined" | "unavailable";

/** Asks the user to approve the plan, then starts the run and its gathering. A plan turned down writes no run, so the
 * library keeps nothing of it and the model may draft another in this reply. A store that cannot take a run shows no card. */
export async function startRunSession(ctx: ToolContext, drafted: ResearchPlan): Promise<StartOutcome> {
  const api = sessionApi();
  if (!api) return "unavailable";
  const ready = await api.ready().catch(swallowed("research", "the store counts as unavailable", null));
  if (!ready?.success) return failed(ready) ?? "unavailable";
  const answer = await askApproval(ctx, drafted);
  if (answer === "cancelled" || answer === "declined") return answer;
  const started = await api
    .start({ plan: drafted, workspaceId: ctx.workspaceId, chatId: ctx.chatId })
    .catch(swallowed("research", "no run is started", null));
  const handle = adopt(ctx, started);
  if (!handle) return "unavailable";
  const plan = { ...answer, depth: clampDepth(answer.depth, ctx.environment?.researchMaxDepth) };
  if (!(await call(ctx, (session, runId) => session.approve(runId, plan)))) {
    await detachRun(ctx);
    return "unavailable";
  }
  handle.loopLimit = DEPTHS[plan.depth].toolCalls + 20;
  openStep(ctx, handle);
  return "approved";
}

/** What a model needs to carry on with a run the app was closed during: its state, and what to do next. */
function resumePrompt(handle: RunHandle): string {
  const view = handle.view;
  const read = view.sources.filter((source) => source.status === "read").length;
  const open = view.questions.filter((question) => question.notes === 0).map((question) => question.text);
  const disputed = view.contradictions?.length ?? 0;
  const timedOut = handle.status === "gathering" && view.startedAt > 0 && view.wallMs > 0 && Date.now() - view.startedAt >= view.wallMs;
  const next =
    handle.status === "gathering" && !timedOut
      ? [
          open.length > 0
            ? `These sub-questions have no notes yet: ${open.join(" / ")}. Search and read for them, and call add_note after each useful page.`
            : "Every sub-question has notes. Fill any gap you see, then call finish_research.",
          "Do not repeat searches or pages listed below. Call finish_research when the sub-questions are covered or time runs out, then write the report.",
        ]
      : ["Gathering is over. Call finish_research now, then write the report from the notes it returns."];
  return [
    `This research run was interrupted and is resuming from its saved state: ${read} pages read, ${view.notes.length} notes kept, ${disputed} contradictions recorded.`,
    ...next,
  ].join(" ") + handle.footer;
}

/** Picks up a run the app was closed during, shows it, and returns the prompt that carries the model on.
 * Null when the run cannot be resumed or was never approved. */
export async function resumeRunSession(ctx: RunScreen, runId: string): Promise<string | null> {
  const api = sessionApi();
  if (!api) return null;
  const resumed = await api.resume(runId).catch(swallowed("research", "the run is not resumed", null));
  const handle = adopt(ctx, resumed);
  if (!handle) return null;
  if (isSettled(handle.status) || handle.status === "planning") {
    await detachRun(ctx);
    return null;
  }
  openStep(ctx, handle);
  return resumePrompt(handle);
}

/** Counts a gathering call. True when the run says stop, which the caller reports instead of working. */
export async function spendCall(ctx: RunScreen): Promise<boolean> {
  return (await call(ctx, (session, runId) => session.spend(runId)))?.stop === true;
}

/** What an earlier search with the same words found, so a repeat costs nothing. Null for a new search. */
export async function repeatedSearch(ctx: RunScreen, query: string, kind: SourceKind = "web"): Promise<string[] | null> {
  return (await call(ctx, (session, runId) => session.repeatSearch(runId, query, kind)))?.urls ?? null;
}

export async function recordSearch(ctx: RunScreen, query: string, urls: string[], kind: SourceKind = "web"): Promise<void> {
  await call(ctx, (session, runId) => session.recordSearch(runId, query, kind, urls));
}

/** A page is about to be fetched: it shows as reading until recordRead settles it. */
export async function recordReading(ctx: RunScreen, url: string): Promise<void> {
  await call(ctx, (session, runId) => session.recordReading(runId, url));
}

/** Records a page that was opened, its text kept as a snapshot to check quotes against. Returns its source,
 * so read_url can tell the model the id to cite. */
export async function recordRead(ctx: RunScreen, page: ResearchPageRead): Promise<RunViewSource | null> {
  return (await call(ctx, (session, runId) => session.recordRead(runId, page)))?.source ?? null;
}

export type Recorded<T> = { kept: T } | { rejected: string } | null;

/** Keeps a note when its quote is on its page; `args` are add_note's own, supersedes included. */
export async function addNote(ctx: RunScreen, args: Record<string, unknown>): Promise<Recorded<SessionNote>> {
  const reply = await call(ctx, (session, runId) => session.addNote(runId, args));
  if (!reply) return null;
  return reply.note ? { kept: reply.note } : { rejected: reply.rejected ?? "" };
}

export async function recordContradiction(
  ctx: RunScreen,
  firstNote: string,
  secondNote: string,
  summary: string,
): Promise<Recorded<RunContradiction>> {
  const reply = await call(ctx, (session, runId) => session.recordContradiction(runId, firstNote, secondNote, summary));
  if (!reply) return null;
  return reply.contradiction ? { kept: reply.contradiction } : { rejected: reply.rejected ?? "" };
}

export async function searchNotes(ctx: RunScreen, query: string): Promise<SessionNote[] | null> {
  return (await call(ctx, (session, runId) => session.searchNotes(runId, query)))?.notes ?? null;
}

/** What to tell a model that answered mid-run without a tool call, or null when it may write. */
export async function gatherNudge(ctx: RunScreen): Promise<string | null> {
  return (await call(ctx, (session, runId) => session.nudge(runId)))?.nudge ?? null;
}

/** finish_research: turned back or held while gathering can still help, else the brief to write from. */
export async function requestFinish(ctx: RunScreen): Promise<{ outcome: "refused" | "held" | "ready"; text: string } | null> {
  const reply = await call(ctx, (session, runId) => session.finish(runId));
  return reply?.outcome ? { outcome: reply.outcome, text: reply.text ?? "" } : null;
}

/** The turn ended with a reply: checks its citations, settles the run as done and saves it to the library.
 * A run still gathering, such as one whose model never called finish_research, stops first. */
export async function completeRun(ctx: RunScreen, report: string): Promise<ReportCheck | null> {
  const handle = liveRun(ctx);
  if (!handle) return null;
  release(handle);
  if (handle.status === "gathering") await call(ctx, (session, runId) => session.stop(runId));
  return (await call(ctx, (session, runId) => session.complete(runId, report)))?.check ?? null;
}

/** The user stopped the turn: the run ends without a report. */
export async function cancelRun(ctx: RunScreen): Promise<void> {
  const handle = liveRun(ctx);
  if (!handle) return;
  release(handle);
  await call(ctx, (session, runId) => session.cancel(runId));
}

/** The turn failed: the run is let go as it stands, so the user can resume it. */
export async function detachRun(ctx: RunScreen): Promise<void> {
  const handle = liveRun(ctx);
  if (!handle) return;
  release(handle);
  ctx.memo.delete(HANDLE_KEY);
  syncStep(ctx, handle, true);
  if (isSettled(handle.status)) return;
  const reply = await sessionApi()
    ?.detach(handle.runId)
    .catch(swallowed("research", "the run stays open until the app quits", null));
  if (reply && !reply.success) failed(reply);
}

/** Text-mode tool results come back as user messages, so those are told apart by their opening. */
const isResult = (entry: { role: string; content: string }) =>
  entry.role === "tool" || (entry.role === "user" && entry.content.startsWith("TOOL RESULT"));

/** Shrinks the model's messages before a request: pages already noted become receipts and stale run
 * footers are cut. Only tool results are sent, and they are changed in place. */
export async function prepareWire(ctx: RunScreen, wire: { role: string; content: string }[]): Promise<void> {
  if (!liveRun(ctx)) return;
  const at = wire.flatMap((entry, index) => (isResult(entry) ? [index] : []));
  if (at.length === 0) return;
  const sent = at.map((index) => ({ role: wire[index].role, content: wire[index].content }));
  const shrunk = (await call(ctx, (session, runId) => session.prepareWire(runId, sent)))?.wire;
  if (!shrunk || shrunk.length !== at.length) return;
  at.forEach((index, place) => {
    if (shrunk[place].content !== wire[index].content) wire[index] = { ...wire[index], content: shrunk[place].content };
  });
}

/** The latest finished run saved for this chat, for a follow-up after the turn that ran it is gone. */
export async function priorRun(ctx: Partial<Pick<ToolContext, "workspaceId" | "chatId">>): Promise<SavedRun | null> {
  const api = globalThis.window?.draggy?.research;
  if (!api || !ctx.chatId) return null;
  const listed = await api.list(ctx.workspaceId).catch(swallowed("research", "no earlier run is offered", null));
  const latest = (listed?.runs ?? [])
    .filter((entry) => entry.chatId === ctx.chatId && entry.status === "done")
    .sort((a, b) => (b.endedAt ?? 0) - (a.endedAt ?? 0))[0];
  if (!latest) return null;
  const saved = await api.get(latest.id).catch(swallowed("research", "no earlier run is offered", null));
  return saved?.run ?? null;
}
