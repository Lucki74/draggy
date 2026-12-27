import { useEffect } from "react";
import { allSteps } from "../agent/allSteps";
import { swallowed } from "../logger";
import type { ChatSession } from "../types";

/** A turn shorter than this was watched, not waited for. */
export const NOTICE_AFTER_MS = 5_000;
/** Notices closer together than this come as one, so chats that finish together do not flood the screen. */
export const NOTICE_GAP_MS = 10_000;

type Notice = "ready" | "failed" | "approval" | "question";

const NOTICE_TEXT: Record<Notice, string> = {
  ready: "noticeReady",
  failed: "noticeFailed",
  approval: "noticeApproval",
  question: "noticeQuestion",
};

interface Turn {
  startedAt: number;
  /** A routine says itself how its run went. */
  routine: boolean;
  /** The user was already called back for this turn and has not been here since. */
  told: boolean;
  /** This answer is done and the chat's next message follows, which is still the same wait. */
  queued: boolean;
  waitingFor: "approval" | "question" | null;
  timer?: ReturnType<typeof setTimeout>;
}

/** What the notices read from the app, as of its last render. */
export interface NoticeView {
  enabled: boolean;
  running: string[];
  sessions: ChatSession[];
  isRoutineRun: (chatId: string) => boolean;
  /** Whether the chat's next message starts by itself. A failed answer holds the queue back. */
  goesOn: (chatId: string, failed: boolean) => boolean;
  openChat: (chatId: string) => void;
  t: (key: string) => string;
}

/** What the turn on screen needs from the user before it can go on. */
function waitingFor(session: ChatSession | undefined): Turn["waitingFor"] {
  const reply = session?.messages?.findLast((message) => message.role === "assistant");
  const open = allSteps(reply?.steps).filter((step) => !step.isComplete);
  if (open.some((step) => step.type === "approval")) return "approval";
  return open.some((step) => step.type === "question" || step.type === "research_plan") ? "question" : null;
}

/** Calls the user back to a turn that took a while. Only the desktop side knows whether the window has the focus,
 * Browser pane included, so it has the last word on showing anything. */
export function createAnswerNotices() {
  let view: NoticeView | null = null;
  let running = new Set<string>();
  const turns = new Map<string, Turn>();
  const pending = new Map<string, Notice>();
  let lastSentAt = -Infinity;
  let gapTimer: ReturnType<typeof setTimeout> | undefined;

  const freshTurn = (chatId: string): Turn => ({
    startedAt: Date.now(),
    routine: Boolean(view?.isRoutineRun(chatId)),
    told: false,
    queued: false,
    waitingFor: null,
  });

  function send() {
    gapTimer = undefined;
    if (!view || pending.size === 0) return;
    const { t, sessions } = view;
    const chatIds = [...pending.keys()];
    const [chatId] = chatIds;
    const alone = chatIds.length === 1;
    const chatTitle = sessions.find((session) => session.id === chatId)?.title || t("newDiscussion");
    const title = alone ? chatTitle : "Draggy";
    const body = alone ? t(NOTICE_TEXT[pending.get(chatId)!]) : t("noticeSeveral").replace("{n}", String(chatIds.length));
    pending.clear();

    const called = chatIds.flatMap((id) => turns.get(id) ?? []);
    for (const turn of called) turn.told = true;
    const sentBefore = lastSentAt;
    lastSentAt = Date.now();
    void window.draggy
      ?.notifyDone(title, body, alone ? chatId : undefined)
      ?.then(({ shown }) => {
        if (shown) return;
        for (const turn of called) turn.told = false;
        lastSentAt = sentBefore;
      })
      .catch(swallowed("app", "a notification that did not show changes nothing"));
  }

  function post(chatId: string, notice: Notice) {
    if (!view?.enabled) return;
    pending.set(chatId, notice);
    if (gapTimer) return;
    const gapLeft = lastSentAt + NOTICE_GAP_MS - Date.now();
    if (gapLeft <= 0) send();
    else gapTimer = setTimeout(send, gapLeft);
  }

  function dropPending() {
    pending.clear();
    clearTimeout(gapTimer);
    gapTimer = undefined;
  }

  function setWaiting(chatId: string, turn: Turn, next: Turn["waitingFor"]) {
    if (turn.waitingFor === next) return;
    turn.waitingFor = next;
    clearTimeout(turn.timer);
    pending.delete(chatId);
    if (!next || turn.routine) return;
    const announce = () => {
      if (!turn.told) post(chatId, next);
    };
    const early = turn.startedAt + NOTICE_AFTER_MS - Date.now();
    if (early > 0) turn.timer = setTimeout(announce, early);
    else announce();
  }

  return {
    update(next: NoticeView) {
      view = next;
      if (!next.enabled) dropPending();
      const now = new Set(next.running);
      for (const chatId of now) {
        const known = turns.get(chatId);
        if (known?.queued) known.queued = false;
        else if (!known || !running.has(chatId)) {
          clearTimeout(known?.timer);
          turns.set(chatId, freshTurn(chatId));
        }
        setWaiting(chatId, turns.get(chatId)!, waitingFor(next.sessions.find((session) => session.id === chatId)));
      }
      // A stopped turn is never reported as finished, so what it waited for is withdrawn here.
      for (const chatId of running) {
        const turn = turns.get(chatId);
        if (turn && !now.has(chatId)) setWaiting(chatId, turn, null);
      }
      running = now;
    },

    /** A turn ended without being stopped. */
    finished(chatId: string, failed: boolean) {
      const turn = turns.get(chatId);
      if (!turn) return;
      if (view?.goesOn(chatId, failed)) {
        turn.queued = true;
        return;
      }
      setWaiting(chatId, turn, null);
      turns.delete(chatId);
      if (turn.routine || turn.told || Date.now() - turn.startedAt < NOTICE_AFTER_MS) return;
      post(chatId, failed ? "failed" : "ready");
    },

    /** The user is back at the window and sees for themselves; the next absence starts from nothing. */
    returned() {
      dropPending();
      for (const turn of turns.values()) turn.told = false;
    },

    /** A notification was clicked. Its chat may be gone by now. */
    clicked(chatId: string) {
      if (view?.sessions.some((session) => session.id === chatId)) view.openChat(chatId);
    },

    dispose() {
      dropPending();
      for (const turn of turns.values()) clearTimeout(turn.timer);
    },
  };
}

export type AnswerNotices = ReturnType<typeof createAnswerNotices>;

/** Keeps the notices up to date with the chats, and opens the chat whose notification was clicked. */
export function useAnswerNotices(notices: AnswerNotices, view: NoticeView) {
  useEffect(() => notices.update(view));

  useEffect(() => {
    window.addEventListener("focus", notices.returned);
    return () => {
      window.removeEventListener("focus", notices.returned);
      notices.dispose();
    };
  }, [notices]);

  // Registering takes a trip to the desktop side, so one listener stays for the life of the window.
  useEffect(() => window.draggy?.onNotifyOpen?.(notices.clicked), [notices]);
}
