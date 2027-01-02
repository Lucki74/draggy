import { useContext, useState, useSyncExternalStore } from "react";
import { createPortal } from "react-dom";
import { Button, Dialog } from "../ui";
import { composing } from "../ui/shortcuts";
import UserTurn from "./UserTurn";
import AssistantTurn from "./AssistantTurn";
import { TurnSettingsContext } from "./turnSettings";
import { defaultSettings } from "../app/settings";
import { isSubagentRunning, messageSubagent, pendingSubagentMessages, subscribeSubagentMessages } from "../agent/subagentStop";
import { copyText } from "../utils";
import { copyReply } from "./replyHtml";
import { logSwallow } from "../logger";
import { subagentMessages } from "./subagentMessages";
import type { ApprovalAnswer, SearchStep } from "../types";

const ignore = () => undefined;

/** A child run's whole conversation in the chat's own components. The user can message it and answer its approvals
 * while it runs; otherwise it is read only, apart from undoing the files it changed. */
export function SubagentChat({
  step,
  onClose,
  onApproval,
  onRevert,
  t,
}: {
  step: SearchStep;
  onClose: () => void;
  onApproval?: (approvalId: string, answer: ApprovalAnswer) => void;
  onRevert?: (checkpointId: number) => Promise<boolean>;
  t: (key: string) => string;
}) {
  const settings = useContext(TurnSettingsContext) ?? defaultSettings;
  const [draft, setDraft] = useState("");
  const [copied, setCopied] = useState<number | null>(null);
  const pending = useSyncExternalStore(subscribeSubagentMessages, () => pendingSubagentMessages(step.id));
  const running = useSyncExternalStore(subscribeSubagentMessages, () => isSubagentRunning(step.id));
  const messages = subagentMessages(step);
  const run = step.subagent;
  if (!messages || !run) return null;
  const [task, reply] = messages;
  const live = (run.status === "running" || run.status === "queued") && running;

  const copy = (text: string, index: number, isReply = false) => {
    void (isReply ? copyReply(text) : copyText(text))
      .then((done) => setCopied(done ? index : null))
      .catch((error: unknown) => logSwallow("chat", error, "the copy button stays as it was"));
  };
  const send = () => {
    if (messageSubagent(step.id, draft)) setDraft("");
  };

  // A message row contains its own layout, which would clip a dialog rendered inside it.
  return createPortal(
    <Dialog open onClose={onClose} title={run.label || run.task} closeLabel={t("closeDialog")} width={760}>
      <div role="log" aria-label={t("subagentConversation")} className="flex flex-col gap-4">
        <div className="group/msg flex w-full justify-end">
          <div className="flex w-full max-w-[85%] flex-col items-end">
            <UserTurn
              msg={task}
              idx={0}
              text={task.content}
              onSwitchVersion={ignore}
              copiedIndex={copied}
              copyToClipboard={copy}
              totalVersions={1}
              currentVersionIndex={0}
              t={t}
            />
          </div>
        </div>
        <div className="group/msg flex w-full flex-col">
          <AssistantTurn
            msg={reply}
            displayMsg={reply}
            idx={1}
            text={reply.content}
            steps={reply.steps ?? []}
            live={live}
            isGenerating={live}
            isLast={live}
            onRegenerate={ignore}
            onSwitchVersion={ignore}
            copiedIndex={copied}
            copyToClipboard={copy}
            settings={settings}
            onApproval={onApproval}
            onRevert={onRevert}
            totalVersions={1}
            currentVersionIndex={0}
            t={t}
          />
        </div>
      </div>
      {live ? (
        <div className="mt-4 flex flex-col gap-2">
          {pending.length > 0 && (
            <ul aria-label={t("subagentMessagesWaiting")} className="m-0 flex list-none flex-col gap-1 p-0 text-[0.8125rem] text-text-secondary">
              {pending.map((note, index) => (
                <li key={index} className="whitespace-pre-wrap wrap-anywhere">
                  <span className="me-1.5 text-text-tertiary">{t("subagentMessageWaiting")}</span>
                  {note}
                </li>
              ))}
            </ul>
          )}
          <div className="flex items-end gap-2 rounded-md bg-surface-raised px-3 py-2">
            <textarea
              rows={2}
              value={draft}
              onChange={(event) => setDraft(event.target.value)}
              onKeyDown={(event) => {
                if (composing(event) || event.key !== "Enter" || event.shiftKey) return;
                event.preventDefault();
                send();
              }}
              aria-label={t("subagentMessageLabel")}
              placeholder={t("subagentMessagePlaceholder")}
              dir="auto"
              className="min-w-0 flex-1 resize-none bg-transparent leading-6 text-text-primary outline-none"
              style={{ fontSize: "var(--chat-font-size)" }}
            />
            <Button variant="primary" size="dense" disabled={!draft.trim()} onClick={send}>
              {t("send")}
            </Button>
          </div>
        </div>
      ) : (
        <p role="status" className="m-0 mt-4 text-[0.75rem] text-text-tertiary">
          {t("subagentChatReadOnly")}
        </p>
      )}
    </Dialog>,
    document.body,
  );
}
export default SubagentChat;
