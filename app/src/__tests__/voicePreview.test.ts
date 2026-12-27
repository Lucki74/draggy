import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { previewLocalVoice, previewVoice } from "../voice/preview";
import { uiText } from "../i18n";

function setup() {
  const dispose = vi.fn();
  const enqueue = vi.fn();
  const close = vi.fn(() => Promise.resolve());
  let speaking: (value: boolean) => void = () => {};
  const createVoice = vi.fn(async (_context: unknown, options: { onSpeakingChange: (v: boolean) => void }) => {
    speaking = options.onSpeakingChange;
    return { id: "neural", device: "wasm", enqueue, dispose, cancel: vi.fn(), duck: vi.fn() };
  });
  const deps = { createContext: () => ({ close, state: "running" }) as unknown as AudioContext, createVoice: createVoice as never };
  return { dispose, enqueue, close, deps, speaking: (v: boolean) => speaking(v) };
}

const options = { voice: "F1", language: "en", rate: 1, text: "Hello." };

describe("voice preview", () => {
  it("speaks the sample, then releases the engine and audio when it ends", async () => {
    const { deps, enqueue, dispose, close, speaking } = setup();
    const done = vi.fn();
    previewVoice({ ...options, onDone: done }, deps);
    await Promise.resolve();
    await Promise.resolve();
    expect(enqueue).toHaveBeenCalledWith("Hello.", "final");
    speaking(true);
    expect(dispose).not.toHaveBeenCalled();
    speaking(false);
    expect(dispose).toHaveBeenCalledTimes(1);
    expect(close).toHaveBeenCalledTimes(1);
    expect(done).toHaveBeenCalledTimes(1);
  });

  it("stops early without speaking when cancelled before the engine is ready", async () => {
    const { deps, enqueue, dispose } = setup();
    const stop = previewVoice(options, deps);
    stop();
    await Promise.resolve();
    await Promise.resolve();
    expect(enqueue).not.toHaveBeenCalled();
    expect(dispose).toHaveBeenCalledTimes(1);
  });

  it("says why and finishes when the engine cannot start", async () => {
    const done = vi.fn();
    const failed = vi.fn();
    const deps = {
      createContext: () => ({ close: () => Promise.resolve() }) as unknown as AudioContext,
      createVoice: (() => Promise.reject(new Error("no model"))) as never,
    };
    previewVoice({ ...options, onDone: done, onError: failed }, deps);
    await new Promise((r) => setTimeout(r, 0));
    expect(failed).toHaveBeenCalledExactlyOnceWith("no model");
    expect(done).toHaveBeenCalledTimes(1);
  });
});

describe("local voice preview", () => {
  beforeEach(() => vi.useFakeTimers());
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  function setupLocal(preview: () => Promise<unknown>) {
    const node = () => ({ connect: vi.fn(), disconnect() {} });
    const value = () => ({ value: 0 });
    const source = { ...node(), buffer: null, onended: null as (() => void) | null, start: vi.fn() };
    const samples = new Float32Array(2);
    const context = {
      destination: {},
      state: "running",
      resume: vi.fn(async () => {}),
      close: vi.fn(() => Promise.resolve()),
      createBuffer: vi.fn(() => ({ duration: 5, getChannelData: () => samples })),
      createBufferSource: () => source,
      createBiquadFilter: () => ({ ...node(), frequency: value(), Q: value(), gain: value() }),
      createDynamicsCompressor: () => ({ ...node(), threshold: value(), ratio: value(), knee: value(), attack: value(), release: value() }),
      createGain: () => ({ ...node(), gain: value() }),
    };
    vi.stubGlobal("window", { draggy: { voice: { preview } } });
    return { context, source, samples, createContext: () => context as unknown as AudioContext };
  }

  it("plays the clip Rust hands back, then lets go of the audio", async () => {
    const preview = vi.fn(async () => ({ success: true, pcm: [0, 16384], sampleRate: 24000 }));
    const { context, source, samples, createContext } = setupLocal(preview);
    const done = vi.fn();
    previewLocalVoice({ voice: "Miles", rate: 1, text: "Hello.", onDone: done }, createContext);
    await vi.advanceTimersByTimeAsync(0);
    expect(preview).toHaveBeenCalledWith({ voice: "Miles", text: "Hello." });
    expect(context.createBuffer).toHaveBeenCalledWith(1, 2, 24000);
    expect([...samples]).toEqual([0, 0.5]);
    expect(source.start).toHaveBeenCalledOnce();
    expect(done).not.toHaveBeenCalled();
    source.onended?.();
    expect(context.close).toHaveBeenCalledOnce();
    expect(done).toHaveBeenCalledOnce();
  });

  const clip = async () => ({ success: true, pcm: [0, 16384], sampleRate: 24000 });

  /** Runs a preview with every callback watched. */
  function run(createContext: () => AudioContext) {
    const heard = { onPlaying: vi.fn(), onDone: vi.fn(), onError: vi.fn() };
    const stop = previewLocalVoice({ voice: "Miles", rate: 1, text: "Hello.", ...heard }, createContext);
    return { ...heard, stop };
  }

  it("starts an output that begins suspended before it plays anything", async () => {
    const { context, source, createContext } = setupLocal(clip);
    context.state = "suspended";
    context.resume.mockImplementation(async () => {
      await new Promise((resolve) => setTimeout(resolve, 100));
      context.state = "running";
    });
    source.start.mockImplementation(() => expect(context.state).toBe("running"));
    const { onPlaying, onError } = run(createContext);
    await vi.advanceTimersByTimeAsync(50);
    expect(source.start).not.toHaveBeenCalled();
    expect(onPlaying).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(200);
    expect(source.start).toHaveBeenCalledOnce();
    expect(onPlaying).toHaveBeenCalledOnce();
    expect(onError).not.toHaveBeenCalled();
  });

  it.each([
    ["never answers", () => new Promise<void>(() => {})],
    ["is refused", () => Promise.reject(new Error("Failed to start the audio device"))],
  ])("says so when the output stays suspended and resuming it %s", async (_, resume) => {
    const { context, source, createContext } = setupLocal(clip);
    context.state = "suspended";
    context.resume.mockImplementation(resume);
    const { onPlaying, onDone, onError } = run(createContext);
    await vi.advanceTimersByTimeAsync(10_000);
    expect(onError).toHaveBeenCalledExactlyOnceWith(uiText("voicePreviewNoOutput"));
    expect(onDone).toHaveBeenCalledOnce();
    expect(context.close).toHaveBeenCalledOnce();
    expect(source.start).not.toHaveBeenCalled();
    expect(onPlaying).not.toHaveBeenCalled();
  });

  it("says so when the output stops halfway and the end never comes", async () => {
    const { context, source, createContext } = setupLocal(clip);
    const { onDone, onError } = run(createContext);
    await vi.advanceTimersByTimeAsync(5000);
    expect(source.start).toHaveBeenCalledOnce();
    expect(onDone).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(10_000);
    expect(onError).toHaveBeenCalledExactlyOnceWith(uiText("voicePreviewNoOutput"));
    expect(context.close).toHaveBeenCalledOnce();
  });

  it("waits for a clip that takes long, and plays it", async () => {
    const { source, createContext } = setupLocal(async () => {
      await new Promise((resolve) => setTimeout(resolve, 20_000));
      return clip();
    });
    const { onPlaying, onDone, onError } = run(createContext);
    await vi.advanceTimersByTimeAsync(19_000);
    expect(onPlaying).not.toHaveBeenCalled();
    expect(onDone).not.toHaveBeenCalled();
    await vi.advanceTimersByTimeAsync(2000);
    expect(onPlaying).toHaveBeenCalledOnce();
    source.onended?.();
    expect(onDone).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(120_000);
    expect(onError).not.toHaveBeenCalled();
  });

  it("gives up on a clip that never comes, and says so", async () => {
    const { context, createContext } = setupLocal(() => new Promise(() => {}));
    const { onDone, onError } = run(createContext);
    await vi.advanceTimersByTimeAsync(120_000);
    expect(onError).toHaveBeenCalledExactlyOnceWith(uiText("voicePreviewSlow"));
    expect(onDone).toHaveBeenCalledOnce();
    expect(context.close).toHaveBeenCalledOnce();
  });

  it("does not pass off a clip of pure silence as played", async () => {
    const { source, createContext } = setupLocal(async () => ({ success: true, pcm: [0, 0], sampleRate: 24000 }));
    const { onPlaying, onError } = run(createContext);
    await vi.advanceTimersByTimeAsync(0);
    expect(onError).toHaveBeenCalledOnce();
    expect(onPlaying).not.toHaveBeenCalled();
    expect(source.start).not.toHaveBeenCalled();
  });

  it("reports nothing for a preview the person stopped", async () => {
    const { context, createContext } = setupLocal(() => new Promise(() => {}));
    const { stop, onDone, onError } = run(createContext);
    stop();
    await vi.advanceTimersByTimeAsync(120_000);
    expect(onDone).toHaveBeenCalledOnce();
    expect(onError).not.toHaveBeenCalled();
    expect(context.close).toHaveBeenCalledOnce();
  });

  it("says why nothing was heard", async () => {
    const { source, createContext } = setupLocal(async () => ({ success: false, error: "not installed" }));
    const failed = vi.fn();
    const done = vi.fn();
    previewLocalVoice({ voice: "Miles", rate: 1, text: "Hello.", onDone: done, onError: failed }, createContext);
    await vi.advanceTimersByTimeAsync(0);
    expect(failed).toHaveBeenCalledExactlyOnceWith("not installed");
    expect(done).toHaveBeenCalledOnce();
    expect(source.start).not.toHaveBeenCalled();
  });

  it("stays silent when stopped before the clip arrives", async () => {
    const { source, createContext } = setupLocal(async () => ({ success: true, pcm: [1], sampleRate: 24000 }));
    previewLocalVoice({ voice: "Miles", rate: 1, text: "Hello." }, createContext)();
    await vi.advanceTimersByTimeAsync(0);
    expect(source.start).not.toHaveBeenCalled();
  });
});
