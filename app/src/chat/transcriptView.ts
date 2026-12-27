import { createContext, useContext, useState } from "react";

/** How much of a turn's work the transcript shows. Normal folds work and hides finished
 * thinking, Thinking adds the thinking rows, Verbose opens everything. */
export type TranscriptView = "normal" | "thinking" | "verbose";

export const TRANSCRIPT_VIEWS: readonly TranscriptView[] = ["normal", "thinking", "verbose"];

/** Each view's name, as a translation key. */
export const TRANSCRIPT_VIEW_LABEL = {
  normal: "transcriptNormal",
  thinking: "transcriptThinking",
  verbose: "transcriptVerbose",
} as const;

/** The view after this one, as Ctrl+O steps through them. */
export const nextView = (view: TranscriptView): TranscriptView =>
  TRANSCRIPT_VIEWS[(TRANSCRIPT_VIEWS.indexOf(view) + 1) % TRANSCRIPT_VIEWS.length];

export const TranscriptViewContext = createContext<TranscriptView>("normal");

/** Counts each pick of a view, the one already shown included, so picking it again drops the clicks. */
export const TranscriptViewRevisionContext = createContext(0);

export const useTranscriptView = () => useContext(TranscriptViewContext);

/** A click that opens or folds a row, kept until the view or `resetKey` changes or a view is picked.
 * null means the row follows the view. */
export function useViewOverride(resetKey?: string | boolean): [boolean | null, (next: boolean | null) => void] {
  const view = useTranscriptView();
  const revision = useContext(TranscriptViewRevisionContext);
  const key = `${view}:${resetKey ?? ""}:${revision}`;
  const [state, setState] = useState<{ key: string; value: boolean | null }>({ key, value: null });
  const setOverride = (next: boolean | null) => setState({ key, value: next });
  if (state.key !== key) {
    setState({ key, value: null });
    return [null, setOverride];
  }
  return [state.value, setOverride];
}
