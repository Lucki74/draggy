import type { LastStop } from "./lastStop";
import { StatusDot } from "../ui/StatusDot";
import { Spark } from "../ui/signature/Spark";
import { Icon } from "../ui";

/** The mark before a chat: it asks, it works, or the last thing it did. */
export function LastStopMark({ stop }: { stop: LastStop | null }) {
  if (stop?.state === "asks") return <StatusDot status="warn" />;
  if (stop?.state === "works") return <Spark />;
  return <Icon name={stop?.icon ?? "chat-circle"} size={16} className="text-text-tertiary" />;
}

export function LastStopLine({ stop }: { stop: LastStop | null }) {
  return (
    <span className={`flex min-w-0 gap-2 text-[0.75rem] leading-4 ${stop?.state === "asks" ? "text-warn" : "text-text-tertiary"}`}>
      <span className="truncate">{stop?.text || "\u00a0"}</span>
      {stop && stop.added + stop.removed > 0 && (
        <span dir="ltr" className="flex-shrink-0 tabular-nums">
          {stop.added > 0 && <span className="text-ok">+{stop.added} </span>}
          {stop.removed > 0 && <span className="text-danger">−{stop.removed}</span>}
        </span>
      )}
    </span>
  );
}
