import { useMemo, useState } from "react";
import { CommandPalette, type CommandPaletteProps, type PaletteItem } from "../ui/CommandPalette";
import type { ChatSession } from "../types";
import { LastStopLine, LastStopMark } from "./LastStopLine";
import { lastStop } from "./lastStop";
import { PalettePreview } from "./PalettePreview";
import { dayGroups, sortSessions } from "./sessionView";
import { useReadChats } from "./useReadChats";

/** As many as the dialog shows without scrolling. */
const RECENT_CHATS = 6;

interface SearchDialogProps extends Omit<CommandPaletteProps, "recent" | "preview"> {
  /** Whether it opens on every command instead of the recent chats. */
  commands: boolean;
  sessions: ChatSession[];
  /** Left out of the recent chats, so the shortcut and Enter go back to the one before it. */
  chatOnScreen: string | null;
  chatEntry: (session: ChatSession, category: string) => PaletteItem;
  language: string;
}

/** The search dialog: the chats last used and where each stopped, with a look inside the highlighted one. Reading
 * them happens here and not in the shell, which would draw the whole window again for each. */
export function SearchDialog({ commands, sessions, chatOnScreen, chatEntry, language, ...palette }: SearchDialogProps) {
  const { open, t } = palette;
  const listing = open && !commands;
  // Chosen once as it opens: a chat that gets an answer meanwhile must not move under the highlight or the mouse.
  const [listed, setListed] = useState<{ id: string; day: string }[] | null>(null);
  if (listing !== Boolean(listed)) {
    const days = dayGroups(t);
    const last = () => sortSessions(sessions, "activity").filter((session) => session.id !== chatOnScreen).slice(0, RECENT_CHATS);
    setListed(listing ? last().map(({ id, updatedAt }) => ({ id, day: days.find((day) => updatedAt >= day.from)!.label })) : null);
  }
  const recentChats = useReadChats(useMemo(() => (listed ?? []).flatMap(({ id }) => sessions.find((session) => session.id === id) ?? []), [listed, sessions]));
  const recent = recentChats.map((session): PaletteItem => {
    const stop = lastStop(session, language, t);
    const entry = chatEntry(session, listed!.find(({ id }) => id === session.id)!.day);
    return { ...entry, mark: <LastStopMark stop={stop} />, detail: <LastStopLine stop={stop} /> };
  });

  return (
    <CommandPalette
      {...palette}
      recent={recent}
      preview={(item) => {
        const isShown = (session: ChatSession) => `session-${session.id}` === item.id;
        const recentOne = recentChats.find(isShown);
        return <PalettePreview key={item.id} item={item} chat={recentOne ?? sessions.find(isShown)} beingRead={Boolean(recentOne)} language={language} t={t} />;
      }}
    />
  );
}
