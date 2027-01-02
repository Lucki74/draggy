// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, renderHook } from "@testing-library/react";
import { forgetDraft, updateDraft } from "../chat/composerDrafts";
import { useUnsentVideos } from "../chat/unsentVideos";
import { soundAttachment } from "../chat/soundRef";
import { formatVideoRef } from "../chat/videoRef";
import type { Attachment, QueuedMessage } from "../types";

/** Storage deletes a video it finds no use for after a day, and only the window knows what waits unsent. */

const HOUR = 60 * 60 * 1000;
const hashOf = (letter: string) => letter.repeat(64);
const video = (letter: string): Attachment => ({
  name: "clip.mp4",
  type: "video/mp4",
  content: formatVideoRef({ kind: "video", hash: hashOf(letter), name: "clip.mp4", meta: null }),
});
const queueOf = (...files: Attachment[]): Record<string, QueuedMessage[]> => ({ c: [{ id: "q", content: "", attachments: files }] });

describe("videos in unsent messages", () => {
  const keep = vi.fn(async (_hashes: string[]) => ({ success: true }));

  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("draggy", { video: { keep } });
  });

  afterEach(() => {
    cleanup();
    forgetDraft("d");
    vi.useRealTimers();
    vi.unstubAllGlobals();
    keep.mockClear();
  });

  it("names a queued video at once and again as long as it waits", () => {
    const { rerender } = renderHook(({ queues }) => useUnsentVideos(queues), { initialProps: { queues: queueOf(video("a"), video("a")) } });
    expect(keep.mock.calls).toEqual([[[hashOf("a")]]]);

    vi.advanceTimersByTime(23 * HOUR);
    expect(keep.mock.calls.length).toBeGreaterThan(20);

    rerender({ queues: {} });
    keep.mockClear();
    vi.advanceTimersByTime(23 * HOUR);
    expect(keep).not.toHaveBeenCalled();
  });

  it("names the video of a draft, also when it was attached later", () => {
    const queues = queueOf({ name: "a.txt", type: "text/plain", content: "text" });
    renderHook(() => useUnsentVideos(queues));
    expect(keep).not.toHaveBeenCalled();

    updateDraft("draft_d", () => ({ files: [video("b")] }));
    vi.advanceTimersByTime(HOUR);
    expect(keep.mock.calls).toEqual([[[hashOf("b")]]]);
  });

  it("names a recording as well", () => {
    renderHook(() => useUnsentVideos(queueOf(soundAttachment("audio/mpeg", { kind: "sound", hash: hashOf("c"), name: "memo.mp3", duration_s: 5 }))));
    expect(keep.mock.calls).toEqual([[[hashOf("c")]]]);
  });
});
