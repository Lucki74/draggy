import { afterEach, describe, expect, it, vi } from "vitest";
import { speechDevice } from "../voice/voiceParts";

/** Setup waits for this probe before it shows the Local model step, so it must always answer. */

afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

describe("the WebGPU probe", () => {
  it("answers wasm, as the workers do for no answer, when the adapter request never settles", async () => {
    vi.useFakeTimers();
    vi.stubGlobal("navigator", { gpu: { requestAdapter: () => new Promise(() => {}) } });
    let answer: string | null = null;
    void speechDevice().then((device) => (answer = device));
    await vi.advanceTimersByTimeAsync(5000);
    expect(answer).toBe("wasm");
  });

  it("answers webgpu when an adapter comes back", async () => {
    vi.stubGlobal("navigator", { gpu: { requestAdapter: async () => ({}) } });
    expect(await speechDevice()).toBe("webgpu");
  });
});
