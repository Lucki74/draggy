import React, { useCallback, useEffect, useMemo, useRef, useState } from "react";
import SyntaxHighlighter from "react-syntax-highlighter/dist/esm/prism-async";
import { Transcript } from "./chat/Transcript";
import { Composer, type WorkContext } from "./chat/Composer";
import PromptFillDialog from "./chat/PromptFillDialog";
import { useChatSession } from "./chat/useChatSession";
import { usePastedText } from "./chat/usePastedText";
import { useToollessPlan } from "./chat/useToollessPlan";
import { ErrorHelpContext, type ErrorHelpActions } from "./chat/errorHelp";
import { pickGreeting } from "./greetings";
import TypedGreeting from "./TypedGreeting";
import { DropOverlay } from "./ui/DropOverlay";
import { ProjectHome, type ProjectPage } from "./app/ProjectHome";
import { copyText } from "./utils";
import { copyReply } from "./chat/replyHtml";
import { focusChatBox } from "./chat/typeAnywhere";
import { translations } from "./translations";
import { Button, Icon } from "./ui";
import ApprovalCard from "./chat/ApprovalCard";
import { AtMessageBox } from "./chat/AtMessageBox";
import QuestionCard from "./chat/QuestionCard";
import { AskPlaceContext, useOpenAsks } from "./chat/askPlace";
import { useTypingBeside } from "./chat/useTypingBeside";
import type { OpenSettings } from "./settings/pages";
import type { ContextMeasurement } from "./agent/agentLoop";
import type { CompactOutcome } from "./agent/taskManager";
import { escapeIsFree } from "./ui/overlays";
import type {
  AppSettings,
  ApprovalAnswer,
  Attachment,
  ChatSession,
  Message,
  InstalledSkill,
  PermissionMode,
} from "./types";
import { modHeld } from "./ui/shortcuts";

const NO_SKILLS: InstalledSkill[] = [];

interface ChatScreenProps {
  model: string;
  /** Why the last typed agent command was not sent; shown with the composer's own errors. */
  agentErrors?: string[];
  chat: ChatSession;
  /** Messages to show until those of the chat are read. */
  preview?: Message[];
  /** Shown in place of the greeting while the chat is empty and belongs to a project in Chat. */
  projectPage?: ProjectPage;
  onSendMessage: (content: string, attachments?: Attachment[]) => void;
  onRegenerate: (index: number) => void;
  onSwitchVersion: (messageIndex: number, versionIndex: number) => void;
  onEditMessage: (messageIndex: number, newContent: string) => void;
  onFork?: (index: number) => void;
  onRewind?: (index: number) => void;
  onStopGeneration: () => void;
  onContinueGeneration: () => void;
  onSelectModel: (name: string) => void;
  onPickPersona?: (personaId: string) => void;
  onCompare?: () => void;
  /** Starts or leaves a temporary chat. Not given where one can't be had. */
  onToggleTemporary?: () => void;
  onOpenSettings: OpenSettings;
  onNewChat: () => void;
  surface: "chat" | "code";
  skills?: InstalledSkill[];
  settings: AppSettings;
  onPatchSettings: (patch: Partial<AppSettings>) => void;
  noLimits?: boolean;
  imageReady?: boolean;
  onNoLimits?: (on: boolean) => void;
  preset?: string;
  onPreset?: (id: string | undefined) => void;
  permissionMode?: PermissionMode;
  workContext?: WorkContext;
  /** A line shown above the composer, such as an interrupted research run to resume. */
  notice?: React.ReactNode;
  /** The browser agent's open questions, shown above the composer in an empty chat too. */
  siteQuestions?: React.ReactNode;
  /** Where Code goes back to from Plan only once the model can use tools again. */
  planReturn?: PermissionMode;
  onPermissionMode?: (mode: PermissionMode, planReturn?: PermissionMode) => void;
  onApproval?: (approvalId: string, answer: ApprovalAnswer) => void;
  onRevert?: (checkpointId: number) => Promise<boolean>;
  onProjectMemory?: () => void;
  onInitProject?: () => void;
  onCompact?: () => Promise<CompactOutcome>;
  onOpenUsage?: () => void;
  unavailable?: string;
  seedDraft?: string;
  onSeedUsed?: () => void;
  onMeasureContext?: (
    draft: string,
    attachments: Attachment[],
    options: { signal: AbortSignal; allowLoad: boolean },
  ) => Promise<ContextMeasurement | null>;
}

/* Chat view coordinating the message transcript, bottom prompt composer and drag drops. */
export default function ChatScreen({
  model,
  agentErrors = [],
  chat,
  preview,
  projectPage,
  onSendMessage,
  onRegenerate,
  onSwitchVersion,
  onEditMessage,
  onFork,
  onRewind,
  onStopGeneration,
  onContinueGeneration,
  onSelectModel,
  onPickPersona,
  onCompare,
  onOpenSettings,
  onNewChat,
  onToggleTemporary,
  surface,
  skills = NO_SKILLS,
  settings,
  onPatchSettings,
  noLimits,
  imageReady,
  onNoLimits,
  preset,
  onPreset,
  permissionMode,
  planReturn,
  onPermissionMode,
  onApproval,
  onRevert,
  onProjectMemory,
  onInitProject,
  onCompact,
  onOpenUsage,
  onMeasureContext,
  unavailable,
  seedDraft,
  onSeedUsed,
  workContext,
  notice,
  siteQuestions,
}: ChatScreenProps) {
  const t = useCallback(
    (key: string) =>
      translations[settings.language]?.[key] || translations["en"][key] || key,
    [settings.language],
  );

  const [copiedIndex, setCopiedIndex] = useState<number | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const { asks, ids: askIds } = useOpenAsks(chat);
  const [asked] = asks;
  const behind = asks.length - 1;
  // The question the user chose to write a message beside.
  const [writingBeside, setWritingBeside] = useState<string | null>(null);
  const toolbarRef = useRef<HTMLDivElement>(null);
  const [toolbarWidth, setToolbarWidth] = useState(Infinity);

  const session = useChatSession({
    model,
    chat,
    surface,
    settings,
    skills,
    seedDraft,
    onSeedUsed,
    onNewChat,
    onOpenSettings,
    onPatchSettings,
    onMeasureContext,
    onCompact,
    onProjectMemory,
    onInitProject,
    t,
  });

  const pastedText = usePastedText({
    chatId: chat.id,
    files: session.attachedFiles,
    addFile: session.addFile,
    removeFile: session.removeFile,
    clearFiles: session.clearAttachments,
    expandCommands: session.expandCommands,
    t,
  });

  useToollessPlan({
    active: surface === "code",
    canUseTools: session.modelInfo ? !session.toolsUnavailable : undefined,
    permissionMode,
    planReturn,
    onPermissionMode,
  });

  useEffect(() => {
    const preload = (
      SyntaxHighlighter as unknown as { preload?: () => Promise<unknown> }
    ).preload;
    if (!preload) return;
    if (typeof window.requestIdleCallback === "function") {
      const id = window.requestIdleCallback(() => preload());
      return () => window.cancelIdleCallback(id);
    }
    const id = window.setTimeout(preload, 2000);
    return () => window.clearTimeout(id);
  }, []);

  useEffect(() => {
    const toolbar = toolbarRef.current;
    if (!toolbar || typeof ResizeObserver === "undefined") return;
    // Counted in the size of the text: twice as large, the row holds half as much.
    const zoom = () => parseFloat(getComputedStyle(document.documentElement).fontSize) / 16 || 1;
    const observer = new ResizeObserver(([entry]) => setToolbarWidth(Math.round(entry.contentRect.width / zoom())));
    observer.observe(toolbar);
    return () => observer.disconnect();
  }, []);

  // Below this the composer's one row leaves the model's name no room; the No limits chip takes its share too.
  const tightToolbar = toolbarWidth < (noLimits ? 580 : 480);

  // A queued message, a side pane's tab or some text is dragged through here too, and none is a file to attach.
  const carriesFiles = (e: React.DragEvent) => e.dataTransfer.types.includes("Files");

  const handleDragOver = (e: React.DragEvent) => {
    if (!carriesFiles(e)) return;
    e.preventDefault();
    setIsDragging(true);
  };

  const handleDragLeave = (e: React.DragEvent) => {
    e.preventDefault();
    // Crossing into a child fires dragleave too; only leaving the screen drops the outline.
    if (e.relatedTarget instanceof Node && e.currentTarget.contains(e.relatedTarget)) return;
    setIsDragging(false);
  };

  const handleDrop = async (e: React.DragEvent) => {
    if (!carriesFiles(e)) return;
    e.preventDefault();
    // The composer and the screen both listen; one drop must attach each file once.
    e.stopPropagation();
    setIsDragging(false);
    const files = e.dataTransfer.files;
    if (files && files.length > 0) {
      await session.processFiles(Array.from(files));
    }
  };

  const handlePaste = async (e: React.ClipboardEvent) => {
    const items = e.clipboardData.items;
    let hasFiles = false;
    const files: File[] = [];
    for (let i = 0; i < items.length; i++) {
      if (items[i].kind === "file") {
        const file = items[i].getAsFile();
        if (file) {
          files.push(file);
          hasFiles = true;
        }
      }
    }
    if (hasFiles) {
      e.preventDefault();
      await session.processFiles(files);
    } else {
      pastedText.onPaste(e);
    }
  };

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        // An open menu, image or settings page takes Escape first, even when its listener runs after this one.
        if (chat.isGenerating && escapeIsFree(event)) onStopGeneration();
        return;
      }
      if (!modHeld(event)) return;
      const key = event.key.toLowerCase();
      if (key === "n") {
        event.preventDefault();
        onNewChat();
      }
    };

    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [chat.isGenerating, onStopGeneration, onNewChat]);

  const copyToClipboard = useCallback(async (text: string, idx: number, isReply = false) => {
    if (!(await (isReply ? copyReply(text) : copyText(text)))) return;
    setCopiedIndex(idx);
    setTimeout(() => setCopiedIndex(null), 2000);
  }, []);

  const greeting = useMemo(
    () => pickGreeting(settings.language, chat.id),
    [settings.language, chat.id],
  );

  const shownChat = useMemo(() => (chat.unloaded && preview ? { ...chat, messages: preview } : chat), [chat, preview]);
  const isHome = chat.messages.length === 0 && !chat.unloaded;

  // The project's page holds its own message box, so the one the chat goes on with takes over the focus it had.
  const onProjectPage = isHome && Boolean(projectPage);
  const wasOnProjectPage = useRef(onProjectPage);
  useEffect(() => {
    if (wasOnProjectPage.current && !onProjectPage && document.activeElement === document.body) focusChatBox();
    wasOnProjectPage.current = onProjectPage;
  }, [onProjectPage]);

  const [modelMenuAsks, setModelMenuAsks] = useState(0);
  const errorHelp = useMemo<ErrorHelpActions>(
    () => ({ model, openSettings: onOpenSettings, pickModel: () => setModelMenuAsks((asks) => asks + 1) }),
    [model, onOpenSettings],
  );

  const composer = (
    <Composer
      modelMenuAsks={modelMenuAsks}
      variant={isHome ? "home" : "dock"}
      model={model}
      chat={chat}
      surface={surface}
      settings={settings}
      unavailable={unavailable}
      input={session.input}
      setInput={session.setInput}
      attachedFiles={session.attachedFiles}
      reading={session.reading}
      remarks={session.remarks}
      fileErrors={[...session.fileErrors, ...agentErrors]}
      refusedFiles={session.refusedFiles}
      dismissRefused={session.dismissRefused}
      notice={session.notice}
      micState={session.micState}
      micAnalyser={session.micAnalyser}
      micDetail={session.micDetail}
      slashMatches={session.slashMatches}
      expandCommands={session.expandCommands}
      activeSlashIndex={session.activeSlashIndex}
      modelInfo={session.modelInfo}
      modelProvider={session.modelProvider}
      thinkingUnavailable={session.thinkingUnavailable}
      toolsUnavailable={session.toolsUnavailable}
      permissionMode={permissionMode}
      contextView={session.contextView}
      compacting={session.compacting}
      acceptAttribute={session.acceptAttribute}
      tightToolbar={tightToolbar}
      speechSupported={session.speechSupported}
      t={t}
      onSendMessage={onSendMessage}
      onStopGeneration={onStopGeneration}
      onSelectModel={onSelectModel}
      onPickPersona={onPickPersona}
      onCompare={onCompare}
      onOpenSettings={onOpenSettings}
      onPatchSettings={onPatchSettings}
      noLimits={noLimits}
      imageReady={imageReady}
      onNoLimits={onNoLimits}
      preset={preset}
      onPreset={onPreset}
      onPermissionMode={onPermissionMode}
      workContext={workContext}
      onCompact={onCompact}
      clearAttachments={pastedText.clearFiles}
      stopReading={session.stopReading}
      onOpenUsage={onOpenUsage}
      onProjectMemory={onProjectMemory}
      removeFile={pastedText.removeFile}
      handleMicClick={session.handleMicClick}
      runSlashCommand={session.runSlashCommand}
      setSlashIndex={session.setSlashIndex}
      setCaret={session.setCaret}
      chipRanges={session.chipRanges}
      onPaste={handlePaste}
      onDrop={handleDrop}
      processFiles={session.processFiles}
      pickFiles={window.draggy?.video ? session.pickFiles : undefined}
      setCompactLimit={session.setCompactLimit}
    />
  );

  // The message box steps aside for a question, but never with something in it.
  const boxAway = asked !== undefined && writingBeside !== asked.step.id && !session.input.trim() && session.attachedFiles.length === 0 && session.reading.length === 0 && session.micState === "idle";

  const [wasAway, setWasAway] = useState(false);
  if (boxAway && !wasAway) setWasAway(true);

  const writeBeside = () => setWritingBeside(asked?.step.id ?? null);
  const digitsWrite = useTypingBeside(asked !== undefined, boxAway, toolbarRef, writeBeside);

  return (
    <AskPlaceContext value={askIds}>
    <div
      ref={toolbarRef}
      data-chat-screen
      className="app-page w-full h-full flex flex-col bg-surface-canvas relative"
      onDragOver={handleDragOver}
      onDragLeave={handleDragLeave}
      onDrop={handleDrop}
      onKeyDown={pastedText.onKeyDown}
    >
      <p role="status" className="sr-only">{pastedText.announcement}</p>
      <DropOverlay open={isDragging} label={t("dropFiles")} />

      {chat.temporary && !isHome && <p className="shrink-0 px-4 py-1 text-center text-[0.75rem] text-text-tertiary">{t("temporaryChatOn")}</p>}

      {session.filling && (
        <PromptFillDialog prompt={session.filling} onInsert={session.placePrompt} onClose={session.closeFill} t={t} />
      )}

      {isHome && projectPage ? (
        <ProjectHome key={projectPage.project.id} page={projectPage} composer={composer} t={t} />
      ) : (
        <div
          // One wrapper for both layouts: the composer keeps its place in the tree, and so the focus, when the first message is sent.
          className={
            isHome
              ? "flex-1 min-h-0 overflow-y-auto flex flex-col items-center justify-center px-4 pb-[10vh] [@media(max-height:560px)]:pb-2"
              : "contents"
          }
        >
          {isHome ? (
            <h1 className="max-w-[720px] mb-6 text-center display-line text-[2rem] leading-10 [@media(max-height:560px)]:mb-3 [@media(max-height:560px)]:text-[1.25rem] [@media(max-height:560px)]:leading-7 font-semibold tracking-[-0.01em] text-text-primary text-balance">
              <TypedGreeting key={greeting} text={greeting} />
            </h1>
          ) : (
            <ErrorHelpContext.Provider value={errorHelp}>
              <Transcript
                // Mounted again once the messages are read, so it opens at the end like a chat already in memory.
                key={chat.unloaded && !preview ? "unloaded" : "loaded"}
                chat={shownChat}
                copiedIndex={copiedIndex}
                settings={settings}
                onRegenerate={onRegenerate}
                onResume={onContinueGeneration}
                onSwitchVersion={onSwitchVersion}
                onEditMessage={onEditMessage}
                onFork={onFork}
                onRewind={onRewind}
                onApproval={onApproval}
                onRevert={onRevert}
                copyToClipboard={copyToClipboard}
                t={t}
              />
            </ErrorHelpContext.Provider>
          )}
          {!isHome && notice && <div className="px-4">{notice}</div>}
          {siteQuestions}
          {/* Always there, so a screen reader hears when something is asked. */}
          <p role="status" className="sr-only">{asked ? t("askWaiting") : ""}</p>
          <div className={asked ? "px-4 pt-2 pb-4 bg-surface-canvas z-10" : ""}>
            <div data-ask-place data-digits-write={digitsWrite || undefined} className="mx-auto max-w-[var(--chat-column)]">
              {asked && (
                <AtMessageBox key={asked.step.id} id={asked.step.id}>
                  {asked.step.type === "question" ? <QuestionCard step={asked.step} t={t} /> : <ApprovalCard step={asked.step} t={t} onAnswer={onApproval} askedBy={asked.by} />}
                </AtMessageBox>
              )}
            </div>
            {(boxAway || behind > 0) && (
              <div className="mx-auto mt-2 flex min-h-7 max-w-[var(--chat-column)] items-center justify-between gap-2">
                <span className="ps-3 text-[0.75rem] text-text-tertiary">{behind > 0 && t("askBehind").replace("{n}", String(behind))}</span>
                {boxAway && (
                  <span className="flex items-center gap-1">
                    <Button variant="ghost" size="dense" icon={<Icon name="stop" size={14} />} onClick={(event) => event.detail < 2 && onStopGeneration()}>
                      {t("stopGenerating")}
                    </Button>
                    <Button variant="ghost" size="dense" icon={<Icon name="pencil-simple" size={14} />} onClick={writeBeside}>
                      {t("askWriteMessage")}
                    </Button>
                  </span>
                )}
              </div>
            )}
          </div>
          <div className={boxAway ? "hidden" : `contents ${wasAway ? "ask-back" : ""}`}>{composer}</div>
          {isHome && onToggleTemporary && (
            <button
              type="button"
              onClick={onToggleTemporary}
              aria-pressed={Boolean(chat.temporary)}
              className="mt-3 inline-flex items-center gap-1.5 rounded-md px-2 py-1 text-[0.8125rem] text-text-tertiary hover:text-text-primary aria-pressed:text-text-primary"
            >
              <Icon name="eye-slash" size={14} />
              {t(chat.temporary ? "temporaryChatOn" : "temporaryChat")}
            </button>
          )}
        </div>
      )}
    </div>
    </AskPlaceContext>
  );
}
