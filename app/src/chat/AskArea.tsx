import type { ReactNode } from "react";
import { Button, Icon } from "../ui";
import type { OpenAsk } from "./askPlace";
import { AtMessageBox } from "./AtMessageBox";
import QuestionCard from "./QuestionCard";

interface AskAreaProps {
  asks: OpenAsk[];
  /** The message box made room, so this offers the way back to it. */
  boxAway: boolean;
  digitsWrite: boolean;
  draw: (ask: OpenAsk) => ReactNode;
  onStop: () => void;
  onWriteBeside: () => void;
  t: (key: string) => string;
}

/** What the running turn asks, in the place of the message box: the first request, and how many wait behind it. */
export function AskArea({ asks, boxAway, digitsWrite, draw, onStop, onWriteBeside, t }: AskAreaProps) {
  const [asked] = asks;
  const behind = asks.length - 1;
  return (
    <>
      {/* Always there, so a screen reader hears when something is asked. */}
      <p role="status" className="sr-only">{asked ? t("askWaiting") : ""}</p>
      <div className={asked ? "px-4 pt-2 pb-4 bg-surface-canvas z-10" : ""}>
        <div data-ask-place data-digits-write={digitsWrite || undefined} className="mx-auto max-w-[var(--chat-column)]">
          {asked && (
            <AtMessageBox key={asked.step.id} id={asked.step.id}>
              {asked.step.type === "question" ? <QuestionCard step={asked.step} t={t} /> : draw(asked)}
            </AtMessageBox>
          )}
        </div>
        {(boxAway || behind > 0) && (
          <div className="mx-auto mt-2 flex min-h-7 max-w-[var(--chat-column)] items-center justify-between gap-2">
            <span className="ps-3 text-[0.75rem] text-text-tertiary">{behind > 0 && t("askBehind").replace("{n}", String(behind))}</span>
            {boxAway && (
              <span className="flex items-center gap-1">
                <Button variant="ghost" size="dense" icon={<Icon name="stop" size={14} />} onClick={(event) => event.detail < 2 && onStop()}>
                  {t("stopGenerating")}
                </Button>
                <Button variant="ghost" size="dense" icon={<Icon name="pencil-simple" size={14} />} onClick={onWriteBeside}>
                  {t("askWriteMessage")}
                </Button>
              </span>
            )}
          </div>
        )}
      </div>
    </>
  );
}
