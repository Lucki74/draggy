// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { useChatSession } from "../chat/useChatSession";
import { formatVideoRef } from "../chat/videoRef";
import { translations } from "../translations";
import type { AppSettings, Attachment, ChatSession } from "../types";

/** "Add files" takes videos too, and a video gets the image's square tile with a play button. */

const HASH = "a".repeat(64);
const VIDEO: Attachment = {
  name: "clip.mp4",
  type: "video/mp4",
  content: formatVideoRef({ kind: "video", hash: HASH, name: "clip.mp4", meta: null }),
};
const IMAGE = { name: "shot.png", type: "image/png", content: "data:image/png;base64,iVBOR" } as Attachment;
const t = (key: string) => translations.en[key] ?? key;
const SIZE = /^(max-)?[wh]-/;
const sizeOf = (element: Element) => element.className.split(/\s+/).filter((name) => SIZE.test(name)).sort();

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  delete (window as { draggy?: unknown }).draggy;
});

describe("the + menu", () => {
  it("has one Add files item, which opens the picker, and no Add video", () => {
    const pickFiles = vi.fn(async () => {});
    render(<ComposerPreview pickFiles={pickFiles} />);
    fireEvent.click(screen.getByRole("button", { name: "Add context" }));

    expect(screen.getAllByRole("menuitem").filter((item) => /^Add (files|video)/.test(item.textContent ?? ""))).toHaveLength(1);
    expect(screen.queryByRole("menuitem", { name: "Add video" })).toBeNull();
    fireEvent.click(screen.getByRole("menuitem", { name: "Add files" }));
    expect(pickFiles).toHaveBeenCalledTimes(1);
  });
});

describe("picking a video and an image together", () => {
  beforeEach(() => {
    vi.stubGlobal("Image", class { decode = async () => {}; });
    vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:shot", revokeObjectURL: () => {} }));
  });

  it("imports the video by path, reads the image's bytes, and gives each its tile", async () => {
    const pick = vi.fn(async (_extensions: string[]) => ({
      success: true,
      files: [
        { path: "/home/me/clip.mp4", name: "clip.mp4", size: 300 * 1024 * 1024, data: null },
        { path: "/home/me/shot.png", name: "shot.png", size: 4, data: btoa("\x89PNG") },
      ],
    }));
    const importPath = vi.fn(async () => ({ success: true, hash: HASH, name: "clip.mp4", size: 1, meta: null }));
    (window as { draggy?: unknown }).draggy = {
      video: {
        pick,
        import: importPath,
        index: async () => ({ success: false, error: "" }),
        poster: async () => ({ success: false, error: "" }),
        onIndexProgress: () => () => {},
      },
    };
    const { result } = renderHook(() =>
      useChatSession({
        model: "",
        chat: { id: "c", title: "", messages: [], updatedAt: 0 } as unknown as ChatSession,
        surface: "chat",
        settings: {} as AppSettings,
        skills: [],
        onNewChat: () => {},
        onOpenSettings: () => {},
        onPatchSettings: () => {},
        t,
      }),
    );

    await act(() => result.current.pickFiles());

    expect(pick.mock.calls[0][0]).toEqual(expect.arrayContaining(["mp4", "png", "pdf"]));
    // A 300MB video is too large to paste, so only the path import can have taken it.
    expect(importPath).toHaveBeenCalledWith("/home/me/clip.mp4", "clip.mp4");
    const attached = result.current.attachedFiles;
    expect(attached.map((file) => file.type).sort()).toEqual(["image/png", "video/mp4"]);
    expect(attached.find((file) => file.type === "image/png")?.content).toMatch(/^data:image\/png;base64,/);
    expect(result.current.fileErrors).toEqual([]);

    render(<ComposerPreview attachedFiles={attached} />);
    expect(screen.getByRole("img", { name: "shot.png" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "Play clip.mp4" })).toBeTruthy();
  });
});

describe("the video tile", () => {
  const renderTile = () => render(<ComposerPreview attachedFiles={[IMAGE, VIDEO]} />);
  const video = () => screen.getByTestId("video-tile").querySelector("video")!;

  it("plays muted in place with no autoplay, and a second press pauses", () => {
    vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(function (this: HTMLMediaElement) {
      Object.defineProperty(this, "paused", { value: false, configurable: true });
      this.dispatchEvent(new Event("play"));
      return Promise.resolve();
    });
    vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(function (this: HTMLMediaElement) {
      Object.defineProperty(this, "paused", { value: true, configurable: true });
      this.dispatchEvent(new Event("pause"));
    });
    renderTile();
    expect(video().muted).toBe(true);
    expect(video().autoplay).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Play clip.mp4" }));
    expect(HTMLMediaElement.prototype.play).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole("button", { name: "Pause clip.mp4" }));
    expect(HTMLMediaElement.prototype.pause).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("button", { name: "Play clip.mp4" })).toBeTruthy();
  });

  /** The draggy:// host as WebKitGTK's page sees it: ranges of at most `chunk` bytes of a `size`-byte video. */
  const serveStored = (size: number, chunk = size) =>
    vi.stubGlobal(
      "fetch",
      vi.fn(async (_url: string, init: { headers: Record<string, string> }) => {
        const start = Number(/bytes=(\d+)-/.exec(init.headers.Range)![1]);
        const end = Math.min(size, start + chunk) - 1;
        return {
          ok: true,
          headers: new Headers({ "content-range": `bytes ${start}-${end}/${size}`, "content-type": "video/mp4" }),
          arrayBuffer: async () => new ArrayBuffer(end - start + 1),
        };
      }),
    );
  const blobs = () => {
    const made = vi.fn((_blob: Blob) => "blob:copy");
    const revoked = vi.fn();
    Object.assign(URL, { createObjectURL: made, revokeObjectURL: revoked });
    return { made, revoked };
  };
  const nameTile = () => screen.findByRole("img", { name: "Video attached: clip.mp4" });

  it("plays a blob: copy of the stored bytes when the webview cannot open draggy://, and frees it on removal", async () => {
    serveStored(6, 4);
    const { made, revoked } = blobs();
    const { unmount } = renderTile();
    expect(video().getAttribute("src")).toBe(`draggy://video/${HASH}`);
    expect(fetch).not.toHaveBeenCalled();

    fireEvent.error(video());
    await waitFor(() => expect(video().getAttribute("src")).toBe("blob:copy"));
    expect(vi.mocked(fetch).mock.calls.map(([, init]) => (init?.headers as Record<string, string>).Range)).toEqual(["bytes=0-", "bytes=4-"]);
    expect(made.mock.calls[0][0].size).toBe(6);
    expect(screen.getByRole("button", { name: "Play clip.mp4" })).toBeTruthy();

    unmount();
    expect(revoked).toHaveBeenCalledWith("blob:copy");
  });

  it("shows the name and an icon, not a player, when the copy cannot be decoded either", async () => {
    serveStored(6);
    blobs();
    renderTile();
    fireEvent.error(video());
    await waitFor(() => expect(video().getAttribute("src")).toBe("blob:copy"));
    fireEvent.error(video());

    expect((await nameTile()).textContent).toContain("clip.mp4");
    expect(screen.queryByRole("button", { name: "Play clip.mp4" })).toBeNull();
    expect(screen.getByTestId("video-tile").querySelector("video")).toBeNull();
    expect(screen.getAllByRole("button", { name: "Remove" })).toHaveLength(2);
  });

  it("copies nothing over 200MB and shows the name instead", async () => {
    serveStored(200 * 1024 * 1024 + 1, 4 * 1024 * 1024);
    const { made } = blobs();
    renderTile();
    fireEvent.error(video());

    await nameTile();
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(made).not.toHaveBeenCalled();
  });

  it("is the image tile's size while loading, playable and broken", async () => {
    vi.stubGlobal("fetch", vi.fn(async () => Promise.reject(new Error("offline"))));
    renderTile();
    const image = sizeOf(screen.getByRole("img", { name: "shot.png" }));
    expect(image).toContain("w-[100px]");
    expect(sizeOf(screen.getByTestId("video-tile"))).toEqual(image);
    fireEvent.error(video());
    await nameTile();
    expect(sizeOf(screen.getByTestId("video-tile"))).toEqual(image);
  });
});
