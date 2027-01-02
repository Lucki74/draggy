import { useCallback, useMemo, useState, type ReactNode } from "react";
import { usePresence } from "./presence";
import { mediaKey, type MediaItem } from "./mediaItem";
import { MediaViewerContext, type MediaViewerApi } from "./openMedia";
import { MediaViewer } from "./MediaViewer";
import { ImageBatchDialog, type ImageRecipe } from "../chat/ImageBatchDialog";
import { uiText } from "../i18n";

interface Shown {
  /** Counts the openings, so a new one starts afresh. */
  id: number;
  items: MediaItem[];
  start: number;
  at: number;
  opener: HTMLElement | null;
}

/** Holds the one viewer of the app, over everything else. */
export function MediaProvider({ workspaceId, notify, children }: { workspaceId: string; notify: (problem: string) => void; children: ReactNode }) {
  const [shown, setShown] = useState<Shown | null>(null);
  const [isOpen, setIsOpen] = useState(false);
  const { present, leaving } = usePresence(isOpen);
  const [compared, setCompared] = useState<ImageRecipe | null>(null);

  const open = useCallback<MediaViewerApi["open"]>((item, opener, among) => {
    document.querySelectorAll<HTMLMediaElement>("video, audio").forEach((player) => {
      if (!player.paused) player.pause();
    });
    const key = mediaKey(item);
    // The same picture can be in a chat twice; stepping would otherwise stop at it and turn back.
    const items = [...new Map(among.map((one) => [mediaKey(one), one])).values()];
    const found = items.findIndex((one) => mediaKey(one) === key);
    if (found >= 0) items[found] = item;
    const start = Math.max(found, 0);
    setShown((was) => {
      // Pressed again on its way back, it turns around where it is.
      const same = was && was.opener === opener && mediaKey(was.items[was.start]) === key;
      return { id: same ? was.id : (was?.id ?? 0) + 1, items: found >= 0 ? items : [item], start, at: start, opener };
    });
    setIsOpen(true);
  }, []);

  const close = useCallback(() => setIsOpen(false), []);
  const step = useCallback(
    (by: number) => setShown((was) => (was && was.items[was.at + by] ? { ...was, at: was.at + by } : was)),
    [],
  );
  const api = useMemo(() => ({ open, workspaceId, notify }), [open, workspaceId, notify]);

  return (
    <MediaViewerContext.Provider value={api}>
      {children}
      {present && shown && (
        <MediaViewer
          key={shown.id}
          items={shown.items}
          at={shown.at}
          opener={shown.at === shown.start ? shown.opener : null}
          leaving={leaving}
          onStep={step}
          onClose={close}
          onCompare={(recipe) => {
            // The dialog replaces the viewer, whose zoom keys would otherwise take what is typed.
            close();
            setCompared(recipe);
          }}
        />
      )}
      {compared && <ImageBatchDialog recipe={compared} onClose={() => setCompared(null)} t={uiText} />}
    </MediaViewerContext.Provider>
  );
}
