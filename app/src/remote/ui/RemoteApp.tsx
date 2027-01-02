import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AppMode } from "../../app/modes";
import { ErrorBoundary } from "../../ErrorBoundary";
import { setUiLanguage, useTranslator } from "../../i18n";
import Logo from "../../Logo";
import { Button, Icon } from "../../ui";
import type { RemoteChatSummary, RemoteModelGroup } from "../protocol";
import { ExtensionsPage, ModelsPage } from "./Catalog";
import type { ConnectionStatus, RemoteConnection } from "./connection";
import { ChatList, NewButton } from "./Lists";
import { type Draft, EMPTY_DRAFT } from "./draft";
import { RemoteContext, type RemoteTools } from "./remoteContext";
import { type Route, type Tab, useRoute } from "./route";
import { Segments } from "./Segments";
import { Session } from "./Session";
import { useRemote } from "./useRemote";
import { DARK, useMedia, useVisibleHeight, WIDE, WIDEST } from "./useScreen";
import { refusalText } from "./words";

const TABS = [
  { tab: "chat", label: "chatMode", icon: "chat-circle" },
  { tab: "code", label: "codeMode", icon: "code" },
  { tab: "models", label: "models", icon: "cpu" },
  { tab: "extensions", label: "extensions", icon: "puzzle-piece" },
] as const;

const NOTICE_MS = 6000;

const BANNER: Record<Exclude<ConnectionStatus, "connected">, string> = {
  connecting: "remoteReconnecting",
  offline: "remotePcOffline",
  refused: "remoteUnpaired",
  elsewhere: "remoteElsewhere",
};

const isMode = (tab: Tab): tab is AppMode => tab === "chat" || tab === "code";

function useNotice() {
  const [notice, setNotice] = useState<{ error: unknown } | null>(null);
  useEffect(() => {
    if (!notice) return;
    const timer = setTimeout(() => setNotice(null), NOTICE_MS);
    return () => clearTimeout(timer);
  }, [notice]);
  const fail = useCallback((error: unknown) => {
    // The banner already says the link is down, so each call it cost stays quiet.
    if (error instanceof Error && error.message === "offline") return;
    setNotice({ error });
  }, []);
  return { notice, fail, clear: () => setNotice(null) };
}

/** Draggy as a paired phone or laptop sees it. Everything shown lives in the app on the PC. */
export function RemoteApp({ connection }: { connection: RemoteConnection }) {
  const { route, go, leave } = useRoute(connection.route);
  const { notice, fail, clear } = useNotice();
  const chatId = route.open?.chatId ?? null;
  const { status, state, chats, chat, missing, startFailed, chatFailed, retry } = useRemote(connection, chatId, fail);
  const [models, setModels] = useState<RemoteModelGroup[] | null>(null);
  const [modelsFailed, setModelsFailed] = useState(false);
  const [drafts, setDrafts] = useState<Record<string, Draft>>({});
  const sending = useRef<{ draft: Draft | null; creating: Set<string> }>({ draft: null, creating: new Set() });
  const shownKey = useRef("");
  const [lastMode, setLastMode] = useState<AppMode>(isMode(route.tab) ? route.tab : "chat");
  const wide = useMedia(WIDE);
  const widest = useMedia(WIDEST);
  const dark = useMedia(DARK);
  const language = state?.language ?? navigator.language.slice(0, 2);
  // Dates and counts read the language while children render, so it is set before them.
  setUiLanguage(language);
  const t = useTranslator(language);
  useVisibleHeight();

  useEffect(() => {
    document.documentElement.lang = language;
  }, [language]);
  useEffect(() => {
    document.body.classList.toggle("dark", dark);
  }, [dark]);

  const modelsShown = route.tab === "models";
  useEffect(() => {
    if (status === "connected") {
      connection
        .call("models.list", {})
        .then((listed) => {
          setModels(listed);
          setModelsFailed(false);
        })
        .catch((error: unknown) => {
          setModelsFailed(true);
          fail(error);
        });
    }
  }, [connection, status, modelsShown, fail]);

  useEffect(() => {
    if (!missing) return;
    fail(new Error("not_found"));
    go({ tab: route.tab, open: null }, "replace");
  }, [missing, fail, go, route.tab]);

  const tools = useMemo<RemoteTools | null>(() => state && { connection, state, models, setModels, modelsFailed, t, fail }, [connection, state, models, modelsFailed, t, fail]);

  const mode = isMode(route.tab) ? route.tab : lastMode;
  // A wide window always has a session in the middle, so with none picked it offers a new one.
  const home = mode === "chat" ? state?.defaultWorkspaceId : state?.projects[0]?.id;
  const open = isMode(route.tab) ? (route.open ?? (wide && home ? { chatId: null, workspaceId: home } : null)) : null;
  const draftKey = open ? (open.chatId ?? `new:${open.workspaceId}`) : "";
  useEffect(() => {
    shownKey.current = draftKey;
  }, [draftKey]);

  if (!state || !tools) {
    const stuck = startFailed && status === "connected";
    return (
      <div className="r-app r-start">
        <Logo className={stuck ? "r-dragon" : "r-dragon r-pulse"} />
        <p role="status">{t(status !== "connected" ? BANNER[status] : stuck ? "remoteErrorFailed" : "loading")}</p>
        {stuck && <Button onClick={retry}>{t("retry")}</Button>}
      </div>
    );
  }

  const show = (next: Route, how: "push" | "replace" = "push") => {
    if (isMode(next.tab)) setLastMode(next.tab);
    go(next, how);
  };
  const openChat = (one: RemoteChatSummary) => show({ tab: mode, open: { chatId: one.id, workspaceId: one.workspaceId } }, wide ? "replace" : "push");
  const startNew = (workspaceId: string) => show({ tab: mode, open: { chatId: null, workspaceId } }, wide ? "replace" : "push");
  const pickTab = (tab: Tab) => {
    if (tab === route.tab && route.open) leave();
    else show({ tab, open: null }, "replace");
  };

  const setDraft = (key: string, next: Draft | ((current: Draft) => Draft)) =>
    setDrafts((all) => ({ ...all, [key]: typeof next === "function" ? next(all[key] ?? EMPTY_DRAFT) : next }));

  const send = async () => {
    if (!open) return;
    const draft = drafts[draftKey] ?? EMPTY_DRAFT;
    // A double tap sends the same draft twice, and a chat being created takes its next words once it exists.
    if (sending.current.draft === draft || sending.current.creating.has(draftKey)) return;
    sending.current.draft = draft;
    if (!open.chatId) sending.current.creating.add(draftKey);
    const words = { text: draft.text.trim(), attachments: draft.photos };
    setDraft(draftKey, EMPTY_DRAFT);
    try {
      if (open.chatId) await connection.call("chats.send", { chatId: open.chatId, ...words });
      else {
        const created = await connection.call("chats.create", { workspaceId: open.workspaceId, ...words });
        setDrafts(({ [draftKey]: since, ...all }) => (since ? { ...all, [created.chatId]: since } : all));
        // Someone who has moved to another screen meanwhile stays there.
        if (shownKey.current === draftKey) show({ tab: mode, open: { chatId: created.chatId, workspaceId: open.workspaceId } }, "replace");
      }
    } catch (error) {
      // What was typed since stays; the words that were not sent come back before it.
      setDrafts((all) => {
        const since = all[draftKey] ?? EMPTY_DRAFT;
        return { ...all, [draftKey]: { text: [draft.text, since.text].filter(Boolean).join("\n"), photos: [...draft.photos, ...since.photos] } };
      });
      fail(error);
    } finally {
      sending.current.creating.delete(draftKey);
    }
  };

  const inMode = (one: RemoteChatSummary, which: AppMode) => (one.workspaceId === state.defaultWorkspaceId) === (which === "chat");
  const waiting = (tab: Tab) => (isMode(tab) ? chats.filter((one) => one.status === "waiting" && inMode(one, tab)).length : 0);

  const page =
    route.tab === "models" ? (
      <ModelsPage mode={mode} onMode={setLastMode} />
    ) : route.tab === "extensions" ? (
      <ExtensionsPage />
    ) : null;
  const session = open && (
    <Session
      mode={mode}
      chatId={open.chatId}
      workspaceId={open.workspaceId}
      chat={chat}
      summary={chats.find((one) => one.id === open.chatId)}
      draft={drafts[draftKey] ?? EMPTY_DRAFT}
      wide={wide}
      widest={widest}
      onDraft={(next) => setDraft(draftKey, next)}
      chatFailed={chatFailed}
      onRetry={retry}
      onSend={() => void send()}
      onBack={wide ? () => show({ tab: mode, open: null }, "replace") : leave}
    />
  );
  const list = (
    <ErrorBoundary scope="area" style={{ height: "auto", background: "none" }}>
      <ChatList mode={mode} chats={chats} openId={chatId} onOpen={openChat} />
    </ErrorBoundary>
  );
  const place = `${route.tab} ${draftKey}`;

  const failed = status === "connected" && (startFailed || chatFailed);
  const banner = (status !== "connected" || failed) && (
    <div className="r-banner" role="status">
      <Icon name={status === "connecting" ? "arrow-clockwise" : failed ? "warning" : "wifi-slash"} size={18} />
      <span>{t(status !== "connected" ? BANNER[status] : "remoteErrorFailed")}</span>
      {(status === "elsewhere" || failed) && (
        <button type="button" onClick={status === "elsewhere" ? connection.retry : retry}>
          {t(status === "elsewhere" ? "remoteUseHere" : "retry")}
        </button>
      )}
    </div>
  );
  const alert = notice && (
    <div className="r-notice" role="alert">
      <Icon name="warning" size={18} />
      <span>{refusalText(notice.error, t)}</span>
      <button type="button" className="r-ib" aria-label={t("dismiss")} onClick={clear}>
        <Icon name="x" size={18} />
      </button>
    </div>
  );

  if (wide) {
    return (
      <RemoteContext value={tools}>
        <div className="r-app r-wide">
          {banner}
          <nav className="r-side" aria-label={t("sessions")}>
            <div className="r-brand">
              <Logo className="r-dragon-small" />
              Draggy
            </div>
            <div className="r-sub">
              <Segments
                label={t("sessions")}
                value={mode}
                onChange={(next) => show({ tab: next, open: null }, "replace")}
                options={[
                  { value: "chat", label: t("chatMode") },
                  { value: "code", label: t("codeMode") },
                ]}
              />
            </div>
            <NewButton mode={mode} wide onNew={startNew} />
            <div className="r-scroll">{list}</div>
            <h2 className="r-group">{t("remoteYourPc")}</h2>
            {TABS.slice(2).map((one) => (
              <button key={one.tab} type="button" className="r-row" aria-current={route.tab === one.tab || undefined} onClick={() => pickTab(one.tab)}>
                <Icon name={one.icon} size={20} />
                <span className="r-t">{t(one.label)}</span>
              </button>
            ))}
            <p className="r-linked">
              <span className="r-dot" data-status={status === "connected" && !failed ? "running" : undefined} />
              {t(status !== "connected" ? BANNER[status] : failed ? "remoteErrorFailed" : "remoteLinked")}
            </p>
          </nav>
          <ErrorBoundary scope="area" resetKey={place} className="r-session">
            {session ?? <main className="r-session">{page ?? <p className="r-none r-middle">{t("remoteNoProjects")}</p>}</main>}
          </ErrorBoundary>
          {alert}
        </div>
      </RemoteContext>
    );
  }

  return (
    <RemoteContext value={tools}>
      <div className="r-app r-phone">
        {banner}
        <ErrorBoundary scope="area" resetKey={place} onClose={open ? leave : undefined} className="r-view">
          {session ?? (
            <main className="r-view">
              {page ?? (
                <>
                  <header className="r-bar r-bar-end">
                    <NewButton mode={mode} wide={false} onNew={startNew} />
                  </header>
                  <div className="r-scroll">
                    <h1 className="r-big">{t(mode === "chat" ? "chatMode" : "codeMode")}</h1>
                    {list}
                  </div>
                </>
              )}
            </main>
          )}
        </ErrorBoundary>
        {alert}
        <nav className="r-tabs">
          {TABS.map((one) => {
            const count = waiting(one.tab);
            return (
              <button key={one.tab} type="button" aria-current={route.tab === one.tab ? "page" : undefined} onClick={() => pickTab(one.tab)}>
                <Icon name={one.icon} size={24} filled={route.tab === one.tab} />
                {t(one.label)}
                {count > 0 && (
                  <span className="r-badge">
                    {count}
                    <span className="sr-only"> {t("remoteNeedsAnswer")}</span>
                  </span>
                )}
              </button>
            );
          })}
        </nav>
      </div>
    </RemoteContext>
  );
}
