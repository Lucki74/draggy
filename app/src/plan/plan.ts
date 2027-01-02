import { logRendererEvent } from "../logger";

/** A turn's plan: one checklist string the model rewrites and the user can edit mid-run. A
 * checklist, since small models write that far better than nested JSON. */

export type PlanStatus = "todo" | "doing" | "done";

export interface PlanItem {
  id: string;
  text: string;
  status: PlanStatus;
}

const MARKS: Record<PlanStatus, string> = {
  todo: "[ ]",
  doing: "[>]",
  done: "[x]",
};

/** How many steps are worth showing before a plan is just a wall. */
export const MAX_PLAN_ITEMS = 20;

function statusOf(mark: string): PlanStatus {
  const inside = mark.trim().toLowerCase();
  if (inside === "x" || inside === "done") return "done";
  if (inside === ">" || inside === "-" || inside === "doing") return "doing";
  return "todo";
}

/** Reads a checklist the model wrote. Anything that looks like a list item counts, marked or not,
 * because a model that forgets the brackets still meant to write a step. */
export function parsePlan(text: string): PlanItem[] {
  const lines = String(text || "")
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);

  const items: PlanItem[] = [];

  for (const line of lines) {
    if (items.length >= MAX_PLAN_ITEMS) break;

    // "1. [x] Something", "- [ ] Something", "[>] Something", "Something"
    const withoutBullet = line.replace(/^(?:[-*•]|\d+[.)])\s*/, "");
    const marked = withoutBullet.match(/^\[([^\]]*)\]\s*(.*)$/);

    const status = marked ? statusOf(marked[1]) : "todo";
    const body = (marked ? marked[2] : withoutBullet).trim();

    if (!body) continue;

    items.push({ id: `step-${items.length + 1}`, text: body, status });
  }

  // Exactly one step can be in hand at a time; a model that marks three is
  // told back what Draggy actually recorded.
  let seen = false;
  return items.map((item) => {
    if (item.status !== "doing") return item;
    if (seen) return { ...item, status: "todo" as const };
    seen = true;
    return item;
  });
}

/** The plan as text, for the model and for a tool result. */
export function renderPlan(items: PlanItem[]): string {
  return items.map((item) => `${MARKS[item.status]} ${item.text}`).join("\n");
}

export function planSummary(items: PlanItem[]): { done: number; total: number } {
  return {
    done: items.filter((item) => item.status === "done").length,
    total: items.length,
  };
}

/** "3 of 7", for the plan pane and the title bar's run chip. */
export function planProgress(items: PlanItem[], t: (key: string) => string): string {
  const { done, total } = planSummary(items);
  return t("planProgress").replace("{done}", String(done)).replace("{total}", String(total));
}

export function isFinished(items: PlanItem[]): boolean {
  return items.length > 0 && items.every((item) => item.status === "done");
}

/** The step being worked on, or the next one waiting. */
export function currentItem(items: PlanItem[]): PlanItem | null {
  return (
    items.find((item) => item.status === "doing") ??
    items.find((item) => item.status === "todo") ??
    null
  );
}

export function samePlan(left: PlanItem[], right: PlanItem[]): boolean {
  if (left.length !== right.length) return false;

  return left.every(
    (item, index) =>
      item.text === right[index].text && item.status === right[index].status,
  );
}

/** Renumbers after an edit, so ids stay in the order the list reads. */
function renumber(items: PlanItem[]): PlanItem[] {
  return items.map((item, index) => ({ ...item, id: `step-${index + 1}` }));
}

export function toggleItem(items: PlanItem[], id: string): PlanItem[] {
  if (!items.some((item) => item.id === id)) {
    logRendererEvent("renderer.plan", "WARN", "plan step not found", { op: "toggle", id, steps: items.length });
  }
  return renumber(
    items.map((item) =>
      item.id === id
        ? { ...item, status: item.status === "done" ? "todo" : "done" }
        : item,
    ),
  );
}

/** Rewords a step. An empty edit leaves it as it was; removing is its own action. */
export function editItem(items: PlanItem[], id: string, text: string): PlanItem[] {
  const body = text.trim();
  const target = items.find((item) => item.id === id);
  if (!target) logRendererEvent("renderer.plan", "WARN", "plan step not found", { op: "edit", id, steps: items.length });
  if (!body || !target || target.text === body) return items;
  return items.map((item) => (item === target ? { ...item, text: body } : item));
}

export function addItem(items: PlanItem[], text: string): PlanItem[] {
  const body = text.trim();
  if (!body || items.length >= MAX_PLAN_ITEMS) return items;

  return renumber([...items, { id: "new", text: body, status: "todo" }]);
}

export function removeItem(items: PlanItem[], id: string): PlanItem[] {
  return renumber(items.filter((item) => item.id !== id));
}

export function moveItem(
  items: PlanItem[],
  id: string,
  direction: -1 | 1,
): PlanItem[] {
  const index = items.findIndex((item) => item.id === id);
  if (index === -1) {
    logRendererEvent("renderer.plan", "WARN", "plan step not found", { op: "move", id, steps: items.length });
    return items;
  }

  const target = index + direction;
  if (target < 0 || target >= items.length) return items;

  const next = items.slice();
  [next[index], next[target]] = [next[target], next[index]];

  return renumber(next);
}

/** Where a step stands after the plan was written again, or null when it is gone. A step with new
 * words is known by its place between the steps that kept theirs. */
export function followStep(before: PlanItem[], after: PlanItem[], index: number): number | null {
  const { text } = before[index];
  const sameWords = (list: PlanItem[]) => list.flatMap((item, at) => (item.text === text ? [at] : []));
  const found = sameWords(after);
  if (found.length > 0) return found[sameWords(before).indexOf(index)] ?? null;

  const placeOf = (item: PlanItem) => after.findIndex((other) => other.text === item.text);
  const above = before.findLastIndex((item, at) => at < index && placeOf(item) !== -1);
  const below = before.findIndex((item, at) => at > index && placeOf(item) !== -1);
  const from = above === -1 ? -1 : placeOf(before[above]);
  const to = below === -1 ? after.length : placeOf(before[below]);
  if (to - from !== (below === -1 ? before.length : below) - above) return null;

  const at = from + index - above;
  return before.some((item) => item.text === after[at].text) ? null : at;
}

/** What the model is told when the user has changed the plan under it. */
export function describeEdit(items: PlanItem[]): string {
  if (items.length === 0) {
    return "The user cleared the plan. Ask them what they want instead of carrying on with the old steps.";
  }

  return `The user edited the plan. It now reads:

${renderPlan(items)}

Work to this, not to the version you wrote. Mark a step done as you finish it.`;
}

/** What becomes of a plan the model wrote, given the one it knew and the one there is now. A step the user only ticked
 * goes into the model's plan. After any other change it is not recorded, and the next request brings the user's. */
export function settlePlan(steps: string, seen: PlanItem[] | null, live: PlanItem[] | null): { refusal: string } | { steps: string; note: string } {
  const known = seen ?? [];
  if (!live || samePlan(known, live)) return { steps, note: "" };
  if (live.length === 0) {
    return { refusal: "TOOL RESULT (update_plan): Not recorded. The user cleared the plan while you were writing this one." };
  }
  if (live.length !== known.length || live.some((item, index) => item.text !== known[index].text)) {
    return {
      refusal:
        "TOOL RESULT (update_plan): Not recorded. The user changed the plan while you were writing this one. Their version follows. Send the whole plan again with their changes in it.",
    };
  }

  const items = parsePlan(steps);
  const unmatched = [...items];
  const marked = live.filter((item, index) => {
    const at = unmatched.findIndex((step) => step.text === item.text);
    const step = at === -1 ? undefined : unmatched.splice(at, 1)[0];
    if (item.status === known[index].status) return false;
    if (step && (step.status === "done") === (item.status === "done")) return false;
    if (step) step.status = item.status;
    return true;
  });
  if (items.length === 0 || marked.length === 0) return { steps, note: "" };
  return {
    steps: renderPlan(items),
    note: `\nWhile you were writing, the user marked these steps:\n${renderPlan(marked)}\nKeep that in your next plan.`,
  };
}

/** What the model is told at the start of a turn that already has a plan. */
export function describePlan(items: PlanItem[]): string {
  return `The plan for this task so far:

${renderPlan(items)}

Carry on from it. Call update_plan with the whole list whenever a step changes, and stop when every step is done.`;
}
