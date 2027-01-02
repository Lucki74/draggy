import { backendError } from "../backendErrors";
import { Icon } from "../ui";
import { linkClass } from "./StepLine";

/** A line above the composer when only a chat's text could be read, not all of its attachments. */
export function ChatUnreadBanner({ reason, onRetry, t }: { reason: string; onRetry: () => void; t: (key: string) => string }) {
  return (
    <div
      role="status"
      className="mx-auto mb-2 flex w-full max-w-[var(--chat-column)] items-center gap-3 rounded-md bg-surface-raised/60 px-3 py-2 text-[0.8125rem] text-text-secondary"
    >
      <Icon name="warning" size={14} className="flex-none text-text-tertiary" />
      <span className="min-w-0 flex-1 break-words">{t("chatUnreadBanner").replace("{reason}", () => backendError(reason) ?? reason)}</span>
      <button type="button" onClick={onRetry} className={`${linkClass} flex-none`}>
        {t("retry")}
      </button>
    </div>
  );
}
