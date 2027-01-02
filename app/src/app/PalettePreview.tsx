import Logo from "../Logo";
import { withImageTokens } from "../chat/AnswerImage";
import { visibleText } from "../chat/export";
import { SettledMarkdown } from "../chat/SettledMarkdown";
import { stepTotals } from "../chat/workSummary";
import { whenText } from "../settings/updatesState";
import type { ChatSession, Message } from "../types";
import { Icon, Kbd } from "../ui";
import type { PaletteItem } from "../ui/CommandPalette";
import { LastStopLine, LastStopMark } from "./LastStopLine";
import { lastStop } from "./lastStop";
import { useReadChats } from "./useReadChats";

/** As much of a long message as the pane can show. */
const SHOWN_CHARS = 1200;
const SHOWN_FILES = 3;

/** The last thing asked and what came back. */
function lastExchange(messages: Message[]) {
  const asked = messages.findLastIndex((message) => message.role === "user");
  return { asked: messages.at(asked < 0 ? messages.length : asked), reply: messages.slice(asked + 1).at(-1) };
}

/** The files a reply changed, each with the lines it added and removed. */
function changedFiles(reply: Message | undefined) {
  const files = new Map<string, { name: string; added: number; removed: number }>();
  for (const step of reply?.steps ?? []) {
    const totals = stepTotals(step);
    if (!totals || !step.filename) continue;
    const key = step.filepath ?? step.filename;
    const before = files.get(key) ?? { name: step.filename, added: 0, removed: 0 };
    files.set(key, { name: before.name, added: before.added + totals.added, removed: before.removed + totals.removed });
  }
  return [...files.entries()];
}

interface PalettePreviewProps {
  item: PaletteItem;
  /** The chat this entry opens, if it is one. */
  chat?: ChatSession;
  /** The caller reads this chat from disk, so it is not read here again. */
  beingRead?: boolean;
  language: string;
  t: (key: string) => string;
}

/** What the highlighted entry of the search dialog holds. Only for the eye: the list says the same to a screen reader. */
export function PalettePreview({ item, chat: listed, beingRead = false, language, t }: PalettePreviewProps) {
  const [read] = useReadChats(listed && !beingRead ? [listed] : []);
  const chat = read ?? listed;

  if (!chat || (!chat.unloaded && !chat.messages.length)) {
    return (
      <div aria-hidden="true" className="flex flex-col items-center justify-center gap-3 h-full px-8 text-center">
        {item.icon === "logo" ? <Logo className="w-7 h-7 text-text-tertiary" /> : item.icon && <Icon name={item.icon} size={28} className="text-text-tertiary" />}
        <p className="text-[0.9375rem] font-medium text-text-primary wrap-anywhere">{item.label}</p>
        <p className="text-[0.75rem] text-text-tertiary">{item.meta ? `${item.category} · ${item.meta}` : item.category}</p>
        {item.shortcut && <Kbd>{item.shortcut}</Kbd>}
      </div>
    );
  }

  const stop = lastStop(chat, language, t);
  const { asked, reply } = lastExchange(chat.messages);
  const files = changedFiles(reply);
  const says = reply ? visibleText(reply).trim() : "";
  return (
    <div inert className="flex flex-col h-full px-5 pt-4 pb-4">
      <p className="text-[0.9375rem] leading-6 font-medium text-text-primary line-clamp-2 wrap-anywhere">{item.label}</p>
      <p className="mt-0.5 text-[0.75rem] text-text-tertiary">
        {item.meta && `${item.meta} · `}
        <span className="inline-block first-letter:uppercase">{whenText(chat.updatedAt, t)}</span>
      </p>
      <div className="flex-1 min-h-0 mt-4 overflow-hidden mask-b-from-75%">
        {asked && (
          <div className="w-fit max-w-full ms-auto px-3 py-2 rounded-md bg-surface-raised">
            <p className="text-[0.8125rem] leading-5 text-text-primary whitespace-pre-wrap wrap-anywhere line-clamp-3">{(asked.typedText ?? visibleText(asked)).slice(0, SHOWN_CHARS)}</p>
          </div>
        )}
        {says && (
          <div className="mt-3 text-[0.8125rem] leading-6 text-text-secondary markdown-body">
            <SettledMarkdown source={withImageTokens(says.slice(0, SHOWN_CHARS))} />
          </div>
        )}
      </div>
      {files.length > 0 && stop?.state === "ended" ? (
        <ul className="m-0 mt-3 flex list-none flex-col gap-1.5 border-t border-rule p-0 pt-3 font-mono text-[0.75rem] leading-4 text-text-secondary">
          {files.slice(0, SHOWN_FILES).map(([path, file]) => (
            <li key={path} className="flex items-center gap-2">
              <Icon name="file-text" size={14} className="flex-shrink-0 text-text-tertiary" />
              <span className="min-w-0 flex-1 truncate">{file.name}</span>
              <span dir="ltr" className="tabular-nums">
                {file.added > 0 && <span className="text-ok">+{file.added} </span>}
                {file.removed > 0 && <span className="text-danger">−{file.removed}</span>}
              </span>
            </li>
          ))}
          {files.length > SHOWN_FILES && <li className="ps-[22px] text-text-tertiary">+{files.length - SHOWN_FILES}</li>}
        </ul>
      ) : (
        // How it stopped, unless the words above already say so.
        stop && (stop.state !== "ended" || (reply && !says)) && (
          <p className="mt-3 flex items-center gap-2 border-t border-rule pt-3">
            <LastStopMark stop={stop} />
            <LastStopLine stop={stop} />
          </p>
        )
      )}
    </div>
  );
}
