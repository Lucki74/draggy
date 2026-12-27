import { createContext, useContext, useState } from "react";

/** How much of a turn's work the transcript shows. Normal takes one line for the steps between two pieces of text,
 * Thinking lists them with the thoughts open in their boxes, Verbose opens everything in full. */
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

/** The view a chat shows: the last one picked in any chat, else the one an older version saved with this chat. */
export const viewOf = (picked: TranscriptView | undefined, chat: { view?: TranscriptView } | null | undefined): TranscriptView =>
  picked ?? chat?.view ?? "normal";

export const TranscriptViewContext = createContext<TranscriptView>("normal");

/** Counts each pick of a view, the one already shown included, so picking it again drops the clicks. */
export const TranscriptViewRevisionContext = createContext(0);

export const useTranscriptView = () => useContext(TranscriptViewContext);

/** How far a row is open: its line alone, a box of limited height that scrolls inside, or all of it. */
export type RowDepth = "line" | "box" | "full";

/** What a row is, which decides how far each view opens it. A quiet row opens only on a click. */
type RowKind = "thought" | "step" | "quiet";

const RESTING_DEPTH: Record<TranscriptView, Record<RowKind, RowDepth>> = {
  normal: { thought: "line", step: "line", quiet: "line" },
  thinking: { thought: "box", step: "line", quiet: "line" },
  verbose: { thought: "full", step: "full", quiet: "line" },
};

export interface RowState {
  depth: RowDepth;
  setDepth: (next: RowDepth) => void;
}

/** How far a row is open: where the view puts it, until a click says otherwise. */
export function useRow(kind: RowKind): RowState {
  const view = useTranscriptView();
  const [clicked, setDepth] = useViewOverride<RowDepth>();
  return { depth: clicked ?? RESTING_DEPTH[view][kind], setDepth };
}

/** A click that opens or folds a row, kept until the view or `resetKey` changes or a view is picked.
 * null means the row follows the view. */
export function useViewOverride<T = boolean>(resetKey?: string | boolean): [T | null, (next: T | null) => void] {
  const view = useTranscriptView();
  const revision = useContext(TranscriptViewRevisionContext);
  const key = `${view}:${resetKey ?? ""}:${revision}`;
  const [state, setState] = useState<{ key: string; value: T | null }>({ key, value: null });
  const setOverride = (next: T | null) => setState({ key, value: next });
  if (state.key !== key) {
    setState({ key, value: null });
    return [null, setOverride];
  }
  return [state.value, setOverride];
}
