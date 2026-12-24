import { useEffect, useState } from "react";
import type { AppMode } from "../../app/modes";
import { Icon, Menu } from "../../ui";
import type { RemoteChatSummary } from "../protocol";
import { useRemoteTools } from "./remoteContext";
import { shortAge, STATUS_WORD } from "./words";

interface ListProps {
  mode: AppMode;
  chats: RemoteChatSummary[];
  openId: string | null;
  onOpen: (chat: RemoteChatSummary) => void;
}

/** Rows age while they are on screen, so the time is read again each half minute. */
function useNow(): number {
  const [now, setNow] = useState(() => Date.now());
  useEffect(() => {
    const timer = setInterval(() => setNow(Date.now()), 30_000);
    return () => clearInterval(timer);
  }, []);
  return now;
}

function Row({ chat, now, open, onOpen }: { chat: RemoteChatSummary; now: number; open: boolean; onOpen: () => void }) {
  const { t } = useRemoteTools();
  const quiet = chat.status === "done" && !chat.unread;
  return (
    <button type="button" className="r-row" aria-current={open || undefined} onClick={onOpen}>
      <span className="r-dot" data-status={quiet ? undefined : chat.status} aria-hidden="true" />
      <span className="r-t">
        <b>{chat.title || t("newDiscussion")}</b>
        <small>{t(STATUS_WORD[chat.status])}</small>
      </span>
      {chat.pinned && <Icon name="push-pin" size={16} label={t("pinned")} />}
      <time className="r-end" dateTime={new Date(chat.updatedAt).toISOString()}>
        {shortAge(chat.updatedAt, now)}
      </time>
    </button>
  );
}

const newestFirst = (left: RemoteChatSummary, right: RemoteChatSummary) =>
  Number(right.pinned) - Number(left.pinned) || right.updatedAt - left.updatedAt;

/** Every chat, or every code session under the project it works in. */
export function ChatList({ mode, chats, openId, onOpen }: ListProps) {
  const { state, t } = useRemoteTools();
  const now = useNow();
  const rows = (workspaceId: string) =>
    chats
      .filter((chat) => chat.workspaceId === workspaceId)
      .sort(newestFirst)
      .map((chat) => <Row key={chat.id} chat={chat} now={now} open={chat.id === openId} onOpen={() => onOpen(chat)} />);

  if (mode === "chat") {
    const own = rows(state.defaultWorkspaceId);
    return own.length ? <div className="r-list">{own}</div> : <p className="r-none">{t("noSessionsYet")}</p>;
  }
  if (!state.projects.length) return <p className="r-none">{t("remoteNoProjects")}</p>;
  return (
    <div className="r-list">
      {state.projects.map((project) => {
        const own = rows(project.id);
        return (
          <section key={project.id} aria-label={project.name}>
            <h2 className="r-group">
              <Icon name="folder-open" size={18} />
              <span>{project.name}</span>
            </h2>
            {own.length ? own : <p className="r-none r-none-row">{t("noSessionsYet")}</p>}
          </section>
        );
      })}
    </div>
  );
}

interface NewButtonProps {
  mode: AppMode;
  /** Beside its words in the sidebar, or the pencil alone on a phone. */
  wide: boolean;
  onNew: (workspaceId: string) => void;
}

/** Starts a chat, or a session in the project picked when there are several. */
export function NewButton({ mode, wide, onNew }: NewButtonProps) {
  const { state, t } = useRemoteTools();
  const label = mode === "chat" ? t("newDiscussion") : t("newSession");
  const look = wide ? { className: "r-row" } : { className: "r-ib", "aria-label": label };
  const inside = (
    <>
      <Icon name="pencil-simple" size={wide ? 20 : 24} />
      {wide && <span className="r-t">{label}</span>}
    </>
  );
  if (mode === "chat" || state.projects.length < 2) {
    const target = mode === "chat" ? state.defaultWorkspaceId : state.projects[0]?.id;
    return (
      <button type="button" {...look} disabled={!target} onClick={() => target && onNew(target)}>
        {inside}
      </button>
    );
  }
  return (
    <Menu
      label={label}
      align={wide ? "start" : "end"}
      className={wide ? "r-menu-wide" : ""}
      items={state.projects.map((project) => ({
        id: project.id,
        label: project.name,
        icon: <Icon name="folder-open" size={18} />,
        onSelect: () => onNew(project.id),
      }))}
      trigger={(props) => (
        <button type="button" {...props} {...look}>
          {inside}
        </button>
      )}
    />
  );
}
