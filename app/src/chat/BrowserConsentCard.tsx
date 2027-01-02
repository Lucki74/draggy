import { useEffect, useRef, useState } from "react";
import { Button } from "../ui";
import { underLayer } from "../ui/overlays";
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
  const firstChoice = useRef<HTMLButtonElement>(null);
  // Beside another question it leaves the focus alone, or an Enter meant for that one would allow this one.
  const takesFocus = useRef(alone);

  useEffect(() => {
    // Only when nothing has the focus: taken from a permission card, the Enter meant for that would allow this too.
    if (takesFocus.current && document.activeElement === document.body && !underLayer(firstChoice.current)) firstChoice.current?.focus({ preventScroll: false });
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

  const question = t("browserConsentAction");
  const { reason } = ask;
  const sentence = t(REASONS[reason.kind]).replace("{name}", () => (reason.kind === "risky" ? reason.name : ""));

  return (
    <div
      role="alertdialog"
      aria-live="polite"
      aria-label={question}
      data-consent={ask.id}
      className="shrink-0 rounded-md border border-rule-strong bg-surface-base p-4"
    >
      {from && <p className="mb-1 truncate text-[0.8125rem] text-text-secondary">{from}</p>}
      <p className="text-[0.8125rem] text-warn">{question}</p>
      <p className="mt-2 text-[0.9375rem] font-medium text-text-primary break-all">{ask.host}</p>
      <p className="mt-1 text-[0.8125rem] text-text-secondary break-words">{sentence}</p>

      <div className="mt-4 flex flex-wrap items-center gap-2">
        {/* The bright button, which also takes the focus, covers this one press and no later payment on the site. */}
        <Button ref={firstChoice} variant="primary" size="dense" disabled={sending} onClick={(event) => answer("once", event.detail)}>
          {t("browserConsentOnce")}
        </Button>
        <Button variant="secondary" size="dense" disabled={sending} onClick={(event) => answer("session", event.detail)}>
          {t("browserConsentSession")}
        </Button>
        <Button variant="ghost" size="dense" className="!text-danger" disabled={sending} onClick={(event) => answer("deny", event.detail)}>
          {t("browserConsentDeny")}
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
