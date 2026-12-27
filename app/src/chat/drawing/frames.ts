/** What the two frames of a drawing have in common: the picture without scripts, and the page with them. */
export interface FrameProps {
  /** How tall the frame is. */
  height: number;
  /** Laid out but not seen yet, as a draft still stands in its place. */
  isHidden: boolean;
  onHeight: (height: number) => void;
  onShown: () => void;
  t: (key: string) => string;
}

export const FRAME = "absolute inset-x-0 top-0 w-full border-0";
