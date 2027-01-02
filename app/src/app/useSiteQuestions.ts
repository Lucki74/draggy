import { useCallback, useEffect, useState } from "react";
import type { BrowserConsentAsk } from "../types";

/** Every question of the browser agent that waits for an answer, oldest first. Kept by the shell, so a question asked
 * while another chat, a file or the settings are on screen is still there afterwards. */
export function useSiteQuestions(): { questions: BrowserConsentAsk[]; settle: (id: string) => void } {
  const [questions, setQuestions] = useState<BrowserConsentAsk[]>([]);
  const settle = useCallback((id: string) => setQuestions((open) => open.filter((one) => one.id !== id)), []);

  useEffect(
    () =>
      window.draggy?.browserAgent?.onConsent?.((event) => {
        if ("settled" in event) settle(event.id);
        else setQuestions((open) => [...open.filter((one) => one.id !== event.id), event]);
      }),
    [settle],
  );

  return { questions, settle };
}
