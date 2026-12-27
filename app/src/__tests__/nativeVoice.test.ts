// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { installFakeDraggyApi, clearFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";
import type { Conversation, ConversationConfig, ConversationView, Utterance } from "../voice/conversation";
import { translations } from "../translations";
import type { VoiceTurn } from "../voice/reply";
import type { LocalVoiceCutpoint } from "../types";

/** A conversation on the local stack, with Rust's events played by hand. The player is the real
 * worklet, run a render quantum at a time, so what counts as heard is what it really put out. */

const RATE = 48000;
const TTS_RATE = 24000;

type Port = { onmessage: ((event: MessageEvent) => void) | null; postMessage: (message: unknown) => void };
type Player = { port: Port; process: (inputs: Float32Array[][], outputs: Float32Array[][]) => boolean };

let PlayerClass: (new () => Player) | null = null;
let player: Player | null = null;
let onFrame: (frame: Float32Array) => void = () => {};
const stopCapture = vi.fn();
const setMicMuted = vi.fn();
const addedModules: AudioContext[] = [];
let micContext: AudioContext;

interface Request {
  system: string;
  turns: VoiceTurn[];
  signal: AbortSignal;
}
interface Reply {
  request: Request;
  say: (text: string) => void;
  search: () => void;
  finish: () => void;
  fail: (error: Error) => void;
}
let replies: Reply[] = [];
/** The chat model getting ready. */
let warming: Promise<void> = Promise.resolve();

vi.mock("../voice/playerWorklet.ts?worker&url", () => ({ default: "player.js" }));
vi.mock("../voice/capture", () => ({
  startCapture: async (events: { onFrame: (frame: Float32Array) => void }) => {
    onFrame = events.onFrame;
    return { stop: stopCapture, setMuted: setMicMuted, context: micContext, denoising: () => false };
  },
}));
vi.mock("../voice/talkModel", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../voice/talkModel")>()),
  warmTalkModel: () => warming,
}));
vi.mock("../voice/reply", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../voice/reply")>()),
  generateReply: (request: Request, events: { onSpeech: (text: string) => void; onSearch: (query: string) => void }) =>
    new Promise((resolve, reject) => {
      request.signal.addEventListener("abort", () => reject(new DOMException("aborted", "AbortError")));
      replies.push({
        request,
        say: events.onSpeech,
        search: () => events.onSearch("q"),
        finish: () => resolve({ spoken: "", searched: null, end: { reason: "length", tokens: 200, reasoningChars: 900 } }),
        fail: reject,
      });
    }),
}));

const { openConversation } = await import("../voice/conversation");

/** Every volume the voice was told to go to. */
const ramps: number[] = [];

function fakeContext(): AudioContext {
  const param = () => ({ value: 1, cancelScheduledValues() {}, setValueAtTime() {}, linearRampToValueAtTime: (value: number) => void ramps.push(value) });
  const node = () => ({ connect() {}, disconnect() {} });
  const context = {
    sampleRate: RATE,
    currentTime: 0,
    destination: {},
    audioWorklet: { addModule: async () => void addedModules.push(context as unknown as AudioContext) },
    createBiquadFilter: () => ({ ...node(), frequency: param(), Q: param(), gain: param() }),
    createDynamicsCompressor: () => ({ ...node(), threshold: param(), knee: param(), ratio: param(), attack: param(), release: param() }),
    createGain: () => ({ ...node(), gain: param() }),
  };
  return context as unknown as AudioContext;
}

const strings = {
  preparing: "preparing",
  noModel: "no model",
  warmingUp: "warming",
  loadingSpeechModel: "speech",
  loadingNeuralVoice: "voice",
  lookingItUp: "Let me look that up.",
  noVoiceOutput: "no voice",
};

const config: ConversationConfig = {
  language: "en",
  preferredModel: "",
  chatModel: "chat-model",
  installed: ["chat-model"],
  engine: "neural",
  systemVoice: "",
  neuralVoice: "F1",
  rate: 1,
  searchEnabled: false,
  sounds: true,
};

let fake: FakeApi;
let talk: Conversation | null = null;
let views: ConversationView[] = [];
let filed: Utterance[] = [];
const voice = () => fake.localVoice;
const api = () => fake.localVoice.api;
const view = () => talk!.view();

/** Lets queued calls and their answers through. */
const settle = async () => {
  for (let i = 0; i < 30; i++) await Promise.resolve();
};

async function open(patch: Partial<ConversationConfig> = {}) {
  talk = await openConversation(
    { ...config, ...patch },
    { onView: (next) => views.push(next), onStep: () => {}, onTurn: (turn) => filed.push(turn), strings },
  );
  return talk;
}

async function hear(text: string, times: { beganMsAgo?: number; endedMsAgo?: number; durationS?: number } = {}) {
  voice().utterance.emit({ text, durationS: 1, transcribeMs: 120, turnMs: 50, beganMsAgo: 1500, endedMsAgo: 450, ...times, ended: true });
  await settle();
}

/** Moves the clock on without waiting. */
let skipped = 0;
const now = performance.now.bind(performance);
const later = (ms: number) => {
  skipped += ms;
  vi.spyOn(performance, "now").mockImplementation(() => now() + skipped);
};

const turnId = () => api().speakStart.mock.calls.at(-1)![0].turnId;

function synthesise(seconds: number, id: number = turnId()) {
  const pcm = new Array<number>(Math.round(seconds * TTS_RATE)).fill(8000);
  voice().ttsFrames.emit({ turnId: id, pcm, sampleRate: TTS_RATE, sentenceIndex: 0, durationS: seconds });
}

/** Runs the audio thread for this long. */
function play(seconds: number) {
  for (let done = 0; done < seconds * RATE; done += 128) player!.process([], [[new Float32Array(128)]]);
}

const bargeIn = (cut: Partial<Omit<LocalVoiceCutpoint, "interrupted">>) => ({
  turnId: turnId(),
  interrupted: true as const,
  interruptedAtS: 0,
  spoken: "",
  unspoken: "",
  wordsHeard: 0,
  ...cut,
});

const frameOf = (value: number) => new Float32Array(512).fill(value);

beforeEach(async () => {
  Object.assign(globalThis, {
    sampleRate: RATE,
    AudioWorkletProcessor: class {
      port: Port = { onmessage: null, postMessage() {} };
    },
    registerProcessor: (_name: string, registered: new () => Player) => {
      PlayerClass = registered;
    },
  });
  if (!PlayerClass) await import("../voice/playerWorklet");
  vi.stubGlobal(
    "AudioWorkletNode",
    class {
      port: Port;
      constructor() {
        const made = new PlayerClass!();
        player = made;
        this.port = { onmessage: null, postMessage: (data) => made.port.onmessage?.({ data } as MessageEvent) };
        made.port.postMessage = (data) => this.port.onmessage?.({ data } as MessageEvent);
      }
      connect() {}
      disconnect() {}
    },
  );
  micContext = fakeContext();
  addedModules.length = 0;
  replies = [];
  warming = Promise.resolve();
  views = [];
  filed = [];
  stopCapture.mockClear();
  setMicMuted.mockClear();
  fake = installFakeDraggyApi();
});

afterEach(async () => {
  talk?.stop();
  await settle();
  talk = null;
  vi.restoreAllMocks();
  skipped = 0;
  vi.useRealTimers();
  vi.unstubAllGlobals();
  clearFakeDraggyApi();
});

describe("a conversation on the local voice", () => {
  it("opens the stack, plays in the microphone's own audio context, and goes live", async () => {
    await open();
    expect(api().open).toHaveBeenCalledExactlyOnceWith({ voice: "Miles" });
    expect(addedModules).toEqual([micContext]);
    expect(view()).toMatchObject({ stage: "live", nativeVoice: true, activeVoice: "Miles", inputMode: "hands-free", voice: "neural" });
    expect(view().availableVoices).toHaveLength(7);
    expect(api().download).not.toHaveBeenCalled();
  });

  it("sends each microphone frame to Rust, in order, one at a time", async () => {
    await open();
    const release: (() => void)[] = [];
    api().feed.mockImplementation(() => new Promise((resolve) => release.push(() => resolve({ prob: 0, speaking: false }))));
    onFrame(frameOf(0.25));
    onFrame(frameOf(0.5));
    await settle();
    expect(api().feed).toHaveBeenCalledTimes(1);
    release[0]();
    await settle();
    expect(api().feed).toHaveBeenCalledTimes(2);
    const first = api().feed.mock.calls.map(([payload]) => {
      const bytes = Uint8Array.from(atob(payload.pcmBase64), (letter) => letter.charCodeAt(0));
      expect(bytes).toHaveLength(2048);
      return new Float32Array(bytes.buffer)[0];
    });
    expect(first).toEqual([0.25, 0.5]);
    expect(api().feed.mock.calls[0][0]).toMatchObject({ assistantSpeaking: false, bargeInEnabled: true });
    release[1]();
  });

  it("answers what was heard, speaks it, and files it once it was heard to the end", async () => {
    await open();
    await hear("how long is the build");
    expect(replies[0].request.turns.at(-1)).toEqual({ role: "user", content: "how long is the build" });
    expect(view().activity).toBe("thinking");

    replies[0].say("About two minutes. ");
    replies[0].say("The tests take longer.");
    replies[0].finish();
    await settle();
    expect(api().speakPush.mock.calls.map(([call]) => call.text)).toEqual(["About two minutes. ", "The tests take longer. "]);
    expect(api().speakFlush).toHaveBeenCalledExactlyOnceWith({ turnId: turnId() });

    synthesise(1);
    expect(view().activity).toBe("speaking");
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 1 });
    play(0.5);
    // Written and synthesised in full, but half of it is still in the buffer.
    expect(filed.map((turn) => turn.role)).toEqual(["user"]);
    onFrame(frameOf(0));
    await settle();
    expect(api().feed.mock.calls.at(-1)![0].assistantSpeaking).toBe(true);

    play(1);
    expect(filed.at(-1)).toMatchObject({ role: "assistant", text: "About two minutes. The tests take longer." });
    expect(filed.at(-1)!.cut).toBeUndefined();
    expect(view().activity).toBe("listening");
    expect(view().stages).toMatchObject({ transcribeMs: 170 });
    expect(api().playbackProgress.mock.calls.at(-1)![0]).toMatchObject({ playedS: expect.closeTo(1, 2), active: false });
  });

  it("reports only what left the speakers, never what is waiting to", async () => {
    await open();
    await hear("go on");
    replies[0].say("A long answer. ");
    synthesise(5);
    play(1);
    const heard = api().playbackProgress.mock.calls.map(([call]) => call.playedS);
    expect(heard.length).toBeGreaterThan(15);
    expect(heard).toEqual([...heard].sort((a, b) => a - b));
    expect(heard.at(-1)).toBeGreaterThan(0.9);
    expect(heard.at(-1)).toBeLessThanOrEqual(1);
  });

  it("counts what was heard in seconds of speech when it plays faster", async () => {
    await open({ rate: 1.25 });
    await hear("go on");
    replies[0].say("A long answer. ");
    replies[0].finish();
    await settle();
    synthesise(5);
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 5 });
    play(2);
    const { playedS } = api().playbackProgress.mock.calls.at(-1)![0];
    expect(playedS).toBeGreaterThan(2.4);
    expect(playedS).toBeLessThanOrEqual(2.5);
    play(2.1);
    expect(filed.at(-1)?.role).toBe("assistant");
    expect(api().playbackProgress.mock.calls.at(-1)![0]).toMatchObject({ playedS: expect.closeTo(5, 1), active: false });
  });

  it("loses no audio of a reply longer than the player holds", async () => {
    await open();
    await hear("tell me everything");
    replies[0].say("Everything. ");
    replies[0].finish();
    await settle();
    for (let i = 0; i < 9; i++) synthesise(10);
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 90 });
    play(91);
    expect(api().playbackProgress.mock.calls.at(-1)![0]).toMatchObject({ playedS: expect.closeTo(90, 1), active: false });
    expect(filed.at(-1)?.role).toBe("assistant");
  });

  it("takes Rust's turn ids back as text", async () => {
    await open();
    await hear("hello there");
    replies[0].say("Hi. ");
    synthesise(1, String(turnId()) as unknown as number);
    expect(view().activity).toBe("speaking");
  });

  it("unloads everything when it ends, after filing what was heard of the last reply", async () => {
    await open();
    await hear("how long is the build");
    replies[0].say("About two minutes, give or take. ");
    synthesise(2);
    play(1);
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, interruptedAtS: 1, spoken: "About two", unspoken: "minutes, give or take.", wordsHeard: 2 });
    talk!.stop();
    expect(setMicMuted).toHaveBeenLastCalledWith(true);
    await settle();
    expect(replies[0].request.signal.aborted).toBe(true);
    expect(filed.at(-1)).toMatchObject({ role: "assistant", text: "About two", cut: true });
    expect(stopCapture).toHaveBeenCalled();
    expect(api().close).toHaveBeenCalledOnce();
    expect(voice().utterance.count + voice().bargeIn.count + voice().hearingState.count + voice().ttsFrames.count + voice().ttsDone.count + voice().engineFailed.count).toBe(0);
  });

  it("unloads everything when it could not open, and says why", async () => {
    api().open.mockResolvedValue({ success: false, error: "not enough memory" });
    await expect(open()).rejects.toThrow("not enough memory");
    expect(api().close).toHaveBeenCalledOnce();
    expect(stopCapture).toHaveBeenCalled();
  });

  it("unloads everything when it is cancelled while the models load", async () => {
    const controller = new AbortController();
    let loaded = () => {};
    api().open.mockImplementation(() => new Promise((resolve) => (loaded = () => resolve({ success: true }))));
    const opening = open({ signal: controller.signal });
    opening.catch(() => undefined);
    await settle();
    controller.abort();
    expect(stopCapture).toHaveBeenCalled();
    loaded();
    await expect(opening).rejects.toMatchObject({ name: "AbortError" });
    expect(api().close).toHaveBeenCalledOnce();
  });

  it("does not reopen before the last session has let go", async () => {
    await open();
    let closed = () => {};
    api().close.mockImplementationOnce(() => new Promise((resolve) => (closed = () => resolve({ success: true }))));
    talk!.stop();
    const again = open();
    await settle();
    expect(api().open).toHaveBeenCalledTimes(1);
    closed();
    await again;
    expect(api().open).toHaveBeenCalledTimes(2);
  });

  it("is not closed by a cancelled opening that ends after Talk was opened again", async () => {
    const controller = new AbortController();
    let loaded = () => {};
    api().open.mockImplementationOnce(() => new Promise((resolve) => (loaded = () => resolve({ success: true }))));
    const first = open({ signal: controller.signal });
    first.catch(() => undefined);
    await settle();
    controller.abort();
    const second = open();
    await settle();
    expect(api().open).toHaveBeenCalledTimes(1);
    loaded();
    await expect(first).rejects.toMatchObject({ name: "AbortError" });
    await second;
    expect(api().open).toHaveBeenCalledTimes(2);
    // The one close belongs to the first opening, and came before the second session began.
    expect(api().close).toHaveBeenCalledOnce();
    expect(api().close.mock.invocationCallOrder[0]).toBeLessThan(api().open.mock.invocationCallOrder[1]);
    expect(view().stage).toBe("live");
  });

  it("lets go at once when it is cancelled while the chat model loads", async () => {
    warming = new Promise(() => {});
    const controller = new AbortController();
    const opening = open({ signal: controller.signal });
    opening.catch(() => undefined);
    await settle();
    expect(api().close).not.toHaveBeenCalled();
    controller.abort();
    await expect(opening).rejects.toMatchObject({ name: "AbortError" });
    expect(api().close).toHaveBeenCalledOnce();
  });

  it("lets go when it is cancelled while the player loads, even if that never ends", async () => {
    const controller = new AbortController();
    let asked = false;
    Object.assign(micContext.audioWorklet, { addModule: () => ((asked = true), new Promise(() => {})) });
    const opening = open({ signal: controller.signal });
    opening.catch(() => undefined);
    await settle();
    expect(asked).toBe(true);
    controller.abort();
    await expect(opening).rejects.toMatchObject({ name: "AbortError" });
    expect(api().close).toHaveBeenCalledOnce();
  });

  it("says when a listening model failed, unless the turn ends all the same", async () => {
    await open();
    voice().engineFailed.emit({ stage: "end_of_turn", kind: "Backend" });
    expect(view().error).toBe("");
    voice().engineFailed.emit({ stage: "speech_to_text", kind: "Backend" });
    expect(view().error).toBe(translations.en.voiceHearingFailed);
    await hear("hello there");
    expect(view().error).toBe("");
  });

  it("tells Rust a sentence was heard whole when the next one is not there yet", async () => {
    await open();
    await hear("go on");
    replies[0].say("A sentence. ");
    synthesise(1);
    // Bluetooth adds latency, and a report that stopped short would leave the last words unheard.
    Object.assign(micContext, { outputLatency: 0.2 });
    play(1.2);
    expect(api().playbackProgress.mock.calls.at(-1)![0]).toEqual({ turnId: turnId(), playedS: 1, active: true });
    // The next sentence starts behind that latency, and must not take the last words back.
    synthesise(1);
    play(0.18);
    expect(api().playbackProgress.mock.calls.at(-1)![0].playedS).toBe(1);
    talk!.skip();
    await settle();
    expect(api().speakStop.mock.calls.at(-1)![0].playedS).toBeGreaterThanOrEqual(1);
  });

  it("speaks what a failed reply had written, and shows the failure", async () => {
    await open();
    await hear("how long is the build");
    replies[0].say("About two minutes");
    replies[0].fail(new Error("the model stopped"));
    await settle();
    expect(view().error).toBe("the model stopped");
    expect(api().speakPush.mock.calls.at(-1)![0].text).toBe("About two minutes ");
    synthesise(0.5);
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 0.5 });
    play(1);
    expect(filed.at(-1)).toMatchObject({ role: "assistant", text: "About two minutes" });
  });

  it("says and shows that a reply had no words, and answers the next question", async () => {
    await open();
    await hear("how long is the build");
    replies[0].finish();
    await settle();
    const notice = translations.en.voiceNoAnswer;
    expect(view().error).toBe(notice);
    expect(api().speakPush.mock.calls.map(([call]) => call.text).join("").trim()).toBe(notice);
    synthesise(0.5);
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 0.5 });
    play(1);
    expect(view().activity).toBe("listening");
    expect(filed.map((turn) => turn.role)).toEqual(["user"]);

    await hear("and the tests");
    expect(view().error).toBe("");
    replies[1].say("Two minutes.");
    replies[1].finish();
    await settle();
    expect(view().error).toBe("");
  });

  it("shows why a reply could not be spoken, and keeps its text", async () => {
    api().speakStart.mockResolvedValue({ success: false, error: "voice file is damaged" });
    await open();
    await hear("how long is the build");
    replies[0].say("About two minutes.");
    replies[0].finish();
    await settle();
    expect(view().error).toBe("voice file is damaged");
    expect(filed.at(-1)).toMatchObject({ role: "assistant", text: "About two minutes." });
    expect(view().activity).toBe("listening");
  });

  it("shows that it is searching even while it says so", async () => {
    await open();
    await hear("what is the weather");
    replies[0].search();
    await settle();
    expect(api().speakPush.mock.calls.at(-1)![0].text).toBe("Let me look that up. ");
    synthesise(1);
    expect(view().activity).toBe("searching");
    replies[0].say("Sunny. ");
    voice().hearingState.emit({ state: "listening" });
    expect(view().activity).toBe("speaking");
  });
});

describe("talking over the assistant", () => {
  const cut = { interruptedAtS: 2.4, spoken: "The build takes", unspoken: "two minutes. Then the tests run.", wordsHeard: 3 };
  /** What the event says, from the last report before the voice was silenced. */
  const early = { interruptedAtS: 2.1, spoken: "The build", unspoken: "takes two minutes. Then the tests run.", wordsHeard: 2 };

  async function midReply() {
    await open();
    await hear("how long is the build");
    replies[0].say("The build takes two minutes. Then the tests run. ");
    synthesise(5);
    play(2.4);
    later(2400);
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...cut });
  }

  /** Talks over the reply and says something that is a turn. */
  async function cutIn(event: Parameters<typeof bargeIn>[0] = early) {
    voice().bargeIn.emit(bargeIn(event));
    await hear("hold on");
  }
  const cutTurn = () => filed.filter((turn) => turn.role === "assistant").at(-1);

  it("silences the voice at once, and stops the model once there are words", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    expect(replies[0].request.signal.aborted).toBe(false);
    const out = new Float32Array(128);
    play(0.05);
    player!.process([], [[out]]);
    expect(Math.max(...out)).toBe(0);
    await settle();
    const stopped = api().speakStop.mock.calls.at(-1)![0];
    expect(stopped).toMatchObject({ turnId: bargeIn(cut).turnId, interrupted: true });
    // The 120 ms prebuffer was full from the start, so what was pulled is what was heard.
    expect(stopped.playedS).toBeCloseTo(2.4, 1);
    // Later frames of the dead turn stay silent.
    synthesise(1);
    play(0.3);
    player!.process([], [[out]]);
    expect(Math.max(...out)).toBe(0);
    await hear("hold on");
    expect(replies[0].request.signal.aborted).toBe(true);
    expect(replies).toHaveLength(2);
  });

  it("files exactly what was heard, and what was not", async () => {
    await midReply();
    await cutIn();
    expect(cutTurn()).toMatchObject({
      role: "assistant",
      text: "The build takes",
      cut: true,
      interruptedAtS: 2.4,
      unspoken: "two minutes. Then the tests run.",
      wordsHeard: 3,
    });
    expect(view().lastInterrupted).toEqual({ atS: 2.4, spoken: cut.spoken, unspoken: cut.unspoken });
  });

  it("counts words that were written but never reached the voice as not heard", async () => {
    await midReply();
    replies[0].say("And after that");
    await cutIn();
    expect(cutTurn()).toMatchObject({ text: "The build takes", unspoken: "two minutes. Then the tests run. And after that" });
  });

  it("tells the model where it was cut in the very next request", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    await hear("and on the old laptop");
    expect(replies).toHaveLength(2);
    expect(replies[1].request.turns).toEqual([
      { role: "user", content: "how long is the build" },
      {
        role: "assistant",
        content: '[Spoken before user interrupted at 2.4s]: "The build takes"\n[Unspoken / cut off]: "two minutes. Then the tests run."',
      },
      { role: "user", content: "and on the old laptop" },
    ]);
    expect(replies[1].request.system).toContain("Never say or write such a note yourself");
    // The cue lasts until the next reply is heard.
    expect(view().lastInterrupted).not.toBeNull();
    replies[1].say("Longer. ");
    synthesise(1);
    expect(view().lastInterrupted).toBeNull();
  });

  it("cuts a reply that was fully written but not fully heard", async () => {
    await midReply();
    replies[0].finish();
    await settle();
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 5 });
    expect(filed).toHaveLength(1);
    voice().bargeIn.emit(bargeIn(early));
    play(5);
    await hear("hold on");
    expect(filed).toHaveLength(3);
    expect(filed[1]).toMatchObject({ text: "The build takes", cut: true });
  });

  it("does not pretend words were heard when none were", async () => {
    await midReply();
    const unheard = { interruptedAtS: 0.1, spoken: "", unspoken: "The build takes two minutes. Then the tests run.", wordsHeard: 0 };
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...unheard });
    voice().bargeIn.emit(bargeIn(unheard));
    await hear("wait");
    expect(filed.map((turn) => turn.text)).toEqual(["how long is the build", "wait"]);
    expect(view().turns[1]).toMatchObject({ role: "assistant", text: "", cut: true, wordsHeard: 0 });
    expect(replies[1].request.turns[1].content).toBe(
      '[Interrupted before any words were heard; unspoken]: "The build takes two minutes. Then the tests run."',
    );
  });

  it("keeps the event's cut when the voice was already gone", async () => {
    await midReply();
    api().speakStop.mockClear();
    // The voice failed, but the reply is still being written.
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 5 });
    play(5);
    await cutIn();
    expect(api().speakStop).not.toHaveBeenCalled();
    expect(cutTurn()).toMatchObject({ text: "The build", cut: true, interruptedAtS: 2.1 });
  });

  it("takes an interruption that was on its way when the input mode changed", async () => {
    await midReply();
    const sent = bargeIn(early);
    talk!.setInputMode("push-to-talk");
    voice().bargeIn.emit(sent);
    await settle();
    expect(filed.at(-1)).toMatchObject({ text: "The build takes", cut: true });
    expect(view().activity).toBe("listening");
  });

  it("survives Rust refusing text for the reply just before it says why", async () => {
    await midReply();
    api().speakPush.mockResolvedValue({ success: false });
    api().speakFlush.mockResolvedValue({ success: false });
    replies[0].say("One more thing.");
    replies[0].finish();
    await settle();
    expect(filed).toHaveLength(1);
    await cutIn();
    expect(cutTurn()).toMatchObject({ text: "The build takes", unspoken: "two minutes. Then the tests run. One more thing.", cut: true });
  });

  it("ignores a barge-in about a reply that is already over", async () => {
    await midReply();
    const late = bargeIn(early);
    voice().bargeIn.emit(late);
    await hear("and on the old laptop");
    voice().bargeIn.emit(late);
    await settle();
    expect(replies[1].request.signal.aborted).toBe(false);
  });

  const pushed = () => api().speakPush.mock.calls.filter(([call]) => call.turnId === turnId()).map(([call]) => call.text.trim());

  it("carries on over an mhm too short to silence it, but takes it as an answer when nothing is being said", async () => {
    await midReply();
    await hear("yeah");
    expect(replies).toHaveLength(1);
    expect(replies[0].request.signal.aborted).toBe(false);
    talk!.skip();
    await settle();
    await hear("yeah");
    expect(replies).toHaveLength(2);
  });

  it("goes on from the word it stopped at when an mhm silenced it", async () => {
    await midReply();
    const before = turnId();
    voice().bargeIn.emit(bargeIn(early));
    await settle();
    // Written while it is silent, and spoken after what was left.
    replies[0].say("Then it ships. ");
    await hear("Mm-hmm.");
    expect(replies).toHaveLength(1);
    expect(turnId()).not.toBe(before);
    expect(pushed()).toEqual(["two minutes. Then the tests run. Then it ships."]);
    expect(filed).toHaveLength(1);
    expect(view().lastInterrupted).toBeNull();

    synthesise(3);
    expect(view().activity).toBe("speaking");
    replies[0].finish();
    await settle();
    expect(api().speakFlush.mock.calls.at(-1)![0]).toEqual({ turnId: turnId() });
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 3 });
    play(4);
    await settle();
    expect(filed[1]).toMatchObject({ role: "assistant", text: "The build takes two minutes. Then the tests run. Then it ships." });
    expect(filed[1].cut).toBeUndefined();
  });

  it("goes on after a cough, which no words follow", async () => {
    await midReply();
    replies[0].finish();
    await settle();
    voice().hearingState.emit({ state: "speech" });
    voice().bargeIn.emit(bargeIn(early));
    voice().hearingState.emit({ state: "transcribing" });
    await settle();
    expect(pushed()).toEqual(["The build takes two minutes.", "Then the tests run."]);
    voice().hearingState.emit({ state: "listening" });
    await settle();
    expect(pushed()).toEqual(["two minutes. Then the tests run."]);
    expect(api().speakFlush.mock.calls.at(-1)![0]).toEqual({ turnId: turnId() });
  });

  it("counts from the start of the reply when it is cut after going on", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    await hear("mhm");
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, interruptedAtS: 1.1, spoken: "two minutes.", unspoken: "Then the tests run.", wordsHeard: 2 });
    await cutIn({ interruptedAtS: 1, spoken: "two", unspoken: "minutes. Then the tests run.", wordsHeard: 1 });
    expect(cutTurn()).toMatchObject({ text: "The build takes two minutes.", unspoken: "Then the tests run.", wordsHeard: 5, cut: true });
    expect(cutTurn()!.interruptedAtS).toBeCloseTo(3.5);
  });

  it("takes a yes over its last word as the answer to it", async () => {
    await midReply();
    replies[0].finish();
    await settle();
    const whole = { interruptedAtS: 5, spoken: "The build takes two minutes. Then the tests run.", unspoken: "", wordsHeard: 9 };
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...whole });
    voice().bargeIn.emit(bargeIn(whole));
    await hear("yes");
    expect(replies).toHaveLength(2);
    expect(replies[1].request.turns.at(-1)).toEqual({ role: "user", content: "yes" });
  });

  it("goes on when the input mode changes before the words come", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    talk!.setInputMode("push-to-talk");
    await settle();
    expect(pushed()).toEqual(["two minutes. Then the tests run."]);
    expect(replies[0].request.signal.aborted).toBe(false);
  });

  const feedsBargeIn = async () => {
    onFrame(frameOf(0.1));
    await settle();
    return api().feed.mock.calls.at(-1)![0].bargeInEnabled;
  };

  const linter = { interruptedAtS: 1, spoken: "The linter", unspoken: "takes ten seconds.", wordsHeard: 2 };

  it("goes on when it only heard itself, and cannot be silenced by that for ever", async () => {
    await midReply();
    expect(await feedsBargeIn()).toBe(true);
    voice().bargeIn.emit(bargeIn(early));
    await hear("the build take");
    expect(replies).toHaveLength(1);
    expect(pushed()).toEqual(["two minutes. Then the tests run."]);
    // Once can be chance, twice in one reply is not.
    expect(await feedsBargeIn()).toBe(true);
    synthesise(3);
    play(1);
    await hear("two minutes");
    expect(await feedsBargeIn()).toBe(false);
    expect(view().hearsItself).toBeFalsy();

    // The next reply gets a fresh chance, and after one more echo it stays off.
    await hear("what about the linter");
    expect(replies).toHaveLength(2);
    replies[1].say("The linter takes ten seconds. ");
    synthesise(3);
    play(1);
    later(1500);
    expect(await feedsBargeIn()).toBe(true);
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...linter });
    voice().bargeIn.emit(bargeIn(linter));
    await hear("the linter");
    expect(view().hearsItself).toBe(true);
    await hear("and the formatter");
    expect(replies).toHaveLength(3);
    expect(await feedsBargeIn()).toBe(false);
  });

  it("knows its own voice misheard when it faded as the reply got quieter", async () => {
    await midReply();
    voice().hearingState.emit({ state: "speech" });
    later(1000);
    await hear("The bill", { beganMsAgo: 1200, endedMsAgo: 700 });
    expect(replies).toHaveLength(1);
    // Said for longer than an echo lasts, it is the user.
    voice().hearingState.emit({ state: "speech" });
    later(1000);
    await hear("The bill", { beganMsAgo: 1200, endedMsAgo: 300 });
    expect(replies).toHaveLength(2);
  });

  it("answers the user who repeats its words for longer than an echo lasts", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    await settle();
    later(1000);
    await hear("the build takes two minutes", { endedMsAgo: 500 });
    expect(replies).toHaveLength(2);
  });

  it("does not take the user's words for its own when they began before it sounded", async () => {
    await open();
    await hear("how long is the build");
    replies[0].say("The build takes two minutes. ");
    synthesise(3);
    play(1);
    later(1000);
    const heard = { interruptedAtS: 1, spoken: "The build", unspoken: "takes two minutes.", wordsHeard: 2 };
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...heard });
    voice().bargeIn.emit(bargeIn(heard));
    await hear("the build", { beganMsAgo: 1400, endedMsAgo: 50 });
    expect(replies).toHaveLength(2);
  });

  it("knows its own first words, which Rust counts from a little before them", async () => {
    await open();
    await hear("how long is the build");
    replies[0].say("The build takes two minutes. ");
    synthesise(3);
    play(1);
    later(1000);
    await hear("the build", { beganMsAgo: 1100, endedMsAgo: 50 });
    expect(replies).toHaveLength(1);
  });

  it.each([
    ["Should I", "Should I run the tests?", 2],
    ["No.", "No, the build is fine as it is.", 1],
    ["What", "What happens is that the build waits.", 1],
  ])("takes %s over “%s” for the user once, and after that for its echo", async (said, reply, heardWords) => {
    expect(await sayOver(reply, heardWords, said, 400)).toBe(true);
    expect(await sayOver(reply, heardWords, said, 400)).toBe(false);
  });

  it("goes on listening over its replies after several quick answers that it had said itself", async () => {
    for (let turn = 0; turn < 4; turn++) await sayOver("No, the build is fine as it is.", 1, "No.", 400);
    expect(view().hearsItself).toBeFalsy();
    await hear("go ahead then", { beganMsAgo: 700, endedMsAgo: 400 });
    expect(await feedsBargeIn()).toBe(true);
  });

  it("gets quieter for a voice, and back up when it was nothing or had its say", async () => {
    await midReply();
    for (const after of ["listening", "words"]) {
      ramps.length = 0;
      voice().hearingState.emit({ state: "speech" });
      expect(ramps.at(-1)).toBeLessThan(1);
      if (after === "listening") voice().hearingState.emit({ state: "listening" });
      else {
        voice().hearingState.emit({ state: "transcribing" });
        await hear("mhm");
      }
      expect(ramps.at(-1), after).toBe(1);
    }
  });

  it("never takes When it for the user", async () => {
    expect(await sayOver("When it finishes, run the tests.", 2, "When it", 400)).toBe(false);
  });

  it("does not go on answering the late echo of its own question", async () => {
    const ask = async (at: number) => {
      replies[at].say("Should I run the tests? ");
      replies[at].finish();
      await settle();
      synthesise(2);
      later(2000);
      voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 2 });
      play(3);
      await settle();
      await hear("Run the tests.", { beganMsAgo: 1300, endedMsAgo: 100 });
      return replies.length - at - 1;
    };
    await open();
    await hear("anything else");
    expect(await ask(0)).toBe(1);
    expect(await ask(1)).toBe(0);
  });

  it("gives the user the benefit of the doubt again after a reply that never came back", async () => {
    const question = "Should I write it in Python or Rust?";
    expect(await sayOver(question, 7, "Rust.", 400)).toBe(true);
    const at = replies.length - 1;
    replies[at].say("Rust it is. ");
    replies[at].finish();
    await settle();
    synthesise(1);
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 1 });
    play(2);
    later(2000);
    await settle();
    await hear("and the other one", { beganMsAgo: 700, endedMsAgo: 400 });
    expect(await sayOver(question, 7, "Rust.", 400)).toBe(true);
  });

  /** A whole reply with a second of it heard, and then the user, in the order and at the times Rust sends it. */
  const sayOver = async (reply: string, heardWords: number, said: string, voiceMs = 334) => {
    if (!talk) await open();
    if (replies.at(-1)?.request.signal.aborted !== false) await hear("go ahead then", { beganMsAgo: 700, endedMsAgo: 400 });
    const asked = replies.length;
    const words = reply.split(" ");
    if (view().activity !== "speaking") {
      replies.at(-1)!.say(`${reply} `);
      replies.at(-1)!.finish();
      await settle();
      synthesise(3);
      play(1.2);
      later(1200);
    }
    voice().hearingState.emit({ state: "speech" });
    later(192);
    const at = { interruptedAtS: 1.2, spoken: words.slice(0, heardWords).join(" "), unspoken: words.slice(heardWords).join(" "), wordsHeard: heardWords };
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...at });
    // Rust wants 300 ms of voice before it calls that a barge-in.
    if (voiceMs >= 300) voice().bargeIn.emit(bargeIn(at));
    await settle();
    later(700);
    voice().hearingState.emit({ state: "transcribing" });
    await hear(said, { beganMsAgo: 1170, endedMsAgo: 1020 - voiceMs, durationS: (voiceMs + 350) / 1000 });
    voice().hearingState.emit({ state: "listening" });
    await settle();
    return replies.length > asked;
  };

  it.each([
    ["Stop.", "The next step is to run the tests.", 334],
    ["Stop.", "The next step is to run the tests.", 280],
    ["Wait.", "If you want me to run the tests, say so.", 334],
    ["No.", "There is no need to rebuild it.", 280],
    ["Enough.", "Then you install the package and run it.", 450],
  ])("stops for a quick %s over “%s”", async (said, reply, voiceMs) => {
    expect(await sayOver(reply, 3, said, voiceMs)).toBe(true);
    expect(await feedsBargeIn()).toBe(true);
  });

  it.each([
    ["Rust.", "Should I write it in Python or Rust?", 7],
    ["Spaces.", "Should I use tabs or spaces in the new config file?", 6],
    ["Python.", "Should I write it in Python or Rust?", 7],
    ["Yes.", "Should I update main.ts?", 2],
    ["The build.", "Do you want the build or the tests?", 8],
  ])("takes %s as the answer to “%s”", async (said, reply, heardWords) => {
    expect(await sayOver(reply, heardWords, said, 400)).toBe(true);
  });

  it("does not answer the end of its own question once it is known to hear itself", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    await hear("the build takes");
    talk!.skip();
    await settle();
    await hear("and what about it", { beganMsAgo: 700, endedMsAgo: 400 });
    expect(await sayOver("Should I write it in Python or Rust?", 7, "Python or", 400)).toBe(false);
  });

  it("waits with going on while the user is speaking again", async () => {
    await midReply();
    voice().hearingState.emit({ state: "speech" });
    voice().bargeIn.emit(bargeIn(early));
    voice().hearingState.emit({ state: "transcribing" });
    voice().hearingState.emit({ state: "speech" });
    const before = api().speakStart.mock.calls.length;
    await hear("Mhm.");
    expect(api().speakStart.mock.calls).toHaveLength(before);
    expect(view().activity).toBe("hearing");
    voice().hearingState.emit({ state: "transcribing" });
    await hear("but what about the linter");
    expect(replies).toHaveLength(2);
    expect(cutTurn()).toMatchObject({ text: "The build takes", cut: true });
  });

  it("does not answer its echo after Skip, but does answer what is said then", async () => {
    await midReply();
    voice().hearingState.emit({ state: "speech" });
    talk!.skip();
    await settle();
    later(500);
    await hear("the build takes", { beganMsAgo: 900, endedMsAgo: 480 });
    expect(replies).toHaveLength(1);
    await hear("the build takes", { beganMsAgo: 450, endedMsAgo: 50 });
    expect(replies).toHaveLength(2);
  });

  it("answers what is said into the silence after its last words were echoed", async () => {
    await midReply();
    replies[0].finish();
    await settle();
    const whole = { interruptedAtS: 5, spoken: "The build takes two minutes. Then the tests run.", unspoken: "", wordsHeard: 9 };
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...whole });
    voice().bargeIn.emit(bargeIn(whole));
    await settle();
    later(900);
    await hear("the tests run", { beganMsAgo: 1350, endedMsAgo: 850 });
    expect(replies).toHaveLength(1);
    later(300);
    await hear("The tests.", { beganMsAgo: 1050, endedMsAgo: 500 });
    expect(replies).toHaveLength(2);
  });

  it("counts from when the voice was first heard, and only for the words that followed", async () => {
    await midReply();
    voice().hearingState.emit({ state: "speech" });
    later(2000);
    // A pause for breath, and on.
    voice().hearingState.emit({ state: "checking_turn" });
    voice().hearingState.emit({ state: "speech" });
    later(800);
    voice().hearingState.emit({ state: "transcribing" });
    // Speaking again while the words before are still being written down.
    await hear("The bill", { beganMsAgo: 1200, endedMsAgo: 500 });
    expect(replies).toHaveLength(2);

    replies[1].say("The linter takes ten seconds. ");
    synthesise(3);
    play(1);
    later(2000);
    voice().hearingState.emit({ state: "speech" });
    later(1000);
    voice().hearingState.emit({ state: "transcribing" });
    voice().hearingState.emit({ state: "speech" });
    await hear("The liner", { beganMsAgo: 1100, endedMsAgo: 200 });
    expect(replies).toHaveLength(3);
  });

  it("is not over before the rest is heard when the voice had failed before", async () => {
    await midReply();
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 5, error: "voice failed" });
    play(6);
    await settle();
    voice().bargeIn.emit(bargeIn(early));
    await hear("mhm");
    replies[0].finish();
    await settle();
    expect(filed).toHaveLength(1);
    expect(pushed()).toEqual(["takes two minutes. Then the tests run."]);
  });

  it("allows for the time its sound takes to the ear", async () => {
    await midReply();
    Object.assign(micContext, { outputLatency: 0.3 });
    voice().bargeIn.emit(bargeIn(early));
    await settle();
    later(1000);
    // 500 ms after it was silenced, of which 300 on the way.
    await hear("the build takes", { beganMsAgo: 1400, endedMsAgo: 500 });
    expect(replies).toHaveLength(1);
  });

  it("does not end the voice's turn while it is held", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    await settle();
    const before = api().speakFlush.mock.calls.length;
    replies[0].finish();
    await settle();
    expect(api().speakFlush.mock.calls).toHaveLength(before);
    await hear("mhm");
    expect(api().speakFlush.mock.calls.at(-1)![0]).toEqual({ turnId: turnId() });
  });

  it("does not answer its own last words when they silenced it", async () => {
    await midReply();
    replies[0].finish();
    await settle();
    const whole = { interruptedAtS: 5, spoken: "The build takes two minutes. Then the tests run.", unspoken: "", wordsHeard: 9 };
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...whole });
    voice().bargeIn.emit(bargeIn(whole));
    await hear("the tests run");
    expect(replies).toHaveLength(1);
    expect(filed.at(-1)).toMatchObject({ role: "assistant", text: whole.spoken });
    expect(filed.at(-1)!.cut).toBeUndefined();
    expect(view().activity).toBe("listening");
  });

  it("takes a yes near the end of its question as the answer, but not before another sentence", async () => {
    const ask = async (text: string, spoken: string, unspoken: string) => {
      const at = replies.length;
      await hear(`question ${at}`);
      replies[at].say(text);
      replies[at].finish();
      synthesise(3);
      play(1);
      await settle();
      const heard = { interruptedAtS: 1, spoken, unspoken, wordsHeard: spoken.split(" ").length };
      api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...heard });
      voice().bargeIn.emit(bargeIn(heard));
      await hear("yes");
      return replies.length - at - 1;
    };
    await open();
    expect(await ask("Shall I run the tests? ", "Shall I run", "the tests?")).toBe(1);
    replies.at(-1)!.finish();
    await settle();
    expect(await ask("Shall I run it? Or do you want to wait. ", "Shall I", "run it? Or do you want to wait.")).toBe(0);
  });

  it("goes on once when two things ask for it", async () => {
    await midReply();
    let answerStop = (_cut: LocalVoiceCutpoint) => {};
    api().speakStop.mockReturnValue(new Promise((resolve) => (answerStop = resolve)));
    voice().bargeIn.emit(bargeIn(early));
    const before = api().speakStart.mock.calls.length;
    talk!.setInputMode("push-to-talk");
    voice().hearingState.emit({ state: "listening" });
    answerStop({ turnId: turnId(), interrupted: true, ...cut });
    await settle();
    expect(api().speakStart.mock.calls).toHaveLength(before + 1);
    expect(pushed()).toEqual(["two minutes. Then the tests run."]);
  });

  it("keeps what it had left to say when the voice fails after going on", async () => {
    await midReply();
    api().speakStart.mockResolvedValue({ success: false, error: "voice file is damaged" });
    voice().bargeIn.emit(bargeIn(early));
    await hear("mhm");
    expect(view().error).toBe("voice file is damaged");
    talk!.skip();
    await settle();
    expect(cutTurn()).toMatchObject({ text: "The build takes", unspoken: "two minutes. Then the tests run.", cut: true });
  });

  it("does not answer the echo of a reply that has just ended, but does answer the user", async () => {
    const heardOut = async () => {
      const at = replies.length - 1;
      replies[at].finish();
      await settle();
      voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 5 });
      play(6);
      await settle();
    };
    await midReply();
    await heardOut();
    expect(filed).toHaveLength(2);
    // It began well before the end, so it was picked up while the reply sounded.
    await hear("Then the tests run.");
    expect(replies).toHaveLength(1);
    // The same words, begun after it.
    await hear("The tests.", { beganMsAgo: 400, endedMsAgo: 100 });
    expect(replies).toHaveLength(2);

    replies[1].say("Then the tests run. ");
    synthesise(5);
    await heardOut();
    // Begun over it, but gone on with for long after.
    later(1000);
    await hear("Then the tests run.", { beganMsAgo: 1800, endedMsAgo: 100 });
    expect(replies).toHaveLength(3);
  });

  it("files a held reply as cut when Talk ends", async () => {
    await midReply();
    voice().bargeIn.emit(bargeIn(early));
    talk!.stop();
    await settle();
    expect(cutTurn()).toMatchObject({ text: "The build takes", cut: true });
    expect(replies[0].request.signal.aborted).toBe(true);
  });

  it("takes a short command that ended before it counted as a barge-in", async () => {
    await midReply();
    api().speakStop.mockResolvedValue({ turnId: turnId(), interrupted: true, ...cut });
    await hear("stop");
    expect(replies[0].request.signal.aborted).toBe(true);
    expect(filed.map((turn) => turn.text)).toEqual(["how long is the build", "The build takes", "stop"]);
  });

  it("works out the cut itself when Rust cannot", async () => {
    await midReply();
    voice().ttsDone.emit({ turnId: turnId(), totalDurationS: 5 });
    api().speakStop.mockRejectedValue(new Error("gone"));
    talk!.skip();
    await settle();
    // 2.4 of 5 seconds, over nine words.
    expect(filed.at(-1)).toMatchObject({ text: "The build takes two", unspoken: "minutes. Then the tests run.", wordsHeard: 4 });
  });
});

describe("changing the voice while talking", () => {
  it("switches without a restart", async () => {
    await open();
    await hear("hello there");
    replies[0].say("Hi. ");
    synthesise(1);
    await talk!.setVoice("Sterling");
    expect(api().setVoice).toHaveBeenCalledExactlyOnceWith("Sterling");
    expect(view().activeVoice).toBe("Sterling");
    expect(view().stage).toBe("live");
    expect(view().activity).toBe("speaking");
    expect(api().open).toHaveBeenCalledOnce();
    expect(api().close).not.toHaveBeenCalled();
    // A voice named here would hold for the whole turn and undo the switch.
    expect(api().speakStart.mock.calls[0][0]).not.toHaveProperty("voice");
  });

  it("keeps the voice it had when the new one is missing", async () => {
    await open();
    api().setVoice.mockResolvedValue({ success: false, error: "no such voice" });
    await expect(talk!.setVoice("Trevor")).rejects.toThrow("no such voice");
    expect(view().activeVoice).toBe("Miles");
  });
});

describe("push to talk", () => {
  it("hears only what is said while the key is down, and hands it over on release", async () => {
    await open({ inputMode: "push-to-talk" });
    vi.useFakeTimers();
    onFrame(frameOf(0.1));
    await settle();
    expect(api().feed).not.toHaveBeenCalled();

    talk!.setPushToTalk(true);
    expect(view()).toMatchObject({ pushToTalkHeld: true, activity: "hearing" });
    onFrame(frameOf(0.2));
    talk!.setPushToTalk(false);
    expect(view().pushToTalkHeld).toBe(false);
    // The last syllable is still on its way from the audio thread.
    await vi.advanceTimersByTimeAsync(60);
    onFrame(frameOf(0.3));
    await settle();
    expect(api().commit).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(200);
    expect(api().feed.mock.calls.map(([call]) => call.pushToTalkActive)).toEqual([true, true]);
    expect(api().commit).toHaveBeenCalledOnce();
    expect(api().commit.mock.invocationCallOrder[0]).toBeGreaterThan(api().feed.mock.invocationCallOrder[1]);

    onFrame(frameOf(0.4));
    await settle();
    expect(api().feed).toHaveBeenCalledTimes(2);
  });

  it("interrupts the reply the moment the key goes down", async () => {
    await open({ inputMode: "push-to-talk" });
    await hear("how long is the build");
    replies[0].say("The build takes two minutes. ");
    synthesise(2);
    play(1);
    talk!.setPushToTalk(true);
    expect(replies[0].request.signal.aborted).toBe(true);
    await settle();
    expect(api().speakStop.mock.calls.at(-1)![0]).toMatchObject({ interrupted: true, playedS: expect.closeTo(1, 1) });
  });

  it("joins what was said before a second hold to it, and never answers while the key is down", async () => {
    await open({ inputMode: "push-to-talk" });
    vi.useFakeTimers();
    talk!.setPushToTalk(true);
    talk!.setPushToTalk(false);
    await vi.advanceTimersByTimeAsync(200);
    talk!.setPushToTalk(true);
    await hear("how long is the build");
    voice().hearingState.emit({ state: "listening" });
    await settle();
    expect(replies).toHaveLength(0);
    api().commit.mockResolvedValue({ success: true, pending: true });
    talk!.setPushToTalk(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(replies).toHaveLength(0);
    await hear("on the old laptop");
    expect(replies).toHaveLength(1);
    expect(replies[0].request.turns.at(-1)).toEqual({ role: "user", content: "how long is the build on the old laptop" });
  });

  it.each([
    ["Rust has nothing on its way", false],
    ["what was on its way had no words", true],
  ])("answers the first hold when the second was silent and %s", async (_what, pending) => {
    await open({ inputMode: "push-to-talk" });
    vi.useFakeTimers();
    talk!.setPushToTalk(true);
    await hear("how long is the build");
    api().commit.mockResolvedValue({ success: true, pending });
    talk!.setPushToTalk(false);
    await vi.advanceTimersByTimeAsync(200);
    expect(replies).toHaveLength(pending ? 0 : 1);
    voice().hearingState.emit({ state: "listening" });
    await settle();
    expect(replies).toHaveLength(1);
    expect(replies[0].request.turns.at(-1)).toEqual({ role: "user", content: "how long is the build" });
  });

  it("switches both ways while live, and unmutes on the way in", async () => {
    await open();
    talk!.setMuted(true);
    talk!.setInputMode("push-to-talk");
    expect(view()).toMatchObject({ inputMode: "push-to-talk", muted: false });
    talk!.setInputMode("hands-free");
    onFrame(frameOf(0.1));
    await settle();
    expect(api().feed.mock.calls.at(-1)![0]).toMatchObject({ bargeInEnabled: true });
    talk!.setPushToTalk(true);
    expect(view().pushToTalkHeld).toBe(false);
  });
});
