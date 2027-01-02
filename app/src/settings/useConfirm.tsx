import { useState, type ReactNode } from "react";
import { ConfirmDialog } from "./Controls";

export interface Question {
  title: string;
  body: string;
  confirmLabel: string;
  onConfirm: () => void;
}

/** The app's confirmation for a page with one or more buttons that delete: `ask` opens it, and the page draws `dialog`. */
export function useConfirm(t: (key: string) => string): { ask: (question: Question) => void; dialog: ReactNode } {
  const [question, setQuestion] = useState<Question | null>(null);
  const close = () => setQuestion(null);
  return {
    ask: setQuestion,
    dialog: question && (
      <ConfirmDialog
        title={question.title}
        body={question.body}
        confirmLabel={question.confirmLabel}
        cancelLabel={t("cancel")}
        onCancel={close}
        onConfirm={() => {
          close();
          question.onConfirm();
        }}
      />
    ),
  };
}
