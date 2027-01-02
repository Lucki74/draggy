import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import type { AppMode } from "../../app/modes";
import { ErrorBoundary } from "../../ErrorBoundary";
import { setUiLanguage, useTranslator } from "../../i18n";
import Logo from "../../Logo";
import { Button, Icon } from "../../ui";
import type { RemoteChatSummary, RemoteModelGroup } from "../protocol";
import { ExtensionsPage, ModelsPage } from "./Catalog";
import type { ConnectionStatus, RemoteConnection } from "./connection";
import { Desk } from "./Desk";
import { ChatList, NewButton } from "./Lists";
import { type Draft, EMPTY_DRAFT } from "./draft";
import { RemoteContext, type RemoteTools } from "./remoteContext";
import { type Route, type Tab, useRoute } from "./route";
import { Session } from "./Session";
import { type ProjectGit, WithGit } from "./useGit";
import { useRemote } from "./useRemote";
import { DARK, useMedia, useVisibleHeight, WIDE } from "./useScreen";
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
  const sending = useRef<{ draft: Draft | null; creating: Map<string, Promise<string>> }>({ draft: null, creating: new Map() });
  const shownKey = useRef("");
  const [lastMode, setLastMode] = useState<AppMode>(isMode(route.tab) ? route.tab : "chat");
  const wide = useMedia(WIDE);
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

  const openPage = useCallback((tab: "models" | "extensions") => go({ tab, open: null }, "push"), [go]);
  const tools = useMemo<RemoteTools | null>(
    () => state && { connection, state, models, setModels, modelsFailed, openPage, t, fail },
    [connection, state, models, modelsFailed, openPage, t, fail],
  );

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

  const send = async (text: string) => {
    if (!open) return;
    const draft = drafts[draftKey] ?? EMPTY_DRAFT;
    // A double tap sends the same draft twice.
    if (sending.current.draft === draft) return;
    sending.current.draft = draft;
    const { creating } = sending.current;
    const inCreation = creating.get(draftKey);
    let key = draftKey;
    const words = { text, attachments: draft.photos };
    setDraft(draftKey, EMPTY_DRAFT);
    try {
      if (open.chatId) await connection.call("chats.send", { chatId: open.chatId, ...words });
      else if (inCreation) {
        // The chat takes its next words once it exists.
        key = await inCreation;
        await connection.call("chats.send", { chatId: key, ...words });
      } else {
        const created = connection.call("chats.create", { workspaceId: open.workspaceId, ...words }).then(({ chatId }) => chatId);
        creating.set(draftKey, created);
        const chatId = await created.finally(() => creating.delete(draftKey));
        setDrafts(({ [draftKey]: since, ...all }) => (since ? { ...all, [chatId]: since } : all));
        // Someone who has moved to another screen meanwhile stays there.
        if (shownKey.current === draftKey) show({ tab: mode, open: { chatId, workspaceId: open.workspaceId } }, "replace");
      }
    } catch (error) {
      // What was typed since stays; the words that were not sent come back before it, in the order they were written.
      const isLater = inCreation !== undefined && key === draftKey;
      setDrafts((all) => {
        const since = all[key] ?? EMPTY_DRAFT;
        const [first, second] = isLater ? [since, draft] : [draft, since];
        return { ...all, [key]: { text: [first.text, second.text].filter(Boolean).join("\n"), photos: [...first.photos, ...second.photos] } };
      });
      fail(error);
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
  const session = (git: ProjectGit, showFiles?: () => void) => open && (
    <Session
      mode={mode}
      chatId={open.chatId}
      workspaceId={open.workspaceId}
      chat={chat}
      summary={chats.find((one) => one.id === open.chatId)}
      draft={drafts[draftKey] ?? EMPTY_DRAFT}
      git={git}
      wide={wide}
      onShowFiles={showFiles}
      onDraft={(next) => setDraft(draftKey, next)}
      chatFailed={chatFailed}
      onRetry={retry}
      onSend={(text) => void send(text)}
      onBack={wide ? () => show({ tab: mode, open: null }, "replace") : leave}
    />
  );
  const list = (
    <ErrorBoundary scope="area" style={{ height: "auto", background: "none" }}>
      <ChatList mode={mode} chats={chats} openId={chatId} onOpen={openChat} />
    </ErrorBoundary>
  );
  const place = `${route.tab} ${draftKey}`;
  const openProject = state.projects.find((one) => one.id === open?.workspaceId)?.id ?? null;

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
          <Desk
            mode={mode}
            chats={chats}
            open={open}
            page={isMode(route.tab) ? null : route.tab}
            running={chat?.running ?? false}
            onMode={(next) => show({ tab: next, open: null }, "replace")}
            onOpen={openChat}
            onNew={startNew}
            onPage={openPage}
            onGone={() => show({ tab: mode, open: null }, "replace")}
          >
            {(git, showFiles) => (
              <ErrorBoundary scope="area" resetKey={place} className="r-session">
                {session(git, showFiles) ?? <main className="r-session">{page ?? <p className="r-none r-middle">{t("remoteNoProjects")}</p>}</main>}
              </ErrorBoundary>
            )}
          </Desk>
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
          <WithGit workspaceId={openProject} running={chat?.running ?? false}>
            {(git) =>
              session(git) ?? (
                <main className="r-view">
                  {page ?? (
                    <>
                      <header className="r-bar r-bar-end">
                        <NewButton mode={mode} onNew={startNew} />
                      </header>
                      <div className="r-scroll">
                        <h1 className="r-big">{t(mode === "chat" ? "chatMode" : "codeMode")}</h1>
                        {list}
                      </div>
                    </>
                  )}
                </main>
              )}
          </WithGit>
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
