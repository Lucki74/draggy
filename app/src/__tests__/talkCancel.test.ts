// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ConversationConfig } from "../voice/conversation";
import type { GateEvents } from "../voice/gate";

/** Cancel while Talk is still preparing: the microphone closes at once and nothing heard is answered. */

let events: GateEvents;
let speechReady: () => void = () => {};
let speechProgress: (progress: { percent: number }) => void = () => {};
let warmed: () => void = () => {};
let detectorGate: Promise<void> = Promise.resolve();
const warmTalkModel = vi.fn();
const stopCapture = vi.fn();
const transcribeSamples = vi.fn();
const generateReply = vi.fn();

vi.mock("../speech", () => ({
  prepareSpeech: (onProgress: (progress: { percent: number }) => void) =>
    new Promise<void>((resolve) => {
      speechProgress = onProgress;
      speechReady = resolve;
    }),
  transcribeSamples: (...args: unknown[]) => transcribeSamples(...args),
}));

vi.mock("../voice/gate", () => ({
  createGate: (captured: GateEvents) => {
    events = captured;
    return { push() {}, snapshot: () => null, state: () => ({ speaking: false }), setEndpointDelay() {}, reset() {} };
  },
}));

vi.mock("../voice/capture", () => ({
  startCapture: async () => ({ stop: stopCapture, setMuted() {}, context: {}, denoising: () => false }),
}));

vi.mock("../voice/vad", () => ({
  createDetector: async () => {
    await detectorGate;
    return { kind: "energy", push() {}, reset() {}, stop() {} };
  },
}));

vi.mock("../voice/talkModel", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../voice/talkModel")>()),
  warmTalkModel: () => {
    warmTalkModel();
    return new Promise<void>((resolve) => {
      warmed = resolve;
    });
  },
}));

vi.mock("../voice/systemVoice", () => ({
  isSystemVoiceSupported: () => true,
  createSystemVoice: () => ({ id: "system", dispose() {} }),
}));

vi.mock("../voice/speaker", () => ({
  createSpeaker: () => ({
    push() {},
    flush() {},
    say() {},
    cancel() {},
    duck() {},
    resume() {},
    suspend() {},
    suspended: () => false,
    dispose() {},
  }),
}));

vi.mock("../voice/reply", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../voice/reply")>()),
  generateReply: (...args: unknown[]) => generateReply(...args),
}));

const { openConversation } = await import("../voice/conversation");

const sample = Float32Array.from({ length: 24000 }, (_, i) => 0.3 * Math.sin((2 * Math.PI * 220 * i) / 16000));

const strings = {
  preparing: "preparing",
  noModel: "no model",
  warmingUp: "warming",
  loadingSpeechModel: "speech",
  loadingNeuralVoice: "voice",
  lookingItUp: "looking",
  noVoiceOutput: "none",
};

function start() {
  const controller = new AbortController();
  const config: ConversationConfig = {
    language: "en",
    preferredModel: "",
    chatModel: "chat-model",
    installed: ["chat-model"],
    engine: "system",
    systemVoice: "",
    neuralVoice: "",
    rate: 1,
    searchEnabled: false,
    sounds: false,
    signal: controller.signal,
  };
  const steps: string[] = [];
  const turns: unknown[] = [];
  const opened = openConversation(config, {
    onView: () => {},
    onStep: (step) => steps.push(step.label),
    onTurn: (turn) => turns.push(turn),
    strings,
  });
  opened.catch(() => undefined);
  return { controller, opened, steps, turns };
}

beforeEach(() => {
  stopCapture.mockReset();
  transcribeSamples.mockReset();
  generateReply.mockReset();
  warmTalkModel.mockReset();
  detectorGate = Promise.resolve();
  generateReply.mockImplementation(async (_request, handlers) => handlers.onSpeech("It is sunny."));
});

describe("cancelling Talk while it prepares", () => {
  it("closes the microphone at once, before the speech model has loaded", async () => {
    const { controller, opened, steps } = start();
    await vi.waitFor(() => expect(steps).toContain("speech"));

    controller.abort();
    expect(stopCapture).toHaveBeenCalled();
    expect(() => speechProgress({ percent: 50 })).not.toThrow();

    speechReady();
    await expect(opened).rejects.toMatchObject({ name: "AbortError" });
  });

  it("does not load the Talk model when cancelled while the detector loads", async () => {
    let detectorReady: () => void = () => {};
    detectorGate = new Promise<void>((resolve) => {
      detectorReady = resolve;
    });
    const { controller, opened } = start();
    await new Promise((resolve) => setTimeout(resolve, 0));

    controller.abort();
    detectorReady();
    await expect(opened).rejects.toMatchObject({ name: "AbortError" });
    expect(warmTalkModel).not.toHaveBeenCalled();
  });

  it("files nothing said while the model was warming up", async () => {
    transcribeSamples.mockResolvedValue("tell me about the weather");
    const { controller, opened, steps, turns } = start();
    await vi.waitFor(() => expect(steps).toContain("speech"));
    speechReady();
    await vi.waitFor(() => expect(steps).toContain("warming"));

    controller.abort();
    events.onSpeechEnd(sample, 1000);
    await new Promise((resolve) => setTimeout(resolve, 20));

    expect(turns).toEqual([]);
    expect(generateReply).not.toHaveBeenCalled();
    warmed();
    await expect(opened).rejects.toMatchObject({ name: "AbortError" });
  });
});

describe("a yes on the older voices", () => {
  it("is an answer when no reply is in progress, and carries one on otherwise", async () => {
    const { opened, steps } = start();
    await vi.waitFor(() => expect(steps).toContain("speech"));
    speechReady();
    await vi.waitFor(() => expect(steps).toContain("warming"));
    warmed();
    await opened;
    transcribeSamples.mockResolvedValue("yes");

    let finish: () => void = () => {};
    generateReply.mockImplementation(() => new Promise<void>((resolve) => (finish = resolve)));
    events.onSpeechEnd(sample, 1000);
    await vi.waitFor(() => expect(generateReply).toHaveBeenCalledOnce());

    // The reply is being written now, so the same word only means "go on".
    events.onSpeechEnd(sample, 1000);
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(generateReply).toHaveBeenCalledOnce();
    finish();
  });
});
