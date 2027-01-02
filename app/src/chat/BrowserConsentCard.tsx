import { useEffect, useId, useRef, useState } from "react";
import { Button, Icon } from "../ui";
import { underLayer } from "../ui/overlays";
import { useSettled } from "./useSettled";
import type { BrowserConsentAsk, BrowserConsentReason } from "../types";

type Choice = "once" | "session" | "deny";

const REASONS: Record<BrowserConsentReason["kind"], string> = {
  risky: "browserReasonRisky",
  form: "browserReasonForm",
  enter: "browserReasonEnter",
  frame: "browserReasonFrame",
  unnamed: "browserReasonUnnamed",
  space: "browserReasonSpace",
};

interface CardProps {
  ask: BrowserConsentAsk;
  /** Which chat asks, when it is not the one on screen. */
  from?: string;
  /** Whether it was the only question when it came. */
  alone: boolean;
  onSettled: (id: string) => void;
  t: (key: string) => string;
}

function BrowserConsentCard({ ask, from, alone, onSettled, t }: CardProps) {
  const [sending, setSending] = useState(false);
  const settled = useSettled(ask.id);
  const card = useRef<HTMLDivElement>(null);
  const askedId = useId();
  // Beside another question it leaves the focus alone.
  const takesFocus = useRef(alone);

  // The card takes the focus and not its first button, where an Enter meant for something else would allow a payment.
  useEffect(() => {
    if (takesFocus.current && document.activeElement === document.body && !underLayer(card.current)) card.current?.focus({ preventScroll: false });
  }, []);

  const answer = async (choice: Choice, clicks: number) => {
    // The second click of a double click lands on the question that moved into the answered one's place.
    if (clicks > 1) return;
    setSending(true);
    try {
      await window.draggy?.browserAgent.answerConsent(ask.id, choice);
    } finally {
      onSettled(ask.id);
    }
  };

  const { reason } = ask;
  const sentence = t(REASONS[reason.kind]).replace("{name}", () => (reason.kind === "risky" ? reason.name : ""));

  return (
    <div
      ref={card}
      tabIndex={-1}
      role="alertdialog"
      aria-live="polite"
      aria-label={t("approvalNeeded")}
      aria-describedby={askedId}
      data-consent={ask.id}
      className="shrink-0 rounded-lg border border-rule bg-surface-base p-4 shadow-elev-1 outline-none"
    >
      <div id={askedId}>
        <p className="flex items-start gap-2 text-[0.9375rem] leading-6 font-medium text-text-primary">
          <Icon name="shield-warning" size={18} className="mt-[3px] flex-shrink-0 text-warn" />
          <span className="min-w-0 wrap-anywhere">{t("browserConsentAction").replace("{site}", () => ask.host)}</span>
        </p>
        {from && <p className="truncate ps-[26px] text-[0.8125rem] leading-5 text-text-secondary">{from}</p>}
        <p className="mt-1 ps-[26px] text-[0.8125rem] leading-5 wrap-anywhere text-text-primary">{sentence}</p>
      </div>

      <div inert={!settled} className="mt-4 flex flex-wrap items-center gap-2">
        {/* The bright button covers this one press and no later payment on the site. */}
        <Button variant="primary" disabled={sending} onClick={(event) => answer("once", event.detail)}>
          {t("allowOnce")}
        </Button>
        <Button variant="secondary" disabled={sending} onClick={(event) => answer("deny", event.detail)}>
          {t("approvalNo")}
        </Button>
        <Button variant="ghost" className="ms-auto !h-auto min-h-8 py-1" disabled={sending} onClick={(event) => answer("session", event.detail)}>
          {t("browserConsentSession")}
        </Button>
      </div>
    </div>
  );
}

interface CardsProps {
  questions: BrowserConsentAsk[];
  /** The chat on screen. */
  chatId: string | null;
  titleOf: (chatId: string) => string | undefined;
  onSettled: (id: string) => void;
  t: (key: string) => string;
}

/** The browser agent asking before it pays, deletes, sends or submits: allow once, for the session, or deny. Every open question has
 * its own card above the message box, in any chat. */
export default function BrowserConsentCards({ questions, chatId, titleOf, onSettled, t }: CardsProps) {
  if (questions.length === 0) return null;

  const askingChat = (asking: string | undefined) => {
    if (!asking || asking === chatId) return undefined;
    const title = titleOf(asking);
    return title ? t("browserConsentFrom").replace("{chat}", () => title) : t("browserConsentFromOther");
  };

  return (
    // In a low window these scroll, so the message box, or a permission asked in its place, keeps its buttons in sight.
    <div className="z-10 flex min-h-0 w-full flex-col bg-surface-canvas px-4">
      {/* The newest is on top: the box grows upwards, so the buttons of the others stay where they are. */}
      <div className="mx-auto mb-2 flex max-h-[50vh] min-h-0 w-full max-w-[var(--chat-column)] flex-col-reverse gap-2 overflow-y-auto">
        {questions.map((ask) => (
          <BrowserConsentCard key={ask.id} ask={ask} from={askingChat(ask.chatId)} alone={questions.length === 1} onSettled={onSettled} t={t} />
        ))}
      </div>
    </div>
  );
}
