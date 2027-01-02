import { useCallback, useMemo, useRef, useState } from "react";
import type { AppMode } from "../../app/modes";
import { defaultSettings } from "../../app/settings";
import type { ApprovalCardProps } from "../../chat/ApprovalCard";
import { AskArea } from "../../chat/AskArea";
import { AskPlaceContext, useOpenAsks } from "../../chat/askPlace";
import { ApprovalCardContext } from "../../chat/approvalCardContext";
import { EnterSendsContext } from "../../chat/enterSendsContext";
import { forgetOpenEdits } from "../../chat/openEdits";
import { AnswerQuestionContext } from "../../chat/questionContext";
import { Transcript } from "../../chat/Transcript";
import { useEscapeStops } from "../../chat/useEscapeStops";
import { useTypingBeside } from "../../chat/useTypingBeside";
import Logo from "../../Logo";
import { MediaProvider } from "../../media/MediaProvider";
import type { ApprovalAnswer, ChatSession, UserReply } from "../../types";
import { Button, Dialog, Icon, Menu } from "../../ui";
import type { RemoteChatSummary } from "../protocol";
import { DeskApproval, RemoteApproval } from "./RemoteApproval";
import type { Draft } from "./draft";
import { RemoteComposer, type RemoteComposerProps } from "./RemoteComposer";
import { ProjectNameContext, useRemoteTools } from "./remoteContext";
import { Segments } from "./Segments";
import type { ProjectGit } from "./useGit";
import { MOUSE, useMedia } from "./useScreen";
import type { OpenChat } from "./useRemote";
import { type Panel, Workspace } from "./Workspace";

const drawOnPhone = (props: ApprovalCardProps) => <RemoteApproval {...props} />;
const drawOnDesk = (props: ApprovalCardProps) => <DeskApproval {...props} />;

const NO_CHAT: ChatSession = { id: "", title: "", messages: [], isGenerating: false, updatedAt: 0 };

type View = "session" | Panel;

interface SessionProps {
  mode: AppMode;
  chatId: string | null;
  workspaceId: string;
  chat: OpenChat | null;
  chatFailed: boolean;
  onRetry: () => void;
  summary: RemoteChatSummary | undefined;
  draft: Draft;
  git: ProjectGit;
  /** Beside the app's sidebar and under its title bar, as in the window on the computer. */
  wide: boolean;
  /** Opens the files in the dock of a wide page. */
  onShowFiles?: () => void;
  onDraft: RemoteComposerProps["onDraft"];
  onSend: RemoteComposerProps["onSend"];
  onBack: () => void;
}

function SessionMenu({ summary, onGone }: { summary: RemoteChatSummary; onGone: () => void }) {
  const { connection, t, fail } = useRemoteTools();
  const [asking, setAsking] = useState<"rename" | "delete" | null>(null);
  const [title, setTitle] = useState("");
  const chatId = summary.id;
  const close = () => setAsking(null);
  const rename = () => {
    if (!title.trim()) return;
    connection.call("chats.rename", { chatId, title: title.trim() }).catch(fail);
    close();
  };
  const remove = () => {
    connection
      .call("chats.delete", { chatId })
      .then(() => {
        forgetOpenEdits(chatId);
        onGone();
      })
      .catch(fail);
    close();
  };
  return (
    <>
      <Menu
        label={t("more")}
        align="end"
        items={[
          {
            id: "rename",
            label: t("rename"),
            icon: <Icon name="pencil-simple" size={18} />,
            onSelect: () => {
              setTitle(summary.title);
              setAsking("rename");
            },
          },
          {
            id: "pin",
            label: summary.pinned ? t("unpinSession") : t("pinSession"),
            icon: <Icon name="push-pin" size={18} />,
            onSelect: () => void connection.call("chats.pin", { chatId, pinned: !summary.pinned }).catch(fail),
          },
          { id: "delete", label: t("delete"), danger: true, icon: <Icon name="trash" size={18} />, onSelect: () => setAsking("delete") },
        ]}
        trigger={(trigger) => (
          <button type="button" {...trigger} className="r-ib" aria-label={t("more")}>
            <Icon name="dots-three" size={24} />
          </button>
        )}
      />
      <Dialog open={asking === "rename"} onClose={close} title={t("rename")} closeLabel={t("closeDialog")} actions={<Button onClick={rename}>{t("save")}</Button>}>
        <form
          className="r-label"
          onSubmit={(event) => {
            event.preventDefault();
            rename();
          }}
        >
          <input data-autofocus value={title} aria-label={t("rename")} onChange={(event) => setTitle(event.target.value)} />
        </form>
      </Dialog>
      <Dialog
        open={asking === "delete"}
        onClose={close}
        title={t("deleteSessionTitle")}
        description={t("deleteSessionBody").replace("{title}", summary.title)}
        closeLabel={t("closeDialog")}
        actions={
          <>
            <Button variant="secondary" onClick={close}>
              {t("cancel")}
            </Button>
            <Button variant="danger" onClick={remove}>
              {t("delete")}
            </Button>
          </>
        }
      />
    </>
  );
}

/** One chat or code session, with the project it works in when there is one. */
export function Session(props: SessionProps) {
  const { mode, chatId, workspaceId, chat, summary, chatFailed, onRetry, draft, git, wide, onShowFiles, onDraft, onSend, onBack } = props;
  const { connection, state, t, fail } = useRemoteTools();
  const [copied, setCopied] = useState<number | null>(null);
  const [picked, setPicked] = useState<{ chatId: string | null; view: View }>({ chatId, view: "session" });
  const project = state.projects.find((candidate) => candidate.id === workspaceId);
  const running = chat?.running ?? false;
  const enterSends = useMedia(MOUSE);
  const view: View = project && !wide && picked.chatId === chatId ? picked.view : "session";

  const { language, showMetrics } = state;
  const settings = useMemo(() => ({ ...defaultSettings, language, showMetrics }) as typeof defaultSettings, [language, showMetrics]);
  const shown = useMemo<ChatSession | null>(
    () =>
      chat && {
        id: chat.id,
        title: chat.title,
        messages: chat.messages,
        updatedAt: chat.updatedAt,
        workspaceId: chat.workspaceId,
        isGenerating: chat.running,
        isOutOfContext: chat.outOfContext,
      },
    [chat],
  );
  const answer = useMemo(
    () => (questionId: string, reply: UserReply | null) => {
      connection.call("chats.answer", { questionId, reply }).catch(fail);
    },
    [connection, fail],
  );

  const approve = (approvalId: string, reply: ApprovalAnswer) => {
    if (reply === "once" || reply === "task" || reply === "no") connection.call("chats.approve", { approvalId, answer: reply }).catch(fail);
  };
  const stop = () => {
    if (chatId) connection.call("chats.stop", { chatId }).catch(fail);
  };
  useEscapeStops(running, stop);

  // As in the app, a wide page asks in the place of the message box. On a phone the card stays in the chat.
  const screen = useRef<HTMLDivElement>(null);
  const { asks, ids: askIds } = useOpenAsks((wide && shown) || NO_CHAT);
  const askedId = asks[0]?.step.id;
  const [writingBeside, setWritingBeside] = useState<string | null>(null);
  const boxAway = askedId !== undefined && writingBeside !== askedId && !draft.text.trim() && draft.photos.length === 0;
  const writeBeside = () => setWritingBeside(askedId ?? null);
  const digitsWrite = useTypingBeside(askedId !== undefined, boxAway, screen, writeBeside);

  const notifyProblem = useCallback((problem: string) => fail(new Error(problem)), [fail]);

  const onMessage = (index: number, act: (messageId: string) => Promise<unknown>) => {
    const messageId = chat?.messages[index]?.id;
    if (messageId) act(messageId).catch(fail);
  };
  const copy = async (text: string, index: number) => {
    try {
      if (connection.copyText) await connection.copyText(text);
      else await navigator.clipboard.writeText(text);
      setCopied(index);
      setTimeout(() => setCopied((now) => (now === index ? null : now)), 2000);
    } catch (error) {
      fail(error);
    }
  };

  const title = summary?.title || (mode === "chat" ? t("newDiscussion") : t("newSession"));
  const place = project ? [project.name, git.status?.branch].filter(Boolean).join(", ") : t("chatMode");
  const panels: { value: Panel; label: string }[] = [
    { value: "changes", label: t("remoteChanges") },
    { value: "files", label: t("projectFiles") },
    { value: "terminal", label: t("terminal") },
  ];

  const greeting = project ? t("remoteEmptyCode").replace("{project}", project.name) : t("remoteEmptyChat");
  const isHome = wide && !chatId;
  const thread = isHome ? (
    <h1 className="mb-6 max-w-[720px] text-center display-line text-[2rem] leading-10 font-semibold tracking-[-0.01em] text-balance">{greeting}</h1>
  ) : !chatId ? (
    <div className="r-empty">
      <Logo className="r-dragon" />
      <p>{greeting}</p>
    </div>
  ) : shown ? (
    <Transcript
      key={shown.id}
      chat={shown}
      copiedIndex={copied}
      settings={settings}
      t={t}
      copyToClipboard={copy}
      onRegenerate={(index) => onMessage(index, (messageId) => connection.call("chats.regenerate", { chatId, messageId }))}
      onResume={() => void connection.call("chats.continue", { chatId }).catch(fail)}
      onSwitchVersion={(index, version) => onMessage(index, (messageId) => connection.call("chats.version", { chatId, messageId, version }))}
      onEditMessage={(index, text) => onMessage(index, (messageId) => connection.call("chats.edit", { chatId, messageId, text }))}
      onApproval={approve}
    />
  ) : (
    <div className="r-empty">
      <Logo className={chatFailed ? "r-dragon" : "r-dragon r-pulse"} />
      <p className={chatFailed ? undefined : "sr-only"}>{t(chatFailed ? "remoteErrorFailed" : "loading")}</p>
      {chatFailed && <Button onClick={onRetry}>{t("retry")}</Button>}
    </div>
  );

  return (
    <main className="r-session">
      {!wide && (
        <header className="r-bar">
          <button type="button" className="r-ib" aria-label={t("browserBack")} onClick={onBack}>
            <Icon name="caret-left" size={24} />
          </button>
          <div className="r-title">
            <h1>{title}</h1>
            <p>
              {project && <Icon name="git-branch" size={14} />}
              <span>{place}</span>
            </p>
          </div>
          {summary && <SessionMenu summary={summary} onGone={onBack} />}
        </header>
      )}
      {project && !wide && (
        <div className="r-sub">
          <Segments<View>
            label={project.name}
            value={view}
            onChange={(next) => setPicked({ chatId, view: next })}
            options={[{ value: "session", label: t("remoteSession") }, ...panels]}
          />
        </div>
      )}
      <div ref={screen} className={isHome ? "r-thread items-center justify-center px-4 pb-[10vh]" : "r-thread"} hidden={view !== "session"}>
        <ProjectNameContext value={project?.name ?? ""}>
          <ApprovalCardContext value={wide ? drawOnDesk : drawOnPhone}>
            <AnswerQuestionContext value={answer}>
              <MediaProvider workspaceId={workspaceId} notify={notifyProblem}>
                <EnterSendsContext value={enterSends}>
                  <AskPlaceContext value={wide ? askIds : null}>{thread}</AskPlaceContext>
                  {wide && (
                    <AskArea
                      asks={asks}
                      boxAway={boxAway}
                      digitsWrite={digitsWrite}
                      draw={({ step, by }) => <DeskApproval step={step} askedBy={by} onAnswer={approve} t={t} />}
                      onStop={stop}
                      onWriteBeside={writeBeside}
                      t={t}
                    />
                  )}
                </EnterSendsContext>
              </MediaProvider>
            </AnswerQuestionContext>
          </ApprovalCardContext>
        </ProjectNameContext>
        <div className={boxAway ? "hidden" : "contents"}>
          <RemoteComposer
            key={chatId ?? workspaceId}
            mode={mode}
            workspaceId={workspaceId}
            chatId={chatId}
            empty={!chat?.messages.length}
            draft={draft}
            running={running}
            queue={chat?.queue ?? []}
            branch={git.status?.branch}
            variant={isHome ? "home" : "dock"}
            onShowFiles={onShowFiles ?? (() => setPicked({ chatId, view: "files" }))}
            onDraft={onDraft}
            onSend={onSend}
            onStop={stop}
            onUnqueue={(itemId) => chatId && connection.call("chats.unqueue", { chatId, itemId }).catch(fail)}
          />
        </div>
      </div>
      {project && !wide && <Workspace key={project.id} workspaceId={project.id} git={git} panel={view === "session" ? null : view} />}
    </main>
  );
}
