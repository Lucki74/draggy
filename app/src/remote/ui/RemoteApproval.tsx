import { useContext } from "react";
import ApprovalCard, { type ApprovalCardProps } from "../../chat/ApprovalCard";
import { MANY_LINES, plainly } from "../../chat/approvalDisplay";
import { fileName, useShownChange } from "../../chat/askedChange";
import DiffBlock from "../../chat/DiffBlock";
import { CONCERN_KEY } from "../../chat/concerns";
import { Icon } from "../../ui";
import { ProjectNameContext } from "./remoteContext";

/** A tool call waiting for an answer, with buttons a thumb can reach. Lasting approvals stay on the PC. */
export function RemoteApproval(props: ApprovalCardProps) {
  const { step, t, onAnswer } = props;
  const project = useContext(ProjectNameContext);
  const approval = step.approval;
  const change = useShownChange(step.answer ? undefined : approval?.change, approval?.target ?? "");
  if (!approval || step.answer || !onAnswer) return <ApprovalCard {...props} />;

  const command = approval.kind === "command";
  const target = approval.target ? plainly(approval.target) : null;
  const lines = target?.split("\n").length ?? 0;
  const outside = !approval.sandbox && (approval.outside || approval.tool === "request_outside_sandbox");
  const typing = approval.tool === "task_input";
  // A commit counts as a command, but has no command line to show.
  const line = command && (typing || target != null);
  const remembers = !approval.sandbox && (approval.allows ? approval.allows.length > 0 : !command);
  const notes = [
    command && lines > MANY_LINES ? t("approvalLines").replace("{n}", String(lines)) : "",
    command && outside ? t("approvalOutside") : "",
    command && approval.concern ? t(CONCERN_KEY[approval.concern]) : "",
    approval.sandbox ? t("remoteOutsideSandbox") : project ? t("remoteOnPc").replace("{project}", project) : "",
  ].filter(Boolean);

  return (
    <div role="group" aria-live="polite" aria-label={t("approvalNeeded")} data-approval={approval.id} className="r-ask">
      <h3>
        <Icon name={approval.concern || approval.sandbox || outside ? "shield-warning" : "shield"} size={20} />
        {change && target ? t(change.title).replace("{name}", () => fileName(target)) : line ? t(typing ? "approvalTaskInput" : "remoteAskCommand") : t("remoteAskTool")}
      </h3>
      {command && typing && target == null ? (
        <p>{t("approvalTaskInputEmpty")}</p>
      ) : change && target ? (
        <>
          {fileName(target) !== target && <p className="font-mono break-all">{target}</p>}
          <DiffBlock before={change.before} after={change.after} asked={change} t={t} />
        </>
      ) : (
        <pre>{line ? target : [approval.tool, target, approval.given && plainly(approval.given)].filter(Boolean).join("\n")}</pre>
      )}
      {notes.map((note) => (
        <p key={note}>{note}</p>
      ))}
      <div className="r-acts" data-once={remembers ? undefined : ""}>
        <button type="button" className="r-btn r-go" onClick={() => onAnswer(approval.id, "once")}>
          {t("allowOnce")}
        </button>
        {remembers && (
          <button type="button" className="r-btn" onClick={() => onAnswer(approval.id, "task")}>
            {t("remoteThisSession")}
          </button>
        )}
        <button type="button" className="r-btn" onClick={() => onAnswer(approval.id, "no")}>
          {t("remoteDeny")}
        </button>
      </div>
    </div>
  );
}
