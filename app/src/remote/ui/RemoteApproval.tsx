import { useContext } from "react";
import ApprovalCard, { type ApprovalCardProps } from "../../chat/ApprovalCard";
import { CONCERN_KEY } from "../../chat/concerns";
import { Icon } from "../../ui";
import { ProjectNameContext } from "./remoteContext";

/** A tool call waiting for an answer, with buttons a thumb can reach. Lasting approvals stay on the PC. */
export function RemoteApproval(props: ApprovalCardProps) {
  const { step, t, onAnswer } = props;
  const project = useContext(ProjectNameContext);
  const approval = step.approval;
  if (!approval || step.answer || !onAnswer) return <ApprovalCard {...props} />;

  const command = approval.kind === "command";
  const remembers = !approval.sandbox && (!command || Boolean(approval.allows?.length));
  const notes = [
    command && approval.concern ? t(CONCERN_KEY[approval.concern]) : "",
    approval.sandbox ? t("remoteOutsideSandbox") : project ? t("remoteOnPc").replace("{project}", project) : "",
  ].filter(Boolean);

  return (
    <div role="group" aria-live="polite" aria-label={t("approvalNeeded")} data-approval={approval.id} className="r-ask">
      <h3>
        <Icon name={approval.concern || approval.sandbox ? "shield-warning" : "shield"} size={20} />
        {command ? t("remoteAskCommand") : t("remoteAskTool")}
      </h3>
      <pre>{command ? approval.target : [approval.tool, approval.target].filter(Boolean).join("\n")}</pre>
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
