import { describe, expect, it } from "vitest";
import { createDraggyApi } from "./draggyApi";
import type { IpcLike } from "./draggyApi";
import { MAX_DOCUMENT_BYTES, MAX_PASTED_VIDEO_BYTES, MAX_SOUND_BYTES } from "../chat/attachments";


type Listener = (event: unknown, value: unknown) => void;

function fakeIpc() {
  const listeners = new Map<string, Listener[]>();
  const sent: unknown[][] = [];
  const ipc: IpcLike = {
    invoke: async () => null,
    send: (channel, ...args) => {
      sent.push([channel, ...args]);
    },
    on: (channel, listener) => {
      listeners.set(channel, [...(listeners.get(channel) ?? []), listener]);
    },
    removeListener: (channel, listener) => {
      listeners.set(channel, (listeners.get(channel) ?? []).filter((one) => one !== listener));
    },
  };
  const emit = (channel: string, value?: unknown) => {
    for (const listener of [...(listeners.get(channel) ?? [])]) listener({}, value);
  };
  return { ipc, sent, emit, count: (channel: string) => (listeners.get(channel) ?? []).length };
}

describe("createDraggyApi", () => {
  it("removes only its own listener and warns once past 20", () => {
    const { ipc, sent, count } = fakeIpc();
    const api = createDraggyApi(ipc);
    const disposers = Array.from({ length: 22 }, () => api.pricing.onUpdated(() => {}));
    expect(count("pricing-updated")).toBe(22);
    expect(sent.filter(([channel]) => channel === "logs:write")).toHaveLength(1);
    disposers[0]();
    disposers[0]();
    expect(count("pricing-updated")).toBe(21);
  });

  it("answers the quit handshake after the handlers settle, even with none", async () => {
    const { ipc, sent, emit } = fakeIpc();
    const api = createDraggyApi(ipc);
    emit("app:flush-saves");
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(sent).toContainEqual(["app:saves-flushed"]);

    let ran = false;
    const off = api.onBeforeQuit(async () => {
      ran = true;
    });
    emit("app:flush-saves");
    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(ran).toBe(true);
    off();
  });

  it("replays a boot model that arrived before anyone subscribed", () => {
    const { ipc, emit } = fakeIpc();
    const api = createDraggyApi(ipc);
    emit("boot-model", "gguf:x");
    const seen: unknown[] = [];
    api.onBootModel((model) => seen.push(model));
    expect(seen).toEqual(["gguf:x"]);
  });

  it("carries the local voice over its own channels, and lets go of each event", () => {
    const { ipc, sent, emit, count } = fakeIpc();
    const invoked: unknown[][] = [];
    const api = createDraggyApi({
      ...ipc,
      invoke: async (...call) => {
        invoked.push(call);
        return null;
      },
    });
    const { voice } = api;
    void voice.status();
    void voice.open();
    void voice.speakStop({ turnId: 3, playedS: 1.5, interrupted: true });
    void voice.setVoice("Miles");
    expect(invoked).toEqual([
      ["voice:status"],
      ["voice:open", {}],
      ["voice:speak-stop", { turnId: 3, playedS: 1.5, interrupted: true }],
      ["voice:set-voice", "Miles"],
    ]);
    voice.playbackProgress({ turnId: 3, playedS: 1, active: true });
    expect(sent).toContainEqual(["voice:playback-progress", { turnId: 3, playedS: 1, active: true }]);

    const events = {
      "voice:download-progress": voice.onDownloadProgress,
      "voice:barge-in": voice.onBargeIn,
      "voice:utterance": voice.onUtterance,
      "voice:hearing-state": voice.onHearingState,
      "voice:tts-frames": voice.onTtsFrames,
      "voice:tts-done": voice.onTtsDone,
      "voice:engine-failed": voice.onEngineFailed,
    };
    for (const [channel, subscribe] of Object.entries(events)) {
      const heard: unknown[] = [];
      const off = (subscribe as (callback: (value: unknown) => void) => () => void)((value) => heard.push(value));
      emit(channel, channel);
      expect(heard).toEqual([channel]);
      off();
      expect(count(channel)).toBe(0);
    }
  });

  it("sends a file small enough that the shell takes the largest one allowed", async () => {
    const { ipc } = fakeIpc();
    const calls: unknown[][] = [];
    const api = createDraggyApi({ ...ipc, invoke: async (...call) => void calls.push(call) });
    const file = Uint8Array.from({ length: 300_000 }, (_, at) => at % 256);
    await api.readDocument("a.pdf", file);
    await api.video.importBytes("a.mp4", file);
    await api.video.importSound("a.m4a", file);

    const [document, video, sound] = [calls[0][2], ...calls.slice(1).map((call) => (call[1] as { bytes: unknown }).bytes)];
    for (const sent of [document, video, sound]) expect(Buffer.from(sent as string, "base64").equals(file)).toBe(true);
    // MAX_BYTES in staging.rs.
    const staged = 64 * 1024 * 1024;
    const textPerByte = JSON.stringify(video).length / file.length;
    expect(Math.max(MAX_DOCUMENT_BYTES, MAX_PASTED_VIDEO_BYTES, MAX_SOUND_BYTES) * textPerByte).toBeLessThan(staged);
  });
});
