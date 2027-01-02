import { useContext } from "react";
import ApprovalCard, { type ApprovalCardProps } from "../../chat/ApprovalCard";
import { callInFull, MANY_LINES, plainly, questionFor } from "../../chat/approvalDisplay";
import { fileName, useShownChange } from "../../chat/askedChange";
import DiffBlock from "../../chat/DiffBlock";
import { CONCERN_KEY } from "../../chat/concerns";
import { useSettled } from "../../chat/useSettled";
import { Icon } from "../../ui";
import { ProjectNameContext } from "./remoteContext";

/** Where the call would run, which the person cannot see from another device. */
function usePlaceNotes({ step: { approval }, t }: ApprovalCardProps): string[] {
  const project = useContext(ProjectNameContext);
  if (approval?.sandbox) return [t("remoteOutsideSandbox")];
  return project ? [t("remoteOnPc").replace("{project}", () => project)] : [];
}

/** The app's own card, without the answers that stay on the computer. */
export function DeskApproval(props: ApprovalCardProps) {
  return <ApprovalCard {...props} remote={{ notes: usePlaceNotes(props) }} />;
}

/** A tool call waiting for an answer, with buttons a thumb can reach. Lasting approvals stay on the PC. */
export function RemoteApproval(props: ApprovalCardProps) {
  const { step, t, onAnswer } = props;
  const approval = step.approval;
  const placeNotes = usePlaceNotes(props);
  const settled = useSettled(approval?.id ?? "");
  const change = useShownChange(step.answer ? undefined : approval?.change, approval?.target ?? "");
  if (!approval || step.answer || !onAnswer) return <ApprovalCard {...props} />;

  const command = approval.kind === "command";
  const target = approval.target ? plainly(approval.target) : null;
  const lines = target?.split("\n").length ?? 0;
  const outside = !approval.sandbox && (approval.outside || approval.tool === "request_outside_sandbox");
  const typing = approval.tool === "task_input";
  const shown = callInFull(approval);
  const remembers = !approval.sandbox && (approval.allows ? approval.allows.length > 0 : !command);
  const notes = [
    command && lines > MANY_LINES ? t("approvalLines").replace("{n}", String(lines)) : "",
    command && outside ? t("approvalOutside") : "",
    command && approval.concern ? t(CONCERN_KEY[approval.concern]) : "",
    ...placeNotes,
  ].filter(Boolean);

  return (
    <div role="group" aria-live="polite" aria-label={t("approvalNeeded")} data-approval={approval.id} className="r-ask">
      <h3>
        <Icon name={approval.concern || approval.sandbox || outside ? "shield-warning" : "shield"} size={20} />
        {change && target ? t(change.title).replace("{name}", () => fileName(target)) : questionFor(approval, t)}
      </h3>
      {command && typing && target == null ? (
        <p>{t("approvalTaskInputEmpty")}</p>
      ) : change && target ? (
        <>
          {fileName(target) !== target && <p className="font-mono break-all">{target}</p>}
          <DiffBlock before={change.before} after={change.after} asked={change} t={t} />
        </>
      ) : (
        shown && <pre>{shown}</pre>
      )}
      {notes.map((note) => (
        <p key={note}>{note}</p>
      ))}
      <div inert={!settled} className="r-acts" data-once={remembers ? undefined : ""}>
        <button type="button" className="r-btn r-go" onClick={() => onAnswer(approval.id, "once")}>
          {t("allowOnce")}
        </button>
        {remembers && (
          <button type="button" className="r-btn" onClick={() => onAnswer(approval.id, "task")}>
            {t("allowForTask")}
          </button>
        )}
        <button type="button" className="r-btn" onClick={() => onAnswer(approval.id, "no")}>
          {t("approvalNo")}
        </button>
      </div>
    </div>
  );
}
