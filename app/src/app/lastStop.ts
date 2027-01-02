import { allSteps } from "../agent/allSteps";
import { plainly } from "../chat/approvalDisplay";
import { visibleText } from "../chat/export";
import { firstWords } from "../chat/thoughtLine";
import { editTotals, isWorkStep, stepIcon, summarizeWork } from "../chat/workSummary";
import type { ChatSession, Message, SearchStep } from "../types";
import type { IconName } from "../ui/icons/Icon";

/** Where a chat stopped: asking for a yes, still working, or what its last reply did or said. */
export interface LastStop {
  state: "asks" | "works" | "ended";
  text: string;
  icon: IconName;
  added: number;
  removed: number;
}

/** Work that left something behind, the most telling first. It says more about a reply than its first words do. */
const LEFT_SOMETHING: SearchStep["type"][] = ["edit_file", "create_file", "command", "image"];

/** The first words of an answer, without the marks it is formatted with. */
function opening(message: Message): string {
  const line = visibleText(message).split("\n").find((one) => /^[\s#>*\d.-]*[\p{L}\p{N}`*_["'(«¿¡]/u.test(one) && !one.startsWith("```")) ?? "";
  return firstWords(line.replace(/^[\s#>*-]+/, "").replace(/\[([^\]]+)\]\([^)]*\)/g, "$1").replace(/[*`]|__/g, ""));
}

export function lastStop(chat: ChatSession, language: string, t: (key: string) => string): LastStop | null {
  const last = chat.messages.at(-1);
  if (!last) return null;
  const steps = last.steps ?? [];
  const work = steps.filter((step) => isWorkStep(step) && step.type !== "approval" && !step.failed);
  const done = summarizeWork(work, language, t).text;
  const stop: LastStop = { state: "ended", text: "", icon: "chat-circle", ...editTotals(steps) };
  const asks = allSteps(steps).find((step) => (step.approval && !step.answer) || (step.question && !step.reply));
  if (asks) {
    const about = asks.approval ? plainly(asks.approval.target ?? asks.approval.tool) : (asks.question?.text ?? "");
    return { ...stop, state: "asks", text: [t(asks.approval ? "approvalNeeded" : "questionAsked"), firstWords(about)].join(": "), added: 0, removed: 0 };
  }
  if (chat.isGenerating) return { ...stop, state: "works", text: done || t("working") };
  const left = LEFT_SOMETHING.map((type) => work.find((step) => step.type === type)).find(Boolean);
  if (left) return { ...stop, text: done, icon: stepIcon(left) };
  return { ...stop, text: opening(last) };
}
