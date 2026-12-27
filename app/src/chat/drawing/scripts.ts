import { useContext } from "react";
import type { AppSettings } from "../../types";
import { ProjectRootContext } from "../openFileContext";
import { TurnSettingsContext } from "../turnSettings";
import type { HtmlDrawing } from "../htmlDrawing";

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

/** Whether a page shows itself before its code. What is left of one without its scripts looks broken, and one from a
 * project may need the files next to it. */
export function useStartsDrawn(): (drawing: HtmlDrawing | null) => boolean {
  const runs = useDrawingScripts();
  const isInProject = useContext(ProjectRootContext) !== null;
  return (drawing) => Boolean(drawing && (drawing.hasScripts ? runs && !isInProject && drawing.hasOwnLook : drawing.isFinished));
}
