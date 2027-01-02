import { useContext, useEffect, useId, useRef, useState, type MouseEvent } from "react";
import { Button, Icon } from "../ui";
import { inPlainView, isTyping, typesInto, underLayer } from "../ui/overlays";
import type { ApprovalAnswer, SearchStep } from "../types";
import { RailContext } from "./railContext";
import { NO_SANDBOX, useSandbox } from "../app/sandbox";
import { sandboxFailureText } from "../settings/sandboxFailure";
import { CONCERN_KEY } from "./concerns";
import { MANY_LINES, plainly } from "./approvalDisplay";
import { CoveredCommand } from "./CoveredCommand";
import { fileName, useShownChange } from "./askedChange";
import DiffBlock from "./DiffBlock";

export interface ApprovalCardProps {
  step: SearchStep;
  t: (key: string) => string;
  onAnswer?: (approvalId: string, answer: ApprovalAnswer) => void;
  /** The subagent that asks, where the card stands outside its own chat. */
  askedBy?: string;
}

const CHOICES: { answer: ApprovalAnswer; label: string; primary?: boolean }[] = [
  { answer: "once", label: "allowOnce", primary: true },
  { answer: "task", label: "allowForTask" },
  { answer: "workspace", label: "allowAlways" },
];

/** What each tool would do, asked in plain words. Any other tool is asked about by its name. */
const QUESTIONS: Record<string, string> = {
  run_command: "askCommand",
  request_outside_sandbox: "askCommand",
  run_as_admin: "askAdmin",
  task_input: "askType",
  write_file: "askWrite",
  create_file: "askWrite",
  edit_file: "askChange",
  read_file: "askRead",
  view_image: "askRead",
  read_url: "askPage",
  browser_navigate: "askPage",
  run_subagent: "askSubagent",
  git_commit: "askCommit",
  git_stage: "askStage",
  git_unstage: "askUnstage",
  git_checkout: "askCheckout",
  pr_create: "askPullRequest",
  pr_comment: "askComment",
};

/** For this long after a card appears, grows or is answered, a click may have been meant for what stood there before. */
const STILL_MS = 400;
let movedAt = -STILL_MS;
const moved = () => {
  movedAt = performance.now();
};
const justMoved = () => performance.now() - movedAt < STILL_MS;

const megabytes = (bytes: number) => String(Math.ceil(bytes / 1_000_000));

/** A command that would run on this computer because no sandbox is ready: why, what setting it up downloads, and only
 * the choices for this one command, the setup first where it is what is missing. */
function useHostFallback(approval: SearchStep["approval"], t: (key: string) => string) {
  const sandbox = useSandbox();
  const { status } = sandbox;
  const place = approval?.sandbox;
  if (!place) return null;
  // A sandbox that became ready while the card waited takes a rerouted run_command, so the card asks plainly.
  // A direct request to leave the sandbox still runs on this computer, so its card keeps saying so.
  if (status.state === "ready" && approval?.rerouted) return null;
  const setUp =
    place !== "notSetUp"
      ? null
      : status.state === "needsWsl"
        ? { label: t("sandboxWslSetUp"), body: t("sandboxWslConfirmBody").replace("{size}", megabytes(status.bytes)) }
        : status.state === "missing"
          ? { label: t("sandboxCardSetUp").replace("{size}", megabytes(status.bytes)), body: t(NO_SANDBOX ? "sandboxConfirmBodyMac" : "sandboxConfirmBody").replace("{size}", megabytes(status.bytes)) }
          : null;
  // Once ready, the reason the card first gave no longer holds; the button still says where it runs.
  const why =
    status.state === "ready"
      ? null
      : place === "notSetUp"
      ? t("sandboxCardNotSetUp")
      : place === "failed"
        ? `${t("sandboxCardFailed")} ${sandboxFailureText(sandbox, t) ?? (status.state === "failed" ? status.error : "")}`
        : place === "unavailable"
          ? t("sandboxCardUnavailable")
          : null;
  const choices: { answer: ApprovalAnswer; label: string; primary?: boolean }[] = [
    ...(setUp ? [{ answer: "sandbox" as const, label: setUp.label, primary: true }] : []),
    { answer: "once", label: t("sandboxCardRunHere"), primary: !setUp },
  ];
  return { why, body: setUp?.body ?? null, choices };
}

/** A tool call the permission mode does not cover, asked where the call happens. The turn waits on
 * this card until a button is pressed, or its number key, as in Claude Code's menus. */
export default function ApprovalCard({ step, t, onAnswer, askedBy }: ApprovalCardProps) {
  const approval = step.approval;
  const command = approval?.kind === "command";
  // A command that cannot be read safely is never remembered, nor is a post to somebody else's repository, so only
  // "once" is offered for them.
  const remembers = approval?.allows ? approval.allows.length > 0 : !command;
  const fallback = useHostFallback(approval, t);
  const offered = fallback?.choices ?? CHOICES.filter((choice) => remembers || choice.answer === "once");
  const answers: ApprovalAnswer[] = [...offered.map((choice) => choice.answer), "no"];
  const pending = Boolean(approval && !step.answer && onAnswer);
  // On a rail the node marks the answer, so the row drops its own icon.
  const onRail = useContext(RailContext);
  const change = useShownChange(step.answer ? undefined : approval?.change, approval?.target ?? "");
  const approvalId = approval?.id;
  const firstChoice = useRef<HTMLButtonElement>(null);
  const heading = useRef<HTMLParagraphElement>(null);
  const card = useRef<HTMLDivElement>(null);
  const askedId = useId();
  const [showsMore, setShowsMore] = useState(false);
  const [pointsAtWider, setPointsAtWider] = useState(false);

  // The card takes the focus and not its first button, where an Enter meant for something else would approve.
  useEffect(() => {
    if (!pending) return;
    moved();
    if (!isTyping(document.activeElement) && !underLayer(card.current)) card.current?.focus({ preventScroll: false });
  }, [pending, approvalId]);

  useEffect(() => {
    if (!pending || !approvalId) return;
    const onKey = (event: KeyboardEvent) => {
      // A digit an open menu, a question or an earlier card took is not an answer here.
      if (event.defaultPrevented || event.repeat || event.ctrlKey || event.metaKey || event.altKey || typesInto(event)) return;
      const index = Number(event.key) - 1;
      if (!Number.isInteger(index) || index < 0 || index >= answers.length) return;
      if (!inPlainView(heading.current, firstChoice.current)) return;
      event.preventDefault();
      // A lasting yes counts only while its button, which says what it covers, can be read.
      const button = card.current?.querySelector(`[aria-keyshortcuts="${index + 1}"]`) ?? null;
      const lasting = answers[index] === "task" || answers[index] === "workspace";
      if (lasting && !inPlainView(button)) return;
      onAnswer?.(approvalId, answers[index]);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
    // answers is derived from approval; its join is a stable dependency.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pending, approvalId, answers.join(), onAnswer]);

  if (!approval) return null;
  /** A press of a button. One made with a key counts only while the button is in view, else it is brought there. */
  const press = (event: MouseEvent<HTMLButtonElement>, answer: ApprovalAnswer) => {
    const byKey = event.detail === 0;
    if (!byKey && justMoved()) return;
    moved();
    if (byKey && !inPlainView(event.currentTarget)) event.currentTarget.scrollIntoView({ block: "nearest" });
    else onAnswer?.(approval.id, answer);
  };
  const target = approval.target ? plainly(approval.target) : null;
  const given = approval.given ? plainly(approval.given) : null;
  const lines = target?.split("\n").length ?? 0;
  const outside = !approval.sandbox && (approval.outside || approval.tool === "request_outside_sandbox");

  const typing = approval.tool === "task_input";

  if (step.answer) {
    const allowed = step.answer !== "no";

    return (
      <div className="rail-row flex min-h-6 items-center gap-[7px] text-[0.8125rem] text-text-secondary">
        {!onRail && <Icon name={allowed ? "check" : "x"} size={16} className="flex-shrink-0" />}
        <span className="flex-none">{allowed ? t("approvalAllowed") : t("approvalDeclined")}</span>
        <span className="min-w-0 truncate font-mono text-[0.75rem] text-text-tertiary">
          {(command && target) || (typing ? t("approvalTaskInput") : approval.tool)}
        </span>
      </div>
    );
  }

  const labelFor = (choice: (typeof CHOICES)[number]) =>
    fallback
      ? choice.label
      : command && choice.answer === "workspace"
        ? t("allowAlwaysCommand").replace("{command}", () => plainly((approval.allows ?? []).join(", ")))
        : t(choice.label);

  // The answers that allow more than this one call wait under More, and so do their keys.
  const wider = fallback ? [] : offered.slice(1);
  const direct = fallback ? offered : offered.slice(0, 1);
  const about = QUESTIONS[approval.tool];
  const question =
    change && target
      ? t(change.title).replace("{name}", () => fileName(target))
      : about && (command || target || given)
        ? t(about)
        : t("askTool").replace("{tool}", () => approval.tool);
  // An edit is one either way. Whether a write creates or replaces waits a moment, so the words do not flicker.
  const unsaid = change?.waiting && change.title !== "askChangeFile";
  const shown = [target, given].filter(Boolean).join("\n") || (command ? approval.tool : null);
  const careful = Boolean(outside || approval.concern || approval.sandbox || approval.tool === "run_as_admin");

  const digit = (n: number) => (
    <span aria-hidden="true" className="font-mono text-[0.6875rem] opacity-60 [[data-digits-write]_&]:invisible">
      {n}
    </span>
  );
  const answerButton = (choice: (typeof CHOICES)[number]) => {
    const n = answers.indexOf(choice.answer) + 1;
    return (
      <Button
        key={choice.answer}
        ref={n === 1 ? firstChoice : undefined}
        variant={choice.primary ? "primary" : "secondary"}
        className="!h-auto min-h-8 py-1 text-start wrap-anywhere"
        aria-keyshortcuts={String(n)}
        onClick={(event) => press(event, choice.answer)}
      >
        {labelFor(choice)}
        {digit(n)}
      </Button>
    );
  };

  return (
    <div ref={card} tabIndex={-1} role="group" aria-live="polite" aria-label={t("approvalNeeded")} aria-describedby={askedId} data-approval={approval.id} className="mb-4 flex flex-col rounded-md border border-rule bg-surface-base p-4 outline-none">
      {/* In a low window the command gives way first and the answers never do. */}
      <div id={askedId} className="flex min-h-0 flex-col overflow-y-auto [&>p]:flex-none">
      <p ref={heading} className="flex items-start gap-2 text-[0.9375rem] leading-6 font-medium text-text-primary">
        <Icon name={careful ? "shield-warning" : "shield"} size={18} className={`mt-[3px] flex-shrink-0 ${careful ? "text-warn" : "text-text-tertiary"}`} />
        <span className={`min-w-0 wrap-anywhere ${unsaid ? "invisible" : ""}`}>{question}</span>
      </p>
      {askedBy && <p className="line-clamp-2 ps-[26px] text-[0.8125rem] leading-5 wrap-anywhere text-text-secondary">{t("askedBySubagent").replace("{name}", () => plainly(askedBy))}</p>}
      {command && outside && <p className="mt-1 ps-[26px] text-[0.8125rem] leading-5 text-warn">{t("approvalOutside")}</p>}
      {command && approval.concern && <p className="mt-1 ps-[26px] text-[0.8125rem] leading-5 text-text-primary">{t(CONCERN_KEY[approval.concern])}</p>}

      {typing && target == null ? (
        <p className="mt-2 text-[0.8125rem] text-text-secondary">{t("approvalTaskInputEmpty")}</p>
      ) : (
        shown && change ? (
          <>
            {fileName(shown) !== shown && <p className="mt-1 ps-[26px] font-mono text-[0.75rem] text-text-secondary break-all">{shown}</p>}
            {!change.waiting && (
              <div className="mt-2">
                <DiffBlock before={change.before} after={change.after} asked={change} t={t} />
              </div>
            )}
          </>
        ) : shown && (
          <pre tabIndex={0} dir="ltr" className="mt-3 max-h-60 min-h-9 overflow-auto outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-focus rounded-sm bg-surface-tint px-3 py-2 font-mono text-[0.8125rem] leading-5 whitespace-pre-wrap wrap-anywhere text-text-primary">
            {command ? <CoveredCommand command={shown} starts={showsMore ? (approval.allows ?? []) : []} lit={pointsAtWider} /> : shown}
          </pre>
        )
      )}
      {command && (
        <>
          {lines > MANY_LINES && <p className="mt-2 text-[0.8125rem] text-text-secondary">{t("approvalLines").replace("{n}", String(lines))}</p>}
          {fallback?.why && <p className="mt-2 text-[0.8125rem] text-text-secondary">{fallback.why}</p>}
          {fallback?.body && <p className="mt-1 text-[0.8125rem] text-text-secondary">{fallback.body}</p>}
        </>
      )}
      </div>

      <div className="mt-4 flex flex-none flex-wrap items-center gap-2">
        {direct.map(answerButton)}
        {answerButton({ answer: "no", label: fallback ? t("approvalNo") : "approvalNo" })}
        {wider.length > 0 && (
          <Button
            variant="ghost"
            className="ms-auto"
            aria-expanded={showsMore}
            iconEnd={<Icon name="caret-down" size={12} className={`transition-transform ${showsMore ? "rotate-180" : ""}`} />}
            onClick={() => {
              moved();
              setShowsMore(!showsMore);
            }}
          >
            {t("more")}
          </Button>
        )}
      </div>
      {showsMore && (
        <div
          className="mt-2 flex flex-none flex-wrap items-center gap-2 fade-in"
          onPointerOver={(event) => setPointsAtWider((event.target as Element).closest("button") !== null)}
          onPointerLeave={() => setPointsAtWider(false)}
          onFocus={() => setPointsAtWider(true)}
          onBlur={() => setPointsAtWider(false)}
        >
          {wider.map(answerButton)}
        </div>
      )}
    </div>
  );
}
