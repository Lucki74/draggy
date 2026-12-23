import { buildVoicePrompt } from "../prompts";
import { isBackchannel } from "./backchannel";
import { startCapture } from "./capture";
import { createSentenceChunker, speakableText } from "./chunker";
import { HISTORY_TURNS, PAINT_INTERVAL_MS, SEED_CHARS } from "./constants";
import { NATIVE_CHUNKS, createCallQueue, createNativeVoiceEngine, encodeFloat32Base64, isTurn, wireTurns } from "./nativeVoice";
import { LOCAL_PHONON_VOICES, resolveLocalPhononVoice } from "./neuralVoice";
import { generateReply, searchTheWeb } from "./reply";
import { warmTalkModel } from "./talkModel";
import { stripCues } from "./vocalSounds";
import { uiText } from "../i18n";
import { logRendererEvent, logSwallow, swallowed } from "../logger";
import type { Capture } from "./capture";
import type { Activity, Conversation, ConversationConfig, ConversationHooks, ConversationView, Utterance } from "./conversation";
import type { NativeVoiceEngine } from "./nativeVoice";
import type { LocalVoiceApi, LocalVoiceCutpoint, LocalVoiceHearingState, LocalVoiceUtterance } from "../types";

/** A conversation on the local stack. Rust decides when a turn ends and when the user is talking over
 * the assistant; this side answers, plays, and records exactly how much of each reply was heard. */

/** The microphone delivers a frame every 32 ms, so the last syllable lands just after the key is let go. */
const PUSH_TO_TALK_TAIL_MS = 120;

/** Frames waiting for Rust before new ones are dropped: 10 s, far past any healthy backlog. */
const MAX_WAITING_FRAMES = 312;

/** The notes sit in the model's own turns, and a small model repeats what it finds there. */
const CUTPOINT_PROMPT =
  "Square-bracketed notes in your earlier turns record where the user interrupted you: what they heard, and what they did not. " +
  "Do not repeat what they heard. Go on from there or change course, whichever their new message asks for. " +
  "Never say or write such a note yourself.";

/** Settles once the conversation before has let go of the one session there is. Without the wait, its late
 * close would end the session of the conversation that replaced it. */
let released: Promise<unknown> = Promise.resolve();

/** A reply from the first token until it was heard to the end or cut short. */
interface Answer {
  id: number;
  raw: string;
  text: string;
  controller: AbortController;
  /** Waiting for the web. */
  searching: boolean;
  generated: boolean;
  /** The voice is through with it: heard to the end, or unable to speak it. */
  voiced: boolean;
}

/** Clock marks of the reply in progress, for the stage breakdown. */
interface Marks {
  silence: number;
  transcript: number;
  token?: number;
  fragment?: number;
}

export async function openNativeConversation(
  config: ConversationConfig,
  hooks: ConversationHooks,
  initial: ConversationView,
): Promise<Conversation> {
  const openedAt = performance.now();
  const api = window.draggy?.voice as LocalVoiceApi;
  const system = `${buildVoicePrompt(config.searchEnabled)}\n\n${CUTPOINT_PROMPT}`;
  const model = initial.model;
  const chunker = createSentenceChunker(config.language, NATIVE_CHUNKS);

  let counter = 0;
  let history: Utterance[] = (config.history ?? [])
    .filter((turn) => turn.text.trim())
    .slice(-HISTORY_TURNS)
    .map((turn) => ({ id: ++counter, role: turn.role, text: turn.text.slice(0, SEED_CHARS) }));
  let view: ConversationView = {
    ...initial,
    turns: history,
    nativeVoice: true,
    activeVoice: resolveLocalPhononVoice(config.neuralVoice),
    availableVoices: [...LOCAL_PHONON_VOICES],
    inputMode: config.inputMode ?? "hands-free",
    pushToTalkHeld: false,
    lastInterrupted: null,
  };

  let capture: Capture | null = null;
  let engine: NativeVoiceEngine | null = null;
  let closed = false;
  let level = 0;
  let speaking = false;
  let hearing: LocalVoiceHearingState = "listening";
  let answer: Answer | null = null;
  let marks: Marks | null = null;
  let painted = 0;
  /** Running between letting go of the push-to-talk key and handing the turn over. */
  let tail: ReturnType<typeof setTimeout> | null = null;

  const publish = (patch: Partial<ConversationView>) => {
    view = { ...view, ...patch };
    hooks.onView(view);
  };

  const pushToTalk = () => view.inputMode === "push-to-talk";

  /** What the conversation is doing, from what is true right now. */
  const activityNow = (): Activity => {
    if (view.pushToTalkHeld || hearing === "speech" || hearing === "checking_turn") return "hearing";
    if (hearing === "transcribing") return "thinking";
    if (answer?.searching) return "searching";
    if (speaking) return "speaking";
    return answer ? "thinking" : "listening";
  };
  const settle = () => {
    const activity = activityNow();
    if (view.activity !== activity) publish({ activity });
  };

  // ------------------------------------------------------------------ hearing

  const toRust = createCallQueue();
  let waiting = 0;
  let deaf = false;
  /** Said in one hold of the key and transcribed during the next. The two are one turn. */
  let kept = "";

  const onFrame = (frame: Float32Array) => {
    if (closed || view.stage !== "live") return;
    // Between holds nothing is sent, so talk in the room is never heard at all.
    if (pushToTalk() && !view.pushToTalkHeld && !tail) return;
    if (waiting >= MAX_WAITING_FRAMES) {
      if (!deaf) logRendererEvent("renderer.voice", "WARN", "hearing fell behind: microphone frames dropped", { waiting });
      deaf = true;
      return;
    }
    waiting++;
    const pushToTalkActive = pushToTalk() ? true : undefined;
    const assistantSpeaking = speaking;
    toRust(() =>
      api.feed({ pcmBase64: encodeFloat32Base64(frame), assistantSpeaking, bargeInEnabled: !pushToTalkActive, pushToTalkActive }),
    )
      .then(() => {
        deaf = false;
      })
      .catch((error: unknown) => {
        // Said once: a stack that is down fails on every frame.
        if (!deaf && !closed) publish({ error: error instanceof Error ? error.message : String(error) });
        deaf = true;
      })
      .finally(() => {
        waiting--;
      });
  };

  const forgetHearing = () => {
    hearing = "listening";
    kept = "";
    toRust(() => api.resetHearing()).catch(swallowed("renderer.voice", "the next frames start a turn all the same"));
  };

  // ------------------------------------------------------------------ answers

  const file = (turn: Utterance) => {
    history = [...history, turn].slice(-HISTORY_TURNS);
    publish({ turns: history });
    // A reply nobody heard is kept for the model, but is not a message in the chat.
    if (turn.text) hooks.onTurn?.(turn);
  };

  /** Files a reply that was both written and heard. */
  const complete = (current: Answer) => {
    if (answer !== current || !current.generated || !current.voiced) return;
    answer = null;
    const text = current.text.trim();
    if (text) file({ id: current.id, role: "assistant", text });
    settle();
  };

  const cutShort = async (current: Answer, known?: LocalVoiceCutpoint) => {
    answer = null;
    current.controller.abort();
    // Written, but not yet a whole sentence, so the voice never got it.
    const unsaid = stripCues(chunker.flush() ?? "").trim();
    chunker.reset();
    // The event's cut rests on the last report; the player's own answer is exact to the sample.
    const cut = (await engine?.stop(true)) ?? known;

    const spoken = cut?.spoken.trim() ?? "";
    const queued = cut?.unspoken.trim() ?? "";
    const unspoken = spoken || queued ? [queued, unsaid].filter(Boolean).join(" ") : current.text.trim();
    logRendererEvent("renderer.voice", "DEBUG", "reply interrupted", {
      turn: current.id,
      atS: cut?.interruptedAtS,
      wordsHeard: cut?.wordsHeard,
    });
    if (!spoken && !unspoken) return;
    const atS = cut?.interruptedAtS ?? 0;
    file({
      id: current.id,
      role: "assistant",
      text: spoken,
      cut: true,
      interruptedAtS: atS,
      unspoken,
      wordsHeard: cut?.wordsHeard ?? 0,
    });
    publish({ lastInterrupted: { atS, spoken, unspoken } });
  };

  let cutting: Promise<void> = Promise.resolve();

  /** Ends the reply in progress: silent and no longer generating before this returns. The promise
   * settles once it is filed as what was heard of it and what was not. */
  const interrupt = (known?: LocalVoiceCutpoint): Promise<void> => {
    if (answer) cutting = cutShort(answer, known);
    return cutting;
  };

  const say = (piece: string) => {
    // Phonon has no laugh or breath of its own, so a cue would be read out.
    const text = stripCues(piece).trim();
    if (!text) return;
    if (marks?.token !== undefined) marks.fragment ??= performance.now();
    engine?.enqueue(text);
  };

  const respond = async (question: string) => {
    const current: Answer = {
      id: ++counter,
      raw: "",
      text: "",
      controller: new AbortController(),
      searching: false,
      generated: false,
      voiced: false,
    };
    const startedAt = performance.now();
    const mine = () => !closed && answer === current;
    answer = current;
    logRendererEvent("renderer.voice", "INFO", "reply started", { turn: current.id, chars: question.length });
    file({ id: ++counter, role: "user", text: question });
    settle();
    chunker.reset();
    engine?.beginTurn(current.id);

    const paint = (force: boolean) => {
      const now = performance.now();
      if (!force && now - painted < PAINT_INTERVAL_MS) return;
      painted = now;
      publish({ turns: [...history, { id: current.id, role: "assistant", text: current.text }] });
    };

    try {
      await generateReply(
        { model, system, turns: wireTurns(history), searchEnabled: config.searchEnabled, signal: current.controller.signal, search: searchTheWeb },
        {
          onSpeech: (piece) => {
            if (!mine()) return;
            if (marks) marks.token ??= performance.now();
            current.searching = false;
            current.raw += piece;
            current.text = stripCues(current.raw);
            for (const sentence of chunker.push(piece)) say(sentence);
            paint(false);
          },
          onSearch: () => {
            if (!mine()) return;
            current.searching = true;
            settle();
            say(speakableText(hooks.strings.lookingItUp, config.language));
          },
        },
      );
    } catch (error) {
      if (!mine()) return;
      // What was written before it failed is still spoken and kept.
      logRendererEvent("renderer.voice", "ERROR", "reply failed", { error, turn: current.id });
      publish({ error: error instanceof Error ? error.message : String(error) });
    }
    if (!mine()) return;

    const rest = chunker.flush();
    if (rest) say(rest);
    engine?.flush();
    current.searching = false;
    current.generated = true;
    if (current.text) paint(true);
    logRendererEvent("renderer.voice", "INFO", "reply finished", {
      turn: current.id,
      chars: current.text.length,
      durMs: Math.round(performance.now() - startedAt),
    });
    settle();
    complete(current);
  };

  // -------------------------------------------------------------------- turns

  const holding = () => view.pushToTalkHeld === true || tail !== null;

  const takeTurn = async (utterance: Pick<LocalVoiceUtterance, "text" | "transcribeMs" | "turnMs">) => {
    if (closed) return;
    const text = [kept, utterance.text.trim()].filter(Boolean).join(" ");
    kept = "";
    // The user is speaking again already, and an answer now would talk over them.
    if (holding()) {
      kept = text;
      settle();
      return;
    }
    // "Mhm" over a reply is not a turn. With nothing being said, "yes" is an answer.
    if (!text || (answer && isBackchannel(text, config.language))) {
      settle();
      return;
    }
    await interrupt();
    if (closed) return;
    if (holding()) {
      kept = text;
      return;
    }
    const now = performance.now();
    marks = { silence: now - utterance.transcribeMs - utterance.turnMs, transcript: now };
    publish({ error: "" });
    // Not awaited: the next thing said must be able to interrupt this reply.
    void respond(text);
  };

  /** One turn is settled before the next is looked at, or two quick ones could be answered out of order. */
  const inTurn = createCallQueue();

  /** The last hold had no words in it, so what was kept from the one before is the whole turn. */
  const takeKept = () => {
    if (!kept || holding()) return;
    inTurn(() => (kept ? takeTurn({ text: "", transcribeMs: 0, turnMs: 0 }) : undefined)).catch(
      swallowed("renderer.voice", "a failed reply reports itself"),
    );
  };

  const onSpeakingChange = (active: boolean) => {
    speaking = active;
    if (active) {
      publish({ lastInterrupted: null });
      if (marks?.token !== undefined && marks.fragment !== undefined) {
        const audio = performance.now();
        publish({
          replyMs: Math.round(audio - marks.silence),
          stages: {
            transcribeMs: Math.round(marks.transcript - marks.silence),
            firstTokenMs: Math.round(marks.token - marks.transcript),
            firstFragmentMs: Math.round(marks.fragment - marks.token),
            firstAudioMs: Math.round(audio - marks.fragment),
          },
        });
      }
      marks = null;
    }
    settle();
  };

  const onTurnEnd = (turnId: number, error?: string) => {
    if (error) publish({ error });
    if (answer?.id !== turnId) return;
    answer.voiced = true;
    complete(answer);
  };

  const unsubscribe: (() => void)[] = [];
  const listen = () => {
    unsubscribe.push(
      api.onHearingState(({ state }) => {
        hearing = state;
        // Quieter the moment a voice appears; a cough brings the level straight back.
        if (speaking) engine?.duck(state !== "listening");
        settle();
        if (state === "listening") takeKept();
      }),
      api.onBargeIn((cut) => {
        // One that comes late is about a reply already over. The input mode may have changed since: Rust has stopped.
        if (closed || !isTurn(cut.turnId, answer?.id)) return;
        void interrupt(cut).then(settle);
      }),
      api.onEngineFailed(({ stage, kind }) => {
        logRendererEvent("renderer.voice", "WARN", "a listening model failed", { stage, kind });
        // Without an end-of-turn answer the silence limit still ends the turn, so there is nothing to tell.
        if (stage !== "end_of_turn") publish({ error: uiText("voiceHearingFailed") });
      }),
      api.onUtterance((utterance) => {
        hearing = "listening";
        if (speaking) engine?.duck(false);
        logRendererEvent("renderer.voice", "INFO", "turn transcribed", {
          chars: utterance.text.length,
          transcribeMs: utterance.transcribeMs,
          turnMs: utterance.turnMs,
        });
        inTurn(() => takeTurn(utterance)).catch((error: unknown) => {
          logRendererEvent("renderer.voice", "ERROR", "turn failed", { error });
          publish({ error: error instanceof Error ? error.message : String(error) });
          settle();
        });
      }),
    );
  };

  // ------------------------------------------------------------- push to talk

  const dropTail = () => {
    if (tail) clearTimeout(tail);
    tail = null;
  };

  const press = () => {
    // Pressed again before the last hold was handed over: the two are one turn.
    dropTail();
    publish({ pushToTalkHeld: true });
    void interrupt().then(settle);
    settle();
  };

  const release = () => {
    publish({ pushToTalkHeld: false });
    tail = setTimeout(() => {
      tail = null;
      toRust(() => api.commit())
        .then(({ pending }) => {
          if (!pending) takeKept();
        })
        .catch((error: unknown) => {
          if (!closed) publish({ error: error instanceof Error ? error.message : String(error) });
        });
    }, PUSH_TO_TALK_TAIL_MS);
    settle();
  };

  // --------------------------------------------------------------- open, close

  let ending: Promise<void> | null = null;
  const before = released;
  let letGo = () => {};
  released = new Promise<void>((resolve) => {
    letGo = resolve;
  });

  /** Files what was heard of the last reply, then lets go of the microphone and every model. */
  const shutDown = (): Promise<void> => {
    ending ??= (async () => {
      closed = true;
      dropTail();
      capture?.setMuted(true);
      try {
        await interrupt();
      } finally {
        for (const off of unsubscribe) off();
        engine?.dispose();
        capture?.stop();
        await api.close().catch(swallowed("renderer.voice", "the stack was not open"));
      }
    })();
    ending.catch(swallowed("renderer.voice", "the models are asked to unload all the same")).then(letGo);
    return ending;
  };

  const guard = () => {
    if (config.signal?.aborted) throw new DOMException("Voice mode was closed", "AbortError");
  };

  // The awaits below do not see the signal, so Cancel closes the microphone right away.
  let wake = () => {};
  const cancelled = new Promise<void>((resolve) => {
    wake = resolve;
  });
  const onAbort = () => {
    closed = true;
    capture?.stop();
    wake();
  };
  config.signal?.addEventListener("abort", onAbort, { once: true });

  try {
    hooks.onStep({ label: hooks.strings.preparing, percent: 0, measured: false });
    await before;
    guard();

    // The microphone prompt comes first: it is the only step that fails for a reason the user can act on.
    capture = await startCapture({
      onLevel: (value) => {
        level = value;
      },
      onFrame,
    });
    guard();

    hooks.onStep({ label: hooks.strings.loadingSpeechModel, percent: 0, measured: false });
    const warming = warmTalkModel(model);
    listen();
    const opened = await api.open({ voice: view.activeVoice });
    guard();
    if (!opened.success) throw new Error(opened.error || hooks.strings.noVoiceOutput);
    const activeVoice = opened.activeVoice || view.activeVoice!;
    const making = createNativeVoiceEngine(capture.context, { rate: config.rate, onSpeakingChange, onTurnEnd });
    // Cancelling closes the audio context under it, and nothing promises that the module then still loads.
    engine = (await Promise.race([making, cancelled])) ?? null;
    if (!engine) making.then((late) => late.dispose()).catch(swallowed("renderer.voice", "it was cancelled"));
    guard();

    hooks.onStep({ label: hooks.strings.warmingUp, percent: 100, measured: false });
    // A chat model can take a minute to load, and nobody who cancelled should hold the session that long.
    await Promise.race([warming, cancelled]);
    guard();
    config.signal?.removeEventListener("abort", onAbort);

    logRendererEvent("renderer.voice", "INFO", "conversation live", {
      engine: "native",
      model,
      hearingThreads: opened.hearingThreads,
      ttsThreads: opened.ttsThreads,
      durMs: Math.round(performance.now() - openedAt),
    });
    publish({
      stage: "live",
      voice: "neural",
      detector: "neural",
      activeVoice,
      availableVoices: opened.voices?.length ? opened.voices : view.availableVoices,
    });
  } catch (error) {
    const aborted = error instanceof DOMException && error.name === "AbortError";
    logRendererEvent("renderer.voice", aborted ? "INFO" : "ERROR", "native conversation did not open", { error });
    await shutDown().catch((failure: unknown) => logSwallow("renderer.voice", failure, "the first failure is the one to report"));
    throw error;
  }

  // ----------------------------------------------------------------- controls

  const setMuted = (muted: boolean) => {
    capture?.setMuted(muted);
    forgetHearing();
    if (muted) void interrupt().then(settle);
    publish({ muted });
    settle();
  };

  return {
    stop() {
      if (ending) return;
      logRendererEvent("renderer.voice", "INFO", "conversation stopped", { turns: history.length });
      void shutDown().catch(swallowed("renderer.voice", "the screen is already gone"));
      publish({ stage: "idle", activity: "listening", pushToTalkHeld: false });
    },

    setMuted,

    skip() {
      void interrupt().then(settle);
    },

    async setVoice(name) {
      if (!engine || name === view.activeVoice) return;
      publish({ activeVoice: await engine.setVoice(name) });
    },

    setInputMode(mode) {
      if (mode === view.inputMode) return;
      logRendererEvent("renderer.voice", "INFO", "input mode changed", { mode });
      dropTail();
      forgetHearing();
      publish({ inputMode: mode, pushToTalkHeld: false });
      // Holding the key is the mute here, so a muted microphone would only look broken.
      if (mode === "push-to-talk" && view.muted) setMuted(false);
      settle();
    },

    setPushToTalk(held) {
      if (!pushToTalk() || closed || view.muted || held === view.pushToTalkHeld) return;
      if (held) press();
      else release();
    },

    level: () => level,

    view: () => view,
  };
}
