import React, { useContext, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { asksForCode, AsksForCodeContext } from "./asksForCode";
import MessageItem, { type MessageItemProps } from "./MessageItem";
import { shownQuestion } from "./shownQuestion";
import { TranscriptViewContext, viewOf } from "./transcriptView";
import InView from "./InView";
import { createViewWatcher, ViewWatcherContext } from "./viewWatcher";
import { createReadingPlace, type ReadingPlace } from "./readingPlace";
import { useLiveMessage } from "../app/liveSessions";
import { JUMP_LIST_MIN_PROMPTS, PromptJumpList } from "./PromptJumpList";
import { ErrorBoundary } from "../ErrorBoundary";
import { Button, Icon } from "../ui";
import { ComposerQueueContext } from "./composerQueue";
import { restoreToComposer } from "./mentions";
import { ChatImagesContext } from "./AnswerImage";
import { ChatIdContext } from "./openEdits";
import { trackImages } from "../images/imageTracker";
import { shownMessage } from "../agent/turnHistory";
import type { AppSettings, ApprovalAnswer, ChatSession, Message } from "../types";
import { allSteps } from "../agent/allSteps";
import { provideReading, readingIn, readingRestored } from "../reload/place";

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
  copyToClipboard: (text: string, idx: number, isReply?: boolean) => Promise<void>;
  t: (key: string) => string;
}

/** How far ahead of the view a turn is built, in pixels. */
const MOUNT_AHEAD = 800;
/** Turns out of view that stay built, enough to scroll back a few screens at no cost. */
const KEEP_MOUNTED = 30;
/** A chat opens at its end, so its last question and answer are in view. */
const ROWS_AT_THE_END = 2;

const SCROLL_UP_KEYS = new Set(["ArrowUp", "PageUp", "Home", " "]);
/** After a reload, how long rows may still grow and move the place the user was reading. */
const RETURN_MS = 2000;
const USER_INPUT = ["wheel", "pointerdown", "keydown", "touchstart"];
/** How long after one of those keys the browser may still be scrolling smoothly. */
const SCROLL_KEY_MS = 400;

/** A turn that follows its own reply, so the text of a stream renders this row alone. */
function LiveMessageItem({ question, ...props }: MessageItemProps & { question?: Message }) {
  const wantsCode = useMemo(() => question !== undefined && asksForCode(question.textContent ?? question.content), [question]);
  return (
    <AsksForCodeContext.Provider value={wantsCode}>
      <MessageItem {...props} msg={useLiveMessage(props.isGenerating ? props.chatId : undefined, props.msg, props.idx)} />
    </AsksForCodeContext.Provider>
  );
}

/** What a reply answers, as the version on screen has it. */
function questionOf(messages: Message[], idx: number): Message | undefined {
  if (messages[idx].role !== "assistant") return undefined;
  for (let at = idx - 1; at >= 0; at--) {
    if (messages[at].role === "user" && !messages[at].notice) return shownMessage(messages[at]);
  }
  return undefined;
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
  const lastScrollHeight = useRef(0);
  const draggingScroll = useRef(false);
  const scrollKeyAt = useRef(-Infinity);
  /** A row was just opened or closed, so scrolling that keeps it in place is not the user coming back to the end. */
  const holdsPlace = useRef(false);
  const readingPlace = useRef<ReadingPlace | null>(null);
  // Mirrors isAtBottom for rendering; the ref stays the source of truth for the follow loop.
  const [scrolledAway, setScrolledAway] = useState(false);
  const prevGenerating = useRef(chat.isGenerating);
  const [turnAnnouncement, setTurnAnnouncement] = useState("");

  useEffect(() => {
    if (prevGenerating.current && !chat.isGenerating && chat.messages.length > 0) {
      // A failed or cut reply says so in its own alert or status line.
      const last = chat.messages[chat.messages.length - 1];
      setTurnAnnouncement(last.failed || last.cut || last.ending ? "" : t("turnComplete"));
    }
    prevGenerating.current = chat.isGenerating;
  }, [chat.isGenerating, chat.messages, t]);

  const prompts = useMemo(
    () => chat.messages.filter((msg) => msg.role === "user" && !msg.notice).map(shownQuestion).map((msg) => ({ id: msg.id, text: msg.typedText ?? msg.content })),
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
    const nodes = anchors();
    let low = 0;
    let high = nodes.length;
    while (low < high) {
      const middle = (low + high) >> 1;
      if (nodes[middle].getBoundingClientRect().top > top) high = middle;
      else low = middle + 1;
    }
    setCurrentPrompt(nodes[low - 1]?.dataset.anchor ?? prompts[0]?.id ?? null);
  };

  const jumpToPrompt = (id: string) => {
    setAtBottom(false);
    const node = anchors().find((one) => one.dataset.anchor === id);
    // Instant: turns mount as they come into view, so an animated scroll would land short.
    if (node) {
      scrollNodeTo(node, "start", "auto");
      readingPlace.current?.take(node);
    }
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

  /** How much of the content lies above the lower edge of the view. */
  const shownHeight = (box: HTMLElement, content: HTMLElement) =>
    content.offsetHeight - (box.scrollHeight - box.scrollTop - box.clientHeight);

  // A row that opens or closes stays under the pointer: the view stops following the end, and blank space stands in
  // for what a closing row takes away, or the end of the transcript would pull everything down.
  const holdPlace = (event: React.MouseEvent) => {
    const box = scrollContainerRef.current;
    const content = contentRef.current;
    if (!box || !content || !(event.target as Element).closest("[aria-expanded]:not([aria-haspopup]), summary")) return;
    if (isAtBottom.current) readingPlace.current?.take();
    isAtBottom.current = false;
    holdsPlace.current = true;
    content.style.minHeight = `${shownHeight(box, content)}px`;
  };

  const scrollBoxToEnd = (behavior: ScrollBehavior) => {
    const box = scrollContainerRef.current;
    box?.scrollTo?.({ top: box.scrollHeight, behavior });
  };

  const setAtBottom = (value: boolean) => {
    if (value) readingPlace.current?.drop();
    else if (isAtBottom.current) readingPlace.current?.take();
    isAtBottom.current = value;
    setScrolledAway(!value);
  };

  // Opens a conversation at its end and keeps it there while code, diagrams and pictures add height or a reply streams.
  // Scrolling up clears isAtBottom, which leaves the view where the user put it. Before the first paint, or the
  // start of the chat would show for a moment.
  useLayoutEffect(() => {
    isAtBottom.current = true;
    // eslint-disable-next-line react-hooks/set-state-in-effect -- resets jump state on conversation switch
    setScrolledAway(false);
    setCurrentPrompt(null);
    const box = scrollContainerRef.current;
    const content = contentRef.current;
    if (!box || !content) return;
    content.style.minHeight = "";
    box.scrollTop = box.scrollHeight;
    const place = createReadingPlace(box, content, {
      onScroll: (by) => {
        lastScrollTop.current += by;
      },
      isDragged: () => draggingScroll.current,
    });
    readingPlace.current = place;

    // After a reload the user reads on where they were. The messages load after the chat opens and grow as they are
    // drawn, so the place waits for its row and is held until the user moves.
    const reading = readingIn(chat.id);
    let returning = reading !== null;
    let arrived: ReturnType<typeof setTimeout> | undefined;
    const arrive = () => {
      if (returning) readingRestored();
      returning = false;
    };
    const goBack = () => {
      const row = reading && content.children[reading.row];
      if (!row) return;
      isAtBottom.current = false;
      setScrolledAway(true);
      const { top, height } = row.getBoundingClientRect();
      // A row that is not drawn yet is only a stand-in. Going past its end would leave it out of view, never drawn.
      box.scrollTop += top - box.getBoundingClientRect().top + Math.min(reading.offset, height);
      // Not a scroll of the user's, and from here on the reading place holds what is in view.
      lastScrollTop.current = box.scrollTop;
      place.take();
      if (height < reading.offset) return;
      arrived ??= setTimeout(arrive, RETURN_MS);
    };
    if (returning) goBack();
    for (const input of USER_INPUT) window.addEventListener(input, arrive, true);
    const letGo = () => {
      clearTimeout(arrived);
      for (const input of USER_INPUT) window.removeEventListener(input, arrive, true);
    };

    if (typeof ResizeObserver === "undefined") return letGo;
    const observer = new ResizeObserver(() => {
      lastScrollHeight.current = box.scrollHeight;
      lastScrollTop.current = Math.min(lastScrollTop.current, box.scrollHeight - box.clientHeight);
      if (returning) goBack();
      else if (isAtBottom.current) {
        box.scrollTop = box.scrollHeight;
        // Its scroll event comes later, and by then the user may have let go of the end.
        lastScrollTop.current = box.scrollTop;
      } else place.hold();
      // A rewind can cut the transcript back to where the user is reading without any scroll event.
      if (!isAtBottom.current && box.scrollHeight - box.scrollTop - box.clientHeight <= 1) {
        isAtBottom.current = true;
        setScrolledAway(false);
      } else if (!isAtBottom.current) setScrolledAway(true);
    });
    observer.observe(content);
    observer.observe(box);
    return () => {
      letGo();
      observer.disconnect();
      place.drop();
    };
  }, [chat.id]);

  // Where the user is reading, for a reload. At the end there is nothing to keep: a chat opens there.
  useEffect(
    () =>
      provideReading(() => {
        const box = scrollContainerRef.current;
        if (!box || isAtBottom.current) return null;
        const top = box.getBoundingClientRect().top;
        const rows = [...(contentRef.current?.children ?? [])].map((row) => row.getBoundingClientRect());
        const row = rows.findIndex((place) => place.bottom > top);
        return row === -1 ? null : { chatId: chat.id, row, offset: top - rows[row].top };
      }),
    [chat.id],
  );

  // On the window: after a click in the transcript its keys scroll it while the focus stays on the page, and a drag
  // that starts there can end anywhere.
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (SCROLL_UP_KEYS.has(event.key) && !(event.target as Element).closest?.("input, textarea, [contenteditable]")) scrollKeyAt.current = performance.now();
    };
    const onDragEnd = () => {
      draggingScroll.current = false;
    };
    window.addEventListener("keydown", onKeyDown);
    window.addEventListener("pointerup", onDragEnd);
    return () => {
      window.removeEventListener("keydown", onKeyDown);
      window.removeEventListener("pointerup", onDragEnd);
    };
  }, []);

  const handleScroll = () => {
    const box = scrollContainerRef.current;
    if (!box) return;
    // Blank space a closed row left goes as soon as it is scrolled out of view.
    const content = contentRef.current;
    const held = parseFloat(content?.style.minHeight ?? "");
    if (content && held > shownHeight(box, content)) content.style.minHeight = `${shownHeight(box, content)}px`;
    // Something above may have changed since the last frame, which is not part of the user's own scrolling.
    if (!isAtBottom.current) readingPlace.current?.scrolled();
    const { scrollTop, scrollHeight, clientHeight } = box;
    const distance = scrollHeight - scrollTop - clientHeight;
    // Content that shrinks moves the box up by itself, which must not read as the user scrolling up.
    const resized = scrollHeight !== lastScrollHeight.current;
    const byUser = draggingScroll.current || performance.now() - scrollKeyAt.current < SCROLL_KEY_MS;
    // Any step up lets go of the bottom, however close; only coming back down re-engages it.
    if (scrollTop < lastScrollTop.current && distance > 1) {
      if (!resized || byUser) setAtBottom(false);
    } else if (distance < (holdsPlace.current && !byUser ? 1 : 100) && scrollTop > lastScrollTop.current) setAtBottom(true);
    lastScrollTop.current = scrollTop;
    lastScrollHeight.current = scrollHeight;
    if (showJumpList) trackPrompt();
  };

  const scrollInput = {
    onWheel: (event: React.WheelEvent) => {
      holdsPlace.current = false;
      if (event.deltaY < 0) setAtBottom(false);
    },
    onPointerDown: () => {
      draggingScroll.current = true;
    },
    onTouchStart: () => {
      draggingScroll.current = true;
    },
    onTouchEnd: () => {
      draggingScroll.current = false;
    },
    onTouchCancel: () => {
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

  // Counted in the versions on screen, as the model counted them when it wrote each one.
  const chatImages = useMemo(() => trackImages(chat.messages.map(shownMessage)), [chat.messages]);

  const jumpToLatest = () => {
    if (contentRef.current) contentRef.current.style.minHeight = "";
    setAtBottom(true);
    scrollBoxToEnd("smooth");
  };

  const [watcher] = useState(() => createViewWatcher({ root: "[data-scroller]", margin: MOUNT_AHEAD, keep: KEEP_MOUNTED }));
  // The turns that were there when the chat opened do not slide in, now or when scrolled back to.
  const [opened, setOpened] = useState(() => ({ chatId: chat.id, ids: new Set(chat.messages.map((one) => one.id)) }));
  if (opened.chatId !== chat.id) setOpened({ chatId: chat.id, ids: new Set(chat.messages.map((one) => one.id)) });

  // Kept between renders, so a scroll or a key typed in the composer does not go through every turn.
  const { messages, isGenerating, compaction, id: chatId } = chat;
  const condensedUpTo = compaction?.throughIndex;
  const rows = useMemo(
    () =>
      messages.map((msg, idx) => msg.notice === "skill_draft" ? null : (
        <InView
          key={msg.id}
          estimatedHeight={100}
          forceRender={idx === messages.length - 1 && isGenerating}
          startsInView={idx >= messages.length - ROWS_AT_THE_END || idx === readingIn(chatId)?.row}
          anchor={showJumpList && msg.role === "user" ? msg.id : undefined}
          className="scroll-mt-4"
        >
          <ErrorBoundary>
            {condensedUpTo === idx && (
              <div className="max-w-[var(--chat-column)] mx-auto py-4 flex items-center gap-3">
                <div className="h-px flex-1 bg-rule" />
                <span className="text-[0.75rem] text-text-secondary whitespace-nowrap">
                  {t("earlierCondensed")}
                </span>
                <div className="h-px flex-1 bg-rule" />
              </div>
            )}
            <LiveMessageItem
              chatId={chatId}
              msg={msg}
              question={questionOf(messages, idx)}
              idx={idx}
              isGenerating={isGenerating}
              isLast={idx === messages.length - 1}
              arrives={!opened.ids.has(msg.id)}
              skillOffer={messages[idx + 1]?.notice === "skill_draft" ? messages[idx + 1] : undefined}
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
      )),
    [messages, isGenerating, condensedUpTo, chatId, showJumpList, opened, copiedIndex, settings, t, copyToClipboard,
      onRegenerate, onResume, onSwitchVersion, onEditMessage, onFork, onRewind, onApproval, onRevert],
  );

  return (
    <TranscriptViewContext.Provider value={viewOf(settings.transcriptView, chat)}>
    <ChatImagesContext.Provider value={chatImages}>
    <div data-region="transcript" tabIndex={-1} className="relative flex-1 min-h-0 flex flex-col">
      <div
        ref={scrollContainerRef}
        data-scroller
        onScroll={handleScroll}
        {...scrollInput}
        onClickCapture={holdPlace}
        // The scrollbar always keeps its place and the other side is as much wider, so the text lines up with the message
        // box below.
        className="flex-1 overflow-y-scroll p-6 pt-10 [scrollbar-gutter:stable_both-edges]"
        // At the bottom this view holds its own place; the browser's anchoring would nudge it up as a turn slides in.
        style={{ overflowAnchor: scrolledAway ? undefined : "none" }}
      >
        <div ref={contentRef} className="space-y-6">
        <ViewWatcherContext.Provider value={watcher}>
          <ChatIdContext.Provider value={chatId}>{rows}</ChatIdContext.Provider>
        </ViewWatcherContext.Provider>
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
