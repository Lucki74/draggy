import { memo } from "react";
import { motion } from "framer-motion";
import { translations } from "./../translations";
import { shownSlot } from "../agent/turnHistory";
import { shownQuestion } from "./shownQuestion";
import UserTurn from "./UserTurn";
import AssistantTurn from "./AssistantTurn";
import TaskNotice from "./TaskNotice";
import ErrorHelpButton from "./ErrorHelpButton";
import type {
  ApprovalAnswer,
  AppSettings,
  Message,
} from "./../types";

export interface MessageItemProps {
  msg: Message;
  idx: number;
  isGenerating: boolean;
  isLast: boolean;
  /** The skill offer that follows this reply, shown as an icon in its actions. */
  skillOffer?: Message;
  onRegenerate: (index: number) => void;
  onResume?: () => void;
  onSwitchVersion: (messageIndex: number, versionIndex: number) => void;
  copiedIndex: number | null;
  copyToClipboard: (text: string, idx: number, isReply?: boolean) => void;
  settings: AppSettings;
  onEditMessage: (messageIndex: number, newContent: string) => void;
  onFork?: (index: number) => void;
  onRewind?: (index: number) => void;
  onApproval?: (approvalId: string, answer: ApprovalAnswer) => void;
  onRevert?: (checkpointId: number) => Promise<boolean>;
  chatId?: string;
  /** False for a message that was already there when the chat opened. */
  arrives?: boolean;
}

// Single conversation turn and attached steps. Memoization avoids re-rendering earlier turns.
const MessageItem = memo(
  ({
    msg,
    idx,
    isGenerating,
    isLast,
    skillOffer,
    onRegenerate,
    onResume,
    onSwitchVersion,
    copiedIndex,
    copyToClipboard,
    settings,
    onEditMessage,
    onFork,
    onRewind,
    onApproval,
    onRevert,
    chatId,
    arrives = true,
  }: MessageItemProps) => {
    const t = (key: string) => {
      return (
        translations[settings.language]?.[key] || translations["en"][key] || key
      );
    };

    const totalVersions = (msg.versions?.length || 0) + 1;
    const currentVersionIndex = shownSlot(msg);
    const forkDisabled = isGenerating;

    const displayMsg =
      msg.versions && currentVersionIndex < msg.versions.length
        ? msg.versions[currentVersionIndex]
        : msg;

    const text = displayMsg.textContent ?? displayMsg.content;
    const steps = displayMsg.steps || [];
    const live = isLast && msg.role === "assistant";

    return (
      <motion.div
        key={msg.id}
        initial={arrives && { opacity: 0, y: 10 }}
        animate={{ opacity: 1, y: 0 }}
        className={`message-container group/msg flex max-w-[var(--chat-column)] mx-auto w-full ${
          msg.role === "user" && !msg.notice ? "justify-end" : "justify-start"
        }`}
      >
        <div className={`flex flex-col min-w-0 ${msg.role === "user" && !msg.notice ? "items-end w-full max-w-[85%]" : "items-stretch w-full"}`}>
          {msg.notice === "hook_note" ? (
            <div className="flex w-full flex-wrap items-center gap-x-3 gap-y-2">
              <p data-testid="hook-notice" role="status" className="min-w-0 flex-1 text-[0.8125rem] leading-5 text-warning">
                {msg.content}
              </p>
              <ErrorHelpButton text={msg.content} t={t} />
            </div>
          ) : msg.notice ? (
            <TaskNotice msg={msg} t={t} />
          ) : msg.role === "user" ? (
            <UserTurn
              msg={shownQuestion(msg)}
              idx={idx}
              text={text}
              onEditMessage={onEditMessage}
              onSwitchVersion={onSwitchVersion}
              onFork={onFork}
              onRewind={onRewind}
              forkDisabled={forkDisabled}
              copiedIndex={copiedIndex}
              copyToClipboard={copyToClipboard}
              totalVersions={totalVersions}
              currentVersionIndex={currentVersionIndex}
              t={t}
            />
          ) : (
            <AssistantTurn
              msg={msg}
              displayMsg={displayMsg}
              idx={idx}
              text={text}
              steps={steps}
              live={live}
              isGenerating={isGenerating}
              isLast={isLast}
              skillOffer={skillOffer}
              onRegenerate={onRegenerate}
              onResume={onResume}
              onSwitchVersion={onSwitchVersion}
              copiedIndex={copiedIndex}
              copyToClipboard={copyToClipboard}
              settings={settings}
              onApproval={onApproval}
              onRevert={onRevert}
              chatId={chatId}
              totalVersions={totalVersions}
              currentVersionIndex={currentVersionIndex}
              onFork={onFork}
              forkDisabled={forkDisabled}
              t={t}
            />
          )}
        </div>
      </motion.div>
    );
  },
  (prev, next) => {
    return (
      prev.msg === next.msg &&
      prev.idx === next.idx &&
      prev.isGenerating === next.isGenerating &&
      prev.isLast === next.isLast &&
      prev.skillOffer === next.skillOffer &&
      prev.copiedIndex === next.copiedIndex &&
      prev.chatId === next.chatId &&
      prev.onFork === next.onFork &&
      prev.onRewind === next.onRewind &&
      // Only what a message reads, avoiding re-renders when unrelated settings change.
      prev.settings.language === next.settings.language &&
      prev.settings.showMetrics === next.settings.showMetrics
    );
  },
);
export default MessageItem;
