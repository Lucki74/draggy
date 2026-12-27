import { useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { restoreDraftFiles, saveDraftTexts } from "../chat/composerDrafts";
import { uiText } from "../i18n";
import { Toast } from "../ui/Toast";
import { registerOverlay } from "../ui/overlays";
import { onMac } from "../ui/shortcuts";
import { keepPlace } from "./place";
import { RELOAD_EVENT, isReloadKey, reloadInFront, reloadWindow } from "./reload";
import { lookForUnfinished, unfinished, type Unfinished } from "./unfinished";

const LABELS: Record<Unfinished, string> = {
  reply: "unfinishedReply",
  apiRequest: "unfinishedApiRequest",
  queuedFiles: "unfinishedQueuedFiles",
  terminal: "terminal",
  download: "download",
  noLimits: "noLimits",
  talk: "talk",
  dictation: "unfinishedDictation",
  text: "unfinishedText",
  files: "attachedFiles",
};

function listed(kinds: Unfinished[]): string {
  return [...new Set(kinds)]
    .map((kind) => {
      const count = kinds.filter((one) => one === kind).length;
      return count > 1 ? `${uiText(LABELS[kind])} (${count})` : uiText(LABELS[kind]);
    })
    .join(", ");
}

/** How often the open notice looks whether what it names has ended. */
const RECHECK_MS = 1000;

/** The reload key for the whole window, and the notice when a reload would cut something off. */
export function ReloadGuard() {
  const [held, setHeld] = useState<Unfinished[]>([]);
  const noticeRef = useRef<HTMLDivElement>(null);
  const open = held.length > 0;

  const reload = useCallback((anyway = false) => void reloadWindow({ anyway }).then(setHeld), []);

  const onKeyDown = useEffectEvent((event: KeyboardEvent) => {
    if (!isReloadKey(event)) return;
    const target = event.target instanceof Element ? event.target : null;
    // A shell searches its history with Ctrl+R, and programs in it use F5.
    if (!onMac() && target?.closest(".xterm")) return;
    // Taken in every case: WebView2 has a reload of its own that asks nobody.
    event.preventDefault();
    event.stopPropagation();
    if (!event.repeat) reloadInFront(() => reload(), target);
  });

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => onKeyDown(event);
    const onAsked = () => reload();
    // Capturing, so no field can keep the key from getting here.
    window.addEventListener("keydown", onKey, true);
    window.addEventListener(RELOAD_EVENT, onAsked);
    // The macOS menu, which has the key while the pane's native page does.
    const stopMenu = window.draggy?.onReloadKey?.(() => reloadInFront(() => reload()));
    // The web view's own menu can reload too, and asks nobody.
    const onLeave = () => {
      saveDraftTexts();
      keepPlace();
    };
    window.addEventListener("beforeunload", onLeave);
    void restoreDraftFiles();
    return () => {
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener(RELOAD_EVENT, onAsked);
      stopMenu?.();
      window.removeEventListener("beforeunload", onLeave);
    };
  }, [reload]);

  // What the notice names can end while it is open.
  useEffect(() => {
    if (!open) return;
    let closed = false;
    const recheck = async () => {
      await lookForUnfinished();
      if (!closed) setHeld((before) => (before.includes("files") ? before : unfinished()));
    };
    const timer = setInterval(() => void recheck(), RECHECK_MS);
    return () => {
      closed = true;
      clearInterval(timer);
    };
  }, [open]);

  // The pane's native page is drawn above all HTML, so it steps aside where the notice is.
  useEffect(() => {
    if (!open || !document.querySelector("[data-browser-body]")) return;
    return registerOverlay(() => noticeRef.current?.firstElementChild?.getBoundingClientRect() ?? null);
  }, [open]);

  return (
    <div ref={noticeRef}>
      <Toast
        open={open}
        onClose={() => setHeld([])}
        title={uiText("reloadHeld")}
        description={listed(held)}
        action={{
          label: uiText("reloadAnyway"),
          onClick: () => {
            setHeld([]);
            reload(true);
          },
        }}
      />
    </div>
  );
}
