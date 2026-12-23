import { createOutputChain } from "./outputChain";
import { createStretcher } from "./stretch";
import { DUCK_GAIN } from "./voiceEngine";
import playerUrl from "./playerWorklet.ts?worker&url";
import { logRendererEvent, logSwallow } from "../logger";
import { uiFill } from "../i18n";
import type { ChunkLimits } from "./chunker";
import type { Utterance } from "./conversation";
import type { PlayerReport } from "./playerWorklet";
import type { VoiceTurn } from "./reply";
import type { Stretcher } from "./stretch";
import type { LocalVoiceApi, LocalVoiceCutpoint, LocalVoiceTtsDone } from "../types";

/** The renderer's half of the local voice stack. Rust hears and synthesises; this side owns the
 * speakers, so it alone knows how much of a reply was really heard. */

const DUCK_RAMP_S = 0.06;

/** Audio handed to the player ahead of what is heard. Its ring holds 60 s and drops what does not fit. */
const MAX_AHEAD_S = 40;

/** The audio thread answers a cancel within a few milliseconds; past this the last report stands. */
const CANCEL_ACK_MS = 100;

/** Rough speaking time per character, for a reply whose synthesis had not finished. */
const SECONDS_PER_CHARACTER = 0.06;

/** Rust splits sentences itself, so each is handed over the moment it is complete. */
export const NATIVE_CHUNKS: ChunkLimits = { min: 0, max: 220 };

/** The bytes a call may spread onto the stack at once. */
const BYTES_PER_CALL = 8192;

/** Little-endian float samples as base64. One 512-sample frame is a single call with no copy of the audio. */
export function encodeFloat32Base64(frame: Float32Array): string {
  const bytes = new Uint8Array(frame.buffer, frame.byteOffset, frame.byteLength);
  let binary = "";
  for (let start = 0; start < bytes.length; start += BYTES_PER_CALL) {
    binary += String.fromCharCode.apply(null, bytes.subarray(start, start + BYTES_PER_CALL) as unknown as number[]);
  }
  return btoa(binary);
}

/** Rust's 16-bit samples as the floats Web Audio plays. */
export function pcmToFloat32(pcm: readonly number[]): Float32Array<ArrayBuffer> {
  const samples = new Float32Array(pcm.length);
  for (let i = 0; i < samples.length; i++) samples[i] = pcm[i] / 32768;
  return samples;
}

/** Whether an event is about this turn. Rust keeps turn ids as text and may send one back that way. */
export function isTurn(turnId: number, expected: number | undefined): boolean {
  return Number(turnId) === expected;
}

const wordsOf = (text: string) => text.split(/\s+/).filter(Boolean);

const withoutEllipsis = (text: string) => (text.endsWith("…") ? text.slice(0, -1) : text);

/** The first `share` of a text's words, for speech that broke off. Only words heard whole count, so
 * it can be none ("…"). */
export function cutWords(text: string, share: number): string {
  const words = wordsOf(withoutEllipsis(text));
  const count = Math.min(words.length, Math.max(0, Math.floor(words.length * share)));
  return [...words.slice(0, count), ...(count < words.length || share < 1 ? ["…"] : [])].join(" ");
}

/** The text as it was written, cut where `said` (its first words, perhaps ending in "…") broke off. */
export function splitSpoken(text: string, said: string): { spoken: string; unspoken: string } {
  const count = wordsOf(withoutEllipsis(said)).length;
  if (count === 0) return { spoken: "", unspoken: text.trim() };
  const words = [...text.matchAll(/\S+/g)];
  if (count >= words.length) return { spoken: text.trim(), unspoken: "" };
  const last = words[count - 1];
  const end = last.index + last[0].length;
  return { spoken: text.slice(0, end).trim(), unspoken: text.slice(end).trim() };
}

/** How a reply that was cut short reads in the prompt: what the user heard, and what they did not. */
export function formatInterruptedAssistantTurn(turn: Pick<Utterance, "text" | "interruptedAtS" | "unspoken">): string {
  if (turn.interruptedAtS === undefined) return `${turn.text} [cut off here, the user started speaking]`;
  if (!turn.text) return `[Interrupted before any words were heard; unspoken]: "${turn.unspoken ?? ""}"`;
  const spoken = `[Spoken before user interrupted at ${turn.interruptedAtS.toFixed(1)}s]: "${turn.text}"`;
  return turn.unspoken ? `${spoken}\n[Unspoken / cut off]: "${turn.unspoken}"` : spoken;
}

/** The conversation as the model reads it. */
export function wireTurns(turns: readonly Utterance[]): VoiceTurn[] {
  return turns.map((turn) => ({
    role: turn.role,
    content: turn.cut ? formatInterruptedAssistantTurn(turn) : turn.text,
  }));
}

/** Set once Rust has answered. Until then the stack is taken to work, which it does on nearly every computer. */
let processorSupported = true;

export function noteProcessorSupport(supported: boolean) {
  processorSupported = supported;
}

/** Whether Talk runs on the local stack: it speaks English only, only the desktop app has it, and an old
 * processor cannot run it. Those keep the voices they had. */
export function usesNativeVoice(choice: { language: string; engine: string }): boolean {
  return processorSupported && Boolean(window.draggy?.voice) && choice.language === "en" && choice.engine === "neural";
}

/** Tauri runs invokes concurrently, so calls that must arrive in order each wait for the one before. */
export function createCallQueue(): <T>(call: () => T | Promise<T>) => Promise<T> {
  let tail: Promise<unknown> = Promise.resolve();
  return (call) => {
    const result = tail.then(call);
    tail = result.catch((error: unknown) => logSwallow("renderer.voice", error, "reported to whoever queued the call"));
    return result;
  };
}

export interface NativeVoiceOptions {
  rate: number;
  /** Audio of a reply started or stopped sounding. */
  onSpeakingChange: (speaking: boolean) => void;
  /** A flushed reply was heard to its end, or could not be spoken. Never called for one that was stopped. */
  onTurnEnd: (turnId: number, error?: string) => void;
}

export interface NativeVoiceEngine {
  beginTurn: (turnId: number) => void;
  enqueue: (text: string) => void;
  /** No more text is coming for this turn. */
  flush: () => void;
  /** Silences the turn at once and answers with where it broke off, or null when none was open. */
  stop: (interrupted: boolean) => Promise<LocalVoiceCutpoint | null>;
  /** Takes effect from the next sentence, without a restart. Answers with the voice now in use. */
  setVoice: (name: string) => Promise<string>;
  duck: (active: boolean) => void;
  /** Where the reply is, to the word or so, and how long its sound still takes to the ear. */
  position: () => { spoken: string; unspoken: string; latencyMs: number };
  dispose: () => void;
}

/** Every time here is in seconds of the speech as it was made, whatever speed it is played at. */
interface Turn {
  id: number;
  text: string;
  /** Made with the first audio, which says its rate. */
  stretcher: Stretcher | null;
  rate: number;
  /** Audio not handed to the player yet, because it is far enough ahead. */
  backlog: { samples: Float32Array<ArrayBuffer>; rate: number }[];
  receivedS: number;
  postedS: number;
  writes: number;
  playedS: number;
  sounding: boolean;
  finished: boolean;
  done: LocalVoiceTtsDone | null;
}

/** Where a reply broke off when Rust cannot say: the share of its time heard, as a share of its words. */
function estimateCut(turn: Turn, playedS: number, interrupted: boolean): LocalVoiceCutpoint {
  const totalS = turn.done ? turn.receivedS : Math.max(turn.receivedS, turn.text.length * SECONDS_PER_CHARACTER);
  const cut = splitSpoken(turn.text, cutWords(turn.text, totalS > 0 ? playedS / totalS : 0));
  return { turnId: turn.id, interrupted, interruptedAtS: playedS, ...cut, wordsHeard: wordsOf(cut.spoken).length };
}

/** Plays Rust's speech in `context`, which must be the microphone's own, or the system's echo
 * cancellation cannot tell the assistant's voice from the user's. */
export async function createNativeVoiceEngine(context: AudioContext, options: NativeVoiceOptions): Promise<NativeVoiceEngine> {
  const api = window.draggy?.voice as LocalVoiceApi;
  await context.audioWorklet.addModule(playerUrl);
  const node = new AudioWorkletNode(context, "voice-player", { numberOfInputs: 0, outputChannelCount: [1] });
  const chain = createOutputChain(context);
  node.connect(chain.input);

  const inOrder = createCallQueue();
  /** Turns waiting for the audio thread to say where a cancel landed. */
  const cancels = new Map<number, (playedS: number) => void>();
  let turn: Turn | null = null;
  let speaking = false;

  const setSpeaking = (value: boolean) => {
    if (speaking === value) return;
    speaking = value;
    options.onSpeakingChange(value);
  };

  /** Samples pulled by the audio thread are still on their way to the ear for the output latency. */
  const heardS = (played: number) =>
    Math.max(0, played / context.sampleRate - (context.outputLatency || 0)) * options.rate;

  const endTurn = (ended: Turn, error?: string) => {
    turn = null;
    api.playbackProgress({ turnId: ended.id, playedS: ended.playedS, active: false });
    // The end comes first, so a listener never sees a reply that is neither heard nor sounding.
    options.onTurnEnd(ended.id, error);
    setSpeaking(false);
  };

  const settle = (current: Turn) => {
    if (current.done && current.backlog.length === 0 && !current.sounding) endTurn(current, current.done.error);
  };

  const pump = (current: Turn) => {
    while (current.backlog.length > 0 && current.postedS - current.playedS < MAX_AHEAD_S) {
      const { samples, rate } = current.backlog.shift()!;
      current.postedS += (samples.length / rate) * options.rate;
      current.writes++;
      current.sounding = true;
      node.port.postMessage({ type: "pcm", samples, rate }, [samples.buffer]);
    }
    if (current.done && current.backlog.length === 0 && !current.finished) {
      current.finished = true;
      node.port.postMessage({ type: "finish" });
    }
  };

  /** A turn that cannot be spoken ends here; its text is still on screen. */
  const fail = (failed: Turn, error: string) => {
    if (turn !== failed) return;
    logRendererEvent("renderer.voice", "WARN", "local voice could not speak", { error, turn: failed.id });
    node.port.postMessage({ type: "cancel" });
    endTurn(failed, error);
  };

  /** A call about `mine`, skipped once the turn is over. */
  const forTurn = (mine: Turn, call: () => Promise<{ success: boolean; error?: string }>, onRefused?: (error: string) => void) => {
    inOrder(async () => {
      if (turn !== mine) return;
      const result = await call();
      if (!result.success) onRefused?.(result.error ?? "");
    }).catch((error: unknown) => fail(mine, error instanceof Error ? error.message : String(error)));
  };

  node.port.onmessage = (event: MessageEvent) => {
    const message = event.data as PlayerReport | { type: "overflow" | "underrun" };
    if (!("played" in message)) {
      logRendererEvent("renderer.voice", "WARN", "local voice playback gap", { kind: message.type });
      return;
    }
    const report = message;
    if (report.turn === null) return;
    if (report.type === "cancelled") {
      cancels.get(report.turn)?.(heardS(report.played));
      return;
    }
    const current = turn;
    if (!current || current.id !== report.turn) return;
    if (report.type === "idle") {
      // Written to since: this idle is already over.
      if (report.writes !== current.writes) return;
      current.playedS = Math.min(current.receivedS, (report.played / context.sampleRate) * options.rate);
      current.sounding = false;
      // Rust cuts by the last position it was told, and in the gap before the next sentence this is it.
      api.playbackProgress({ turnId: current.id, playedS: current.playedS, active: true });
      pump(current);
      settle(current);
      return;
    }
    // After a gap the output latency counts again, and what was heard before it stays heard.
    current.playedS = Math.max(current.playedS, heardS(report.played));
    api.playbackProgress({ turnId: current.id, playedS: current.playedS, active: true });
    pump(current);
  };

  const queueSamples = (current: Turn, samples: Float32Array<ArrayBuffer>, rate: number) => {
    current.rate = rate;
    if (samples.length > 0) current.backlog.push({ samples, rate });
  };

  const unsubscribe = [
    api.onTtsFrames((frame) => {
      if (!turn || !isTurn(frame.turnId, turn.id) || frame.pcm.length === 0) return;
      turn.stretcher ??= createStretcher(options.rate, frame.sampleRate);
      queueSamples(turn, turn.stretcher.push(pcmToFloat32(frame.pcm)), frame.sampleRate);
      turn.receivedS += frame.pcm.length / frame.sampleRate;
      pump(turn);
      setSpeaking(true);
    }),
    api.onTtsDone((done) => {
      if (!turn || !isTurn(done.turnId, turn.id)) return;
      turn.done = done;
      if (turn.stretcher) queueSamples(turn, turn.stretcher.flush(), turn.rate);
      pump(turn);
      settle(turn);
    }),
  ];

  const silence = (stopped: Turn): Promise<number> =>
    new Promise((resolve) => {
      const answer = (playedS: number) => {
        clearTimeout(timer);
        cancels.delete(stopped.id);
        resolve(Math.max(playedS, stopped.playedS));
      };
      const timer = setTimeout(() => answer(stopped.playedS), CANCEL_ACK_MS);
      cancels.set(stopped.id, answer);
      node.port.postMessage({ type: "cancel" });
    });

  const duck = (active: boolean) => {
    const now = context.currentTime;
    const gain = chain.gain.gain;
    gain.cancelScheduledValues(now);
    gain.setValueAtTime(gain.value, now);
    gain.linearRampToValueAtTime(active ? DUCK_GAIN : 1, now + DUCK_RAMP_S);
  };

  const stop = async (interrupted: boolean): Promise<LocalVoiceCutpoint | null> => {
    const stopped = turn;
    if (!stopped) return null;
    turn = null;
    const silenced = silence(stopped);
    setSpeaking(false);
    const playedS = await silenced;
    api.playbackProgress({ turnId: stopped.id, playedS, active: false });
    try {
      const cut = await inOrder(() => api.speakStop({ turnId: stopped.id, playedS, interrupted }));
      // Text Rust no longer took, because the user already spoke, was still part of the reply.
      return { ...cut, ...splitSpoken(stopped.text, cut.spoken) };
    } catch (error) {
      logSwallow("renderer.voice", error, "the cut is estimated from the time heard");
      return estimateCut(stopped, playedS, interrupted);
    }
  };

  return {
    beginTurn(turnId) {
      if (turn) void stop(false);
      const mine: Turn = {
        id: turnId,
        text: "",
        stretcher: null,
        rate: 0,
        backlog: [],
        receivedS: 0,
        postedS: 0,
        writes: 0,
        playedS: 0,
        sounding: false,
        finished: false,
        done: null,
      };
      turn = mine;
      duck(false);
      node.port.postMessage({ type: "begin", turn: turnId });
      // No voice is named, so the active one speaks and a switch is heard within the same reply.
      forTurn(mine, () => api.speakStart({ turnId, rate: options.rate }), (error) => fail(mine, error));
    },

    enqueue(text) {
      const piece = text.trim();
      const mine = turn;
      if (!piece || !mine) return;
      mine.text += `${piece} `;
      // The space ends the sentence for the splitter in Rust. A refused push means the user just spoke over
      // the reply, which the barge-in event reports.
      forTurn(mine, () => api.speakPush({ turnId: mine.id, text: `${piece} ` }));
    },

    flush() {
      const mine = turn;
      if (mine) forTurn(mine, () => api.speakFlush({ turnId: mine.id }));
    },

    stop,

    async setVoice(name) {
      const result = await api.setVoice(name);
      if (!result.success) throw new Error(result.error || uiFill("voiceUnknown", { voice: name }));
      return result.voice ?? name;
    },

    duck,

    position() {
      const { spoken, unspoken } = turn && turn.playedS > 0 ? estimateCut(turn, turn.playedS, false) : { spoken: "", unspoken: "" };
      return { spoken, unspoken, latencyMs: (context.outputLatency || 0) * 1000 };
    },

    dispose() {
      turn = null;
      for (const off of unsubscribe) off();
      node.port.onmessage = null;
      node.port.postMessage({ type: "cancel" });
      node.disconnect();
      chain.dispose();
    },
  };
}
