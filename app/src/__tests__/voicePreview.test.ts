import { afterEach, describe, expect, it, vi } from "vitest";
import { previewLocalVoice, previewVoice } from "../voice/preview";

function setup() {
  const dispose = vi.fn();
  const enqueue = vi.fn();
  const close = vi.fn(() => Promise.resolve());
  let speaking: (value: boolean) => void = () => {};
  const createVoice = vi.fn(async (_context: unknown, options: { onSpeakingChange: (v: boolean) => void }) => {
    speaking = options.onSpeakingChange;
    return { id: "neural", device: "wasm", enqueue, dispose, cancel: vi.fn(), duck: vi.fn() };
  });
  const deps = { createContext: () => ({ close }) as unknown as AudioContext, createVoice: createVoice as never };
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

  it("finishes when the engine cannot start", async () => {
    const done = vi.fn();
    const deps = {
      createContext: () => ({ close: () => Promise.resolve() }) as unknown as AudioContext,
      createVoice: (() => Promise.reject(new Error("no model"))) as never,
    };
    previewVoice({ ...options, onDone: done }, deps);
    await new Promise((r) => setTimeout(r, 0));
    expect(done).toHaveBeenCalledTimes(1);
  });
});

describe("local voice preview", () => {
  afterEach(() => vi.unstubAllGlobals());

  function setupLocal(preview: () => Promise<unknown>) {
    const node = () => ({ connect: vi.fn(), disconnect() {} });
    const value = () => ({ value: 0 });
    const source = { ...node(), buffer: null, onended: null as (() => void) | null, start: vi.fn() };
    const samples = new Float32Array(2);
    const context = {
      destination: {},
      close: vi.fn(() => Promise.resolve()),
      createBuffer: vi.fn(() => ({ getChannelData: () => samples })),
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
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(preview).toHaveBeenCalledWith({ voice: "Miles", text: "Hello." });
    expect(context.createBuffer).toHaveBeenCalledWith(1, 2, 24000);
    expect([...samples]).toEqual([0, 0.5]);
    expect(source.start).toHaveBeenCalledOnce();
    expect(done).not.toHaveBeenCalled();
    source.onended?.();
    expect(context.close).toHaveBeenCalledOnce();
    expect(done).toHaveBeenCalledOnce();
  });

  it("says why nothing was heard", async () => {
    const { source, createContext } = setupLocal(async () => ({ success: false, error: "not installed" }));
    const failed = vi.fn();
    const done = vi.fn();
    previewLocalVoice({ voice: "Miles", rate: 1, text: "Hello.", onDone: done, onError: failed }, createContext);
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(failed).toHaveBeenCalledExactlyOnceWith("not installed");
    expect(done).toHaveBeenCalledOnce();
    expect(source.start).not.toHaveBeenCalled();
  });

  it("stays silent when stopped before the clip arrives", async () => {
    const { source, createContext } = setupLocal(async () => ({ success: true, pcm: [1], sampleRate: 24000 }));
    previewLocalVoice({ voice: "Miles", rate: 1, text: "Hello." }, createContext)();
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(source.start).not.toHaveBeenCalled();
  });
});
