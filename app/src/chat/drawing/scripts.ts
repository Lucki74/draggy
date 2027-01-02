import { useContext } from "react";
import type { AppSettings } from "../../types";
import { AsksForCodeContext } from "../asksForCode";
import { ProjectRootContext } from "../openFileContext";
import { TurnSettingsContext } from "../turnSettings";
import { MAX_CHARS, type HtmlDrawing } from "../htmlDrawing";
import { hasOwnLook, mayGetLook, startsSeen } from "../rawHtml";

/** Whether the scripts of a drawing in the chat run. */

type System = "linux" | "macos" | "windows";

/** A system gets its scripts once the frame has been checked in its own web view. */
const RUNS_ON: Record<System, boolean> = { linux: true, macos: false, windows: false };

function system(): System {
  if (/Windows/i.test(navigator.userAgent)) return "windows";
  return /Macintosh|Mac OS X/i.test(navigator.userAgent) ? "macos" : "linux";
}

/** Not on a paired device: a frame is served by the app itself. */
export const canRunDrawingScripts = (): boolean => RUNS_ON[system()] && Boolean(window.draggy?.widgets);

export const runsDrawingScripts = (settings: Pick<AppSettings, "drawingScripts"> | null): boolean =>
  settings?.drawingScripts !== false && canRunDrawingScripts();

export const useDrawingScripts = (): boolean => runsDrawingScripts(useContext(TurnSettingsContext));

/** Whether a page shows itself before its code. One with scripts from a project may need the files next to it, and one
 * whose scripts may not run is shown if there is something to see without them. Without a look of its own it is code in a
 * project, and for someone who asked for code. */
export function useStartsDrawn(): (drawing: HtmlDrawing | null) => boolean {
  const runs = useDrawingScripts();
  const isInProject = useContext(ProjectRootContext) !== null;
  const wantsCode = useContext(AsksForCodeContext);
  return (drawing) => {
    if (!drawing || (drawing.hasScripts && isInProject)) return false;
    if (!drawing.hasOwnLook && (isInProject || wantsCode)) return false;
    return drawing.showsWithoutScripts || (runs && (drawing.hasOwnLook || drawing.hasScripts));
  };
}

/** Nothing yet but comments and a part of the first tag. */
const BEFORE_FIRST_TAG = /^\s*(?:<!--(?:(?!-->)[^])*-->\s*)*(?:<(?:!--(?:(?!-->)[^])*|(?!!--)(?:"[^"]*"|'[^']*'|[^'">])*(?:"[^"]*|'[^']*)?))?$/;

/** `nothing` for the moment before the first tag is there. `outline`: something is coming, but it may turn out to be
 * code. */
export type Showing = "nothing" | "outline" | "drawing" | "code";

/** How a page shows while it is written. One from a project shows its code until it is whole. */
export function useShowsWhileWriting(): (source: string) => Showing {
  const isInProject = useContext(ProjectRootContext) !== null;
  const wantsCode = useContext(AsksForCodeContext);
  return (source) => {
    if (isInProject || source.length > MAX_CHARS) return "code";
    if (hasOwnLook(source)) return "drawing";
    if (BEFORE_FIRST_TAG.test(source)) return "nothing";
    if (!wantsCode) return startsSeen(source) ? "drawing" : "outline";
    return mayGetLook(source) ? "outline" : "code";
  };
}
