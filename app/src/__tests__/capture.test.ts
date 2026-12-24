import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const track = { stop: vi.fn(), getSettings: () => ({}), applyConstraints: vi.fn(async () => {}), onended: null as (() => void) | null };
const context = {
  state: "running",
  sampleRate: 48000,
  audioWorklet: { addModule: vi.fn(async () => {}) },
  createMediaStreamSource: () => ({ connect: vi.fn(), disconnect: vi.fn() }),
  resume: vi.fn(async () => {}),
  close: vi.fn(async () => {}),
  onstatechange: null as (() => void) | null,
};

beforeEach(() => {
  context.state = "running";
  const stream = { getTracks: () => [track], getAudioTracks: () => [track] };
  vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: async () => stream } });
  vi.stubGlobal("fetch", async () => new Response(null, { status: 404 }));
  vi.stubGlobal("AudioContext", function () { return context; });
  vi.stubGlobal("AudioWorkletNode", function () { return { port: { postMessage: vi.fn(), close: vi.fn() }, disconnect: vi.fn() }; });
});
afterEach(() => {
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});

async function capture(onLost: () => void) {
  const { startCapture } = await import("../voice/capture");
  return startCapture({ onFrame: vi.fn(), onLevel: vi.fn(), onLost });
}

describe("a microphone that goes away", () => {
  it("says so once the device is gone, and not when Draggy let it go", async () => {
    const lost = vi.fn();
    const open = await capture(lost);
    track.onended!();
    expect(lost).toHaveBeenCalledOnce();
    open.stop();
    track.onended?.();
    expect(lost).toHaveBeenCalledOnce();
  });

  it("starts the audio again after the system stopped it", async () => {
    const open = await capture(vi.fn());
    context.state = "suspended";
    context.onstatechange!();
    expect(context.resume).toHaveBeenCalledOnce();
    open.stop();
    context.onstatechange?.();
    expect(context.resume).toHaveBeenCalledOnce();
  });
});
