import React, { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import MessageItem from "./MessageItem";
import { TranscriptViewContext } from "./transcriptView";
import InView from "./InView";
import { JUMP_LIST_MIN_PROMPTS, PromptJumpList } from "./PromptJumpList";
import { ErrorBoundary } from "../ErrorBoundary";
import { Button, Icon } from "../ui";
import { ComposerQueueContext } from "./Composer";
import { restoreToComposer } from "./mentions";
import { ChatImagesContext } from "./AnswerImage";
import { trackImages } from "../images/imageTracker";
import type { AppSettings, ApprovalAnswer, ChatSession } from "../types";
import { allSteps } from "../agent/allSteps";

export interface TranscriptProps {
  chat: ChatSession;
  copiedIndex: number | null;
  settings: AppSettings;
  onRegenerate: (index: number) => void;
  onResume?: () => void;
  onSwitchVersion: (messageIndex: number, versionIndex: number) => void;
  onEditMessage: (messageIndex: number, newContent: string) => void;
  onFork?: (index: number) => void;
  onRewind?: (index: number) => void;
  onApproval?: (approvalId: string, answer: ApprovalAnswer) => void;
  onRevert?: (checkpointId: number) => Promise<boolean>;
  copyToClipboard: (text: string, idx: number) => Promise<void>;
  t: (key: string) => string;
}

/* Scrollable message transcript managing automatic stream following and view virtualization. */
export function Transcript({
  chat,
  copiedIndex,
  settings,
  onRegenerate,
  onResume,
  onSwitchVersion,
  onEditMessage,
  onFork,
  onRewind,
  onApproval,
  onRevert,
  copyToClipboard,
  t,
}: TranscriptProps) {
  const scrollContainerRef = useRef<HTMLDivElement>(null);
  const contentRef = useRef<HTMLDivElement>(null);
  const messagesEndRef = useRef<HTMLDivElement>(null);
  const isAtBottom = useRef(true);
  const lastScrollTop = useRef(0);
  const draggingScroll = useRef(false);
  // Mirrors isAtBottom for rendering; the ref stays the source of truth for the follow loop.
  const [scrolledAway, setScrolledAway] = useState(false);
  const prevGenerating = useRef(chat.isGenerating);
  const [turnAnnouncement, setTurnAnnouncement] = useState("");

  useEffect(() => {
    if (prevGenerating.current && !chat.isGenerating && chat.messages.length > 0) {
      // A failed or cut reply says so in its own alert or status line.
      const last = chat.messages[chat.messages.length - 1];
      setTurnAnnouncement(last.failed || last.cut ? "" : t("turnComplete"));
    }
    prevGenerating.current = chat.isGenerating;
  }, [chat.isGenerating, chat.messages, t]);

  const prompts = useMemo(
    () => chat.messages.filter((msg) => msg.role === "user" && !msg.notice).map((msg) => ({ id: msg.id, text: msg.typedText ?? msg.content })),
    [chat.messages],
  );
  const showJumpList = prompts.length >= JUMP_LIST_MIN_PROMPTS;
  const [currentPrompt, setCurrentPrompt] = useState<string | null>(null);

  const queueCtx = useContext(ComposerQueueContext);
  // Notes the turn has not read yet stay in view as sent, until the turn folds them in.
  const pendingNotes = queueCtx?.chatId === chat.id && chat.isGenerating ? (queueCtx.pendingSteers ?? []) : [];

  const anchors = () =>
    [...(scrollContainerRef.current?.querySelectorAll<HTMLElement>("[data-anchor]") ?? [])];

  /** The last prompt whose top has scrolled past the top of the transcript. */
  const trackPrompt = () => {
    const box = scrollContainerRef.current;
    if (!box) return;
    const top = box.getBoundingClientRect().top + 48;
    let found: string | null = null;
    for (const node of anchors()) {
      if (node.getBoundingClientRect().top > top) break;
      found = node.dataset.anchor ?? null;
    }
    setCurrentPrompt(found ?? prompts[0]?.id ?? null);
  };

  const jumpToPrompt = (id: string) => {
    setAtBottom(false);
    const node = anchors().find((one) => one.dataset.anchor === id);
    // Instant: turns mount as they come into view, so an animated scroll would land short.
    if (node) scrollNodeTo(node, "start", "auto");
    setCurrentPrompt(id);
  };

  /** Scrolls only the transcript. `scrollIntoView` also moves every overflow-hidden ancestor, which shoves the whole app up. */
  const scrollNodeTo = (node: HTMLElement, block: "start" | "center", behavior: ScrollBehavior) => {
    const box = scrollContainerRef.current;
    if (!box) return;
    const offset = node.getBoundingClientRect().top - box.getBoundingClientRect().top;
    const lead = block === "center" ? (box.clientHeight - node.offsetHeight) / 2 : 16;
    box.scrollTo?.({ top: box.scrollTop + offset - lead, behavior });
  };

  const scrollBoxToEnd = (behavior: ScrollBehavior) => {
    const box = scrollContainerRef.current;
    box?.scrollTo?.({ top: box.scrollHeight, behavior });
  };

  const setAtBottom = (value: boolean) => {
    isAtBottom.current = value;
    setScrolledAway(!value);
  };

  /** Content that shrinks moves the box up by itself; its late scroll event must not read as the user scrolling up. */
  const acceptShrink = () => {
    const box = scrollContainerRef.current;
    if (box) lastScrollTop.current = Math.min(lastScrollTop.current, box.scrollHeight - box.clientHeight);
  };
  useLayoutEffect(acceptShrink, [chat.messages]);

  // Opens a conversation at its end and keeps it there while code, diagrams and pictures add height or a reply streams.
  // Scrolling up clears isAtBottom, which leaves the view where the user put it.
  useEffect(() => {
    isAtBottom.current = true;
    // eslint-disable-next-line react-hooks/set-state-in-effect -- resets jump state on conversation switch
    setScrolledAway(false);
    setCurrentPrompt(null);
    const box = scrollContainerRef.current;
    const content = contentRef.current;
    if (!box || !content) return;
    box.scrollTop = box.scrollHeight;
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(() => {
      acceptShrink();
      if (isAtBottom.current) box.scrollTop = box.scrollHeight;
      // A rewind can cut the transcript back to where the user is reading without any scroll event.
      else if (box.scrollHeight - box.scrollTop - box.clientHeight <= 1) {
        isAtBottom.current = true;
        setScrolledAway(false);
      }
    });
    observer.observe(content);
    observer.observe(box);
    return () => observer.disconnect();
  }, [chat.id]);

  const handleScroll = () => {
    if (!scrollContainerRef.current) return;
    const { scrollTop, scrollHeight, clientHeight } =
      scrollContainerRef.current;
    const distance = scrollHeight - scrollTop - clientHeight;
    // Any step up lets go of the bottom, however close; only coming back down re-engages it.
    if (scrollTop < lastScrollTop.current && distance > 1) setAtBottom(false);
    else if (distance < 100) setAtBottom(true);
    lastScrollTop.current = scrollTop;
    if (showJumpList) trackPrompt();
  };

  const scrollInput = {
    onWheel: (event: React.WheelEvent) => {
      if (event.deltaY < 0) setAtBottom(false);
    },
    onPointerDown: () => {
      draggingScroll.current = true;
    },
    onPointerUp: () => {
      draggingScroll.current = false;
    },
    onTouchStart: () => {
      draggingScroll.current = true;
    },
    onTouchEnd: () => {
      draggingScroll.current = false;
    },
  };

  // A tool call the turn is parked on; when it has scrolled out of view the bar brings it back.
  const pending = allSteps(chat.messages.at(-1)?.steps).find((step) => step.type === "approval" && step.approval && !step.answer)?.approval;

  const showApproval = () => {
    if (!pending) return;
    const card = [
      ...(scrollContainerRef.current?.querySelectorAll<HTMLElement>("[data-approval]") ?? []),
    ].find((node) => node.dataset.approval === pending.id);
    if (card) scrollNodeTo(card, "center", "smooth");
    card?.querySelector("button")?.focus({ preventScroll: true });
  };

  const chatImages = useMemo(() => trackImages(chat.messages), [chat.messages]);

  const jumpToLatest = () => {
    setAtBottom(true);
    scrollBoxToEnd("smooth");
  };

  return (
    <TranscriptViewContext.Provider value={chat.view ?? "normal"}>
    <ChatImagesContext.Provider value={chatImages}>
    <div data-region="transcript" tabIndex={-1} className="relative flex-1 min-h-0 flex flex-col">
      <div
        ref={scrollContainerRef}
        onScroll={handleScroll}
        {...scrollInput}
        className="flex-1 overflow-y-auto p-6 pt-10"
        // At the bottom this view holds its own place; the browser's anchoring would nudge it up as a turn slides in.
        style={{ overflowAnchor: scrolledAway ? undefined : "none" }}
      >
        <div ref={contentRef} className="space-y-6">
        {chat.messages.map((msg, idx) => msg.notice === "skill_draft" ? null : (
          <InView
            key={msg.id}
            estimatedHeight={100}
            forceRender={idx === chat.messages.length - 1 && chat.isGenerating}
            anchor={showJumpList && msg.role === "user" ? msg.id : undefined}
            className="scroll-mt-4"
          >
            <ErrorBoundary>
              {chat.compaction?.throughIndex === idx && (
                <div className="max-w-[var(--chat-column)] mx-auto py-4 flex items-center gap-3">
                  <div className="h-px flex-1 bg-rule" />
                  <span className="text-[0.75rem] text-text-secondary whitespace-nowrap">
                    {t("earlierCondensed")}
                  </span>
                  <div className="h-px flex-1 bg-rule" />
                </div>
              )}
              <MessageItem
                chatId={chat.id}
                msg={msg}
                idx={idx}
                isGenerating={chat.isGenerating}
                isLast={idx === chat.messages.length - 1}
                skillOffer={chat.messages[idx + 1]?.notice === "skill_draft" ? chat.messages[idx + 1] : undefined}
                onRegenerate={onRegenerate}
                onResume={onResume}
                onSwitchVersion={onSwitchVersion}
                copiedIndex={copiedIndex}
                copyToClipboard={copyToClipboard}
                settings={settings}
                onEditMessage={onEditMessage}
                onFork={onFork}
                onRewind={onRewind}
                onApproval={onApproval}
                onRevert={onRevert}
              />
            </ErrorBoundary>
          </InView>
        ))}
        {pendingNotes.map((note, index) => (
          <div key={`${index}:${note}`} className="group/steer max-w-[var(--chat-column)] mx-auto flex items-start gap-2 text-[0.875rem] text-text-secondary">
            <Icon name="user" size={14} className="mt-1 flex-shrink-0" />
            <span className="min-w-0 flex-1 whitespace-pre-wrap wrap-anywhere">
              <span className="text-text-tertiary me-1.5">{t("steerNote")}</span>
              {note}
              <span className="text-text-tertiary ms-1.5">{t("steerPending")}</span>
            </span>
            {queueCtx?.unsteer && (
              // Takes the note back before the turn reads it and puts it in the composer to edit.
              <button
                type="button"
                aria-label={t("steerCancel")}
                title={t("steerCancel")}
                onClick={() => {
                  if (queueCtx.unsteer?.(index)) restoreToComposer(note);
                }}
                className="flex size-6 flex-none items-center justify-center rounded-xs text-text-tertiary opacity-0 transition-opacity hover:text-text-primary focus-visible:opacity-100 group-hover/steer:opacity-100"
              >
                <Icon name="x" size={14} />
              </button>
            )}
          </div>
        ))}
        <div ref={messagesEndRef} />
        <div aria-live="polite" className="sr-only">
          {turnAnnouncement}
        </div>
        </div>
      </div>
      {showJumpList && (
        <PromptJumpList
          prompts={prompts}
          current={currentPrompt ?? prompts.at(-1)?.id ?? null}
          onJump={jumpToPrompt}
          t={t}
        />
      )}
      {scrolledAway && pending ? (
        <div className="pointer-events-none absolute inset-x-0 bottom-3 flex justify-center px-4">
          <div
            role="status"
            className="pointer-events-auto flex items-center gap-3 rounded-md border border-rule-strong bg-surface-base py-1.5 ps-3 pe-1.5 shadow-sm"
          >
            <span className="text-[0.8125rem] text-warn">{t("approvalNeeded")}</span>
            <Button variant="secondary" size="dense" onClick={showApproval}>
              {t("showApproval")}
            </Button>
          </div>
        </div>
      ) : scrolledAway && (
        <div className="pointer-events-none absolute inset-x-0 bottom-3 flex justify-center">
          <Button
            variant="secondary"
            size="dense"
            className="pointer-events-auto shadow-sm"
            icon={
              chat.isGenerating ? (
                <span className="relative flex h-2 w-2" aria-hidden="true">
                  <span className="animate-ping absolute inline-flex h-full w-full rounded-full bg-ember-1 opacity-75" />
                  <span className="relative inline-flex rounded-full h-2 w-2 bg-ember-2" />
                </span>
              ) : (
                <Icon name="arrow-down" size={16} />
              )
            }
            onClick={jumpToLatest}
          >
            {t("jumpToLatest")}
          </Button>
        </div>
      )}
    </div>
    </ChatImagesContext.Provider>
    </TranscriptViewContext.Provider>
  );
}
