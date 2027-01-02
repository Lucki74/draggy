import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { startRecording } from "../speech";

/** A recorder as browsers have it: it stops by itself once the microphone is gone, and stopping it again does nothing. */
class FakeRecorder {
  static current: FakeRecorder;
  state = "inactive";
  mimeType = "audio/webm";
  onstop: (() => void) | null = null;
  ondataavailable: ((event: { data: Blob }) => void) | null = null;
  constructor() {
    FakeRecorder.current = this;
  }
  start() {
    this.state = "recording";
  }
  stop() {
    if (this.state === "inactive") return;
    this.state = "inactive";
    setTimeout(() => {
      this.ondataavailable?.({ data: new Blob(["words"]) });
      this.onstop?.();
    });
  }
}

const track = { stop: vi.fn() };
const settle = () => new Promise((resolve) => setTimeout(resolve, 5));

beforeEach(() => {
  track.stop.mockClear();
  vi.stubGlobal("MediaRecorder", FakeRecorder);
  vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: async () => ({ getTracks: () => [track] }) } });
});
afterEach(() => vi.unstubAllGlobals());

describe("a recording", () => {
  it("gives back what was said and lets go of the microphone", async () => {
    const onLost = vi.fn();
    const recorder = await startRecording(onLost);
    expect((await recorder.stop()).size).toBe(5);
    expect(track.stop).toHaveBeenCalledOnce();
    expect(onLost).not.toHaveBeenCalled();
  });

  it("says that the microphone was unplugged, and still gives back what was said", async () => {
    const onLost = vi.fn();
    const recorder = await startRecording(onLost);
    FakeRecorder.current.stop();
    await settle();
    expect(onLost).toHaveBeenCalledOnce();
    expect(track.stop).toHaveBeenCalledOnce();
    const audio = await Promise.race([recorder.stop(), settle()]);
    expect((audio as Blob | undefined)?.size).toBe(5);
  });

  it("gives back what was said when the microphone goes at the moment of stopping", async () => {
    const recorder = await startRecording(vi.fn());
    FakeRecorder.current.stop();
    const audio = await Promise.race([recorder.stop(), settle()]);
    expect((audio as Blob | undefined)?.size).toBe(5);
  });

  it("tells nobody when it is given up", async () => {
    const onLost = vi.fn();
    const recorder = await startRecording(onLost);
    recorder.cancel();
    await settle();
    expect(track.stop).toHaveBeenCalledOnce();
    expect(onLost).not.toHaveBeenCalled();
  });
});
