import type { SceneState } from "./scene";

/** What the two frames of a drawing have in common: the picture without scripts, and the page with them. */
export interface FrameProps {
  /** How tall the frame is. */
  height: number;
  /** Laid out but not seen yet, as a draft still stands in its place. */
  isHidden: boolean;
  /** Nothing of the draft lies over it any more. */
  isClear: boolean;
  onHeight: (height: number) => void;
  /** Stops the scenes of the draft, for this frame to go on from where they are. */
  holdScenes: () => Promise<SceneState[]>;
  onShown: () => void;
  t: (key: string) => string;
}

export const FRAME = "absolute inset-x-0 top-0 w-full border-0";
