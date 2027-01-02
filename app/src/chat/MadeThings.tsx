import type { ComponentType } from "react";
import { CommandFiles } from "./CommandFiles";
import { MadePictures } from "./MadePictures";
import type { SearchStep } from "../types";

export interface MadeThingsProps {
  messageId: string;
  steps: SearchStep[];
  /** The text on screen, which may show some of them already. */
  drawn: string[];
}

/** What each kind of step makes for the reader to see, and what draws it below the answer. */
const DRAWN_BELOW: Partial<Record<SearchStep["type"], ComponentType<MadeThingsProps>>> = {
  image: MadePictures,
  command: CommandFiles,
};

/** What a finished reply made and its text does not show, so nothing is left folded away in its step. */
export function MadeThings(props: MadeThingsProps) {
  return Object.entries(DRAWN_BELOW).map(([type, Below]) =>
    props.steps.some((step) => step.type === type) ? <Below key={type} {...props} /> : null,
  );
}
export default MadeThings;
