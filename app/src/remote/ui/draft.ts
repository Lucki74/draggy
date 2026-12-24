import type { Attachment } from "../../types";

/** What is written but not sent yet, kept per session. */
export interface Draft {
  text: string;
  photos: Attachment[];
}

export const EMPTY_DRAFT: Draft = { text: "", photos: [] };
