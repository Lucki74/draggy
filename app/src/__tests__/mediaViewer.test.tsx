// @vitest-environment jsdom
import { useContext, type ReactNode } from "react";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MediaProvider } from "../media/MediaProvider";
import type { MediaItem } from "../media/mediaItem";
import { MediaViewerContext } from "../media/openMedia";
import { LEAVE_MS } from "../media/presence";
import { escapeIsFree, registerOverlay, wholeWindow } from "../ui/overlays";
import { OpenOutsideContext } from "../chat/openFileContext";

// One viewer for pictures, video and sound: fitted, zoomed from keys and wheel, stepped through, closed with Escape.

const stage = { width: 800, height: 600, left: 0, top: 0, right: 800, bottom: 600, x: 0, y: 0, toJSON: () => ({}) };
const HASH = "a".repeat(64);
const picture = (name: string): MediaItem => ({ kind: "image", name, source: { from: "inline", dataUrl: `data:image/png;base64,${name}` } });
const CLIP: MediaItem = { kind: "video", name: "clip.mp4", source: { from: "stored", hash: HASH } };
const SONG: MediaItem = { kind: "audio", name: "song.mp3", source: { from: "project", workspaceId: "w", path: "/p/song.mp3", address: "media/song" } };

function Opener({ item, among }: { item: MediaItem; among: MediaItem[] }) {
  const viewer = useContext(MediaViewerContext);
  return (
    <button type="button" onClick={(event) => viewer.open(item, event.currentTarget, among)}>
      {`Open ${item.name}`}
      <img src="data:image/png;base64,thumb" alt="" />
    </button>
  );
}

const page = (children: ReactNode) => render(<MediaProvider workspaceId="w" notify={() => {}}>{children}</MediaProvider>);

function openPicture(among: MediaItem[] = [picture("first")], item = among[0]) {
  page(<Opener item={item} among={among} />);
  const opener = screen.getByRole("button", { name: `Open ${item.name}` });
  opener.focus();
  fireEvent.click(opener);
  const shown = screen.queryByAltText(item.name);
  if (shown) loadAs(shown, 2000, 1000);
  return opener;
}

function loadAs(image: HTMLElement, width: number, height: number) {
  Object.defineProperty(image, "naturalWidth", { value: width, configurable: true });
  Object.defineProperty(image, "naturalHeight", { value: height, configurable: true });
  fireEvent.load(image);
}

const level = () => screen.getByLabelText("Toggle fit and actual size").textContent;
const press = (key: string, more = {}) => fireEvent.keyDown(document.activeElement ?? document.body, { key, ...more });
const title = () => screen.getByRole("dialog").getAttribute("aria-label");

beforeEach(() => void vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue(stage as DOMRect));
afterEach(() => {
  cleanup();
  vi.useRealTimers();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  delete (window as { draggy?: unknown }).draggy;
});

describe("a picture in the viewer", () => {
  it("opens fitted and zooms with the keys, back to fit on 0 and to its own size on 1", () => {
    openPicture();
    expect(level()).toBe("40%");
    press("+");
    expect(level()).toBe("50%");
    press("-");
    press("-");
    expect(level()).toBe("32%");
    press("0");
    expect(level()).toBe("40%");
    press("1");
    expect(level()).toBe("100%");
  });

  it("stays as it is when Ctrl or Cmd is held, which zooms the window", () => {
    openPicture();
    press("+", { ctrlKey: true });
    press("1", { metaKey: true });
    expect(level()).toBe("40%");
  });

  it.each(["n", "k", "Tab"])("gives way to the app's shortcut Ctrl+%s, whose effect it would hide", (key) => {
    // On a real key press the app redraws between two listeners, which takes the ones on the page away for that press.
    const appHears = (event: KeyboardEvent) => event.stopImmediatePropagation();
    window.addEventListener("keydown", appHears);
    openPicture();
    press(key, { ctrlKey: true });
    window.removeEventListener("keydown", appHears);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("zooms with the wheel and goes between fit and its own size on a double click", () => {
    openPicture();
    fireEvent.wheel(screen.getByTestId("media-stage"), { deltaY: -200, clientX: 400, clientY: 300 });
    expect(Number.parseFloat(level() ?? "0")).toBeGreaterThan(40);
    fireEvent.doubleClick(screen.getByAltText("first"));
    expect(level()).toBe("40%");
    fireEvent.doubleClick(screen.getByAltText("first"));
    expect(level()).toBe("100%");
  });

  it("stays open when a drag ends beside it and on a click on it, and closes on a click beside it", () => {
    openPicture();
    const area = screen.getByTestId("media-stage");
    fireEvent.pointerDown(area, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(area, { clientX: 160, clientY: 120 });
    fireEvent.pointerUp(area);
    fireEvent.click(area);
    fireEvent.click(screen.getByAltText("first"));
    expect(screen.queryByRole("dialog")).not.toBeNull();
    fireEvent.pointerDown(area, { button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerUp(area);
    fireEvent.click(area);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("fills the stage when it is an SVG, which has no size of its own to keep to", () => {
    const drawing: MediaItem = { kind: "image", name: "plane.svg", source: { from: "inline", dataUrl: "data:image/svg+xml,<svg/>" } };
    const copies: { onload?: () => void }[] = [];
    vi.stubGlobal("Image", function (this: { onload?: () => void }) {
      copies.push(Object.assign(this, { naturalWidth: 100, naturalHeight: 100 }));
    });
    openPicture([drawing]);
    // WebKit gives the one on the page the size it is drawn at, which must not count.
    loadAs(screen.getByAltText("plane.svg"), 16, 8);
    act(() => copies.at(-1)?.onload?.());
    expect(level()).toBe("600%");
  });
});

describe("stepping through a chat", () => {
  const all = [picture("one"), CLIP, picture("two"), picture("one")];

  it("goes to the next and the previous one, stops at the ends, and counts a repeated picture once", () => {
    openPicture(all, all[0]);
    expect(screen.getByText("1 / 3")).toBeTruthy();
    press("ArrowLeft");
    expect(title()).toBe("one");
    press("ArrowRight");
    expect(title()).toBe("clip.mp4");
    fireEvent.click(screen.getByRole("button", { name: "Next" }));
    expect(title()).toBe("two");
    expect(screen.queryByRole("button", { name: "Next" })).toBeNull();
  });

  it("moves a picture that is zoomed in instead", () => {
    openPicture(all, all[0]);
    press("1");
    press("ArrowRight");
    expect(title()).toBe("one");
    expect(screen.getByAltText("one").style.transform).toContain("translate(-60px)");
  });

  it("follows the direction of the text", () => {
    openPicture(all, all[0]);
    screen.getByRole("dialog").style.direction = "rtl";
    press("ArrowLeft");
    expect(title()).toBe("clip.mp4");
    press("ArrowRight");
    expect(title()).toBe("one");
  });

  it("shows something the chat does not hold on its own", () => {
    openPicture(all, picture("elsewhere"));
    expect(screen.queryByRole("button", { name: "Next" })).toBeNull();
  });
});

describe("video and sound in the viewer", () => {
  function players() {
    const set = (paused: boolean) =>
      function (this: HTMLMediaElement) {
        Object.defineProperty(this, "paused", { value: paused, configurable: true });
        return Promise.resolve();
      };
    return {
      play: vi.spyOn(HTMLMediaElement.prototype, "play").mockImplementation(set(false)),
      pause: vi.spyOn(HTMLMediaElement.prototype, "pause").mockImplementation(set(true) as () => void),
    };
  }

  it("have the player's own controls and play and pause on Space", () => {
    const { play, pause } = players();
    openPicture([SONG]);
    const player = document.querySelector("audio")!;
    expect(player.controls).toBe(true);
    expect(player.getAttribute("src")).toBe("draggy://media/song");
    press(" ");
    expect(play).toHaveBeenCalledTimes(1);
    press(" ");
    expect(pause).toHaveBeenCalledTimes(1);
  });

  // WebKitGTK's player reads no app address, so it gets a copy, put together from the pieces the app serves.
  const servedAs = (size: number, piece: number) => {
    const asked = vi.fn(async (_url: string, init: RequestInit) => {
      const start = Number(/^bytes=(\d+)-$/.exec((init.headers as Record<string, string>).Range)?.[1]);
      const bytes = Uint8Array.from({ length: Math.min(piece, size - start) }, (_, at) => start + at);
      return new Response(bytes, { status: 206, headers: { "content-range": `bytes ${start}-${start + bytes.length - 1}/${size}`, "content-type": "audio/mpeg" } });
    });
    vi.stubGlobal("fetch", asked);
    return asked;
  };
  const COPY = "data:audio/mpeg;base64,AAECAwQFBgcICQ==";

  it("play from a copy where the player cannot read the app's address", async () => {
    const asked = servedAs(10, 4);
    openPicture([SONG]);
    await act(async () => void fireEvent.error(document.querySelector("audio")!));
    await waitFor(() => expect(document.querySelector("audio")?.getAttribute("src")).toBe(COPY));
    expect(asked.mock.calls.map(([url]) => url)).toEqual(Array(3).fill("draggy://media/song"));
  });

  it("show a video's still until it can play", () => {
    openPicture([CLIP]);
    const video = document.querySelector("video")!;
    expect(video.style.visibility).toBe("hidden");
    fireEvent.loadedMetadata(video);
    expect(video.style.visibility).toBe("");
  });

  it("say that they cannot be shown when the copy does not play either", async () => {
    servedAs(10, 10);
    openPicture([SONG]);
    const audio = document.querySelector("audio")!;
    await act(async () => void fireEvent.error(audio));
    await waitFor(() => expect(audio.getAttribute("src")).toBe(COPY));
    fireEvent.error(audio);
    expect(screen.getByRole("note").textContent).toContain("Draggy cannot show this file here.");
  });

  it("are not copied when the player would refuse the copy", async () => {
    const asked = servedAs(48_000_001, 4);
    openPicture([SONG]);
    await act(async () => void fireEvent.error(document.querySelector("audio")!));
    expect(await screen.findByText("Draggy cannot show this file here.")).toBeTruthy();
    expect(asked).toHaveBeenCalledOnce();
  });

  it("play a long video from a copy in memory once its start has loaded, and give the memory back", async () => {
    const { play } = players();
    const made = vi.fn((_copy: Blob) => "blob:copy");
    const freed = vi.fn();
    Object.assign(URL, { createObjectURL: made, revokeObjectURL: freed });
    servedAs(48_000_001, 48_000_001);
    openPicture([CLIP]);
    const video = document.querySelector("video")!;
    expect(video.autoplay).toBe(true);
    await act(async () => void fireEvent.error(video));
    await waitFor(() => expect(video.getAttribute("src")).toBe("blob:copy"));
    expect(made.mock.calls[0][0].size).toBe(48_000_001);
    expect(video.autoplay).toBe(false);
    expect(play).not.toHaveBeenCalled();
    fireEvent.loadedData(video);
    expect(play).toHaveBeenCalledTimes(1);
    cleanup();
    expect(freed).toHaveBeenCalledWith("blob:copy");
    expect(video.hasAttribute("src")).toBe(false);
  });

  it("are no longer read once another is on screen", async () => {
    let answer = () => {};
    const asked = servedAs(10, 4);
    const reply = asked.getMockImplementation()!;
    asked.mockImplementation(async (url, init) => {
      await new Promise<void>((resolve) => void (answer = resolve));
      return reply(url, init);
    });
    openPicture([CLIP, SONG]);
    await act(async () => void fireEvent.error(document.querySelector("video")!));
    expect(asked).toHaveBeenCalledOnce();
    press("ArrowRight");
    await act(async () => answer());
    await act(async () => void (await new Promise((resolve) => setTimeout(resolve, 0))));
    expect(asked).toHaveBeenCalledOnce();
  });

  it("leave Space on a button to the button, and the arrows on the player to the player", () => {
    const { play } = players();
    openPicture([CLIP, SONG]);
    fireEvent.keyDown(screen.getByRole("button", { name: "Close" }), { key: " " });
    fireEvent.keyDown(document.querySelector("video")!, { key: "ArrowRight" });
    expect(play).not.toHaveBeenCalled();
    expect(title()).toBe("clip.mp4");
  });

  it("stop what else is playing", () => {
    const { pause } = players();
    page(
      <>
        <video data-testid="other" />
        <Opener item={SONG} among={[]} />
      </>,
    );
    void screen.getByTestId<HTMLVideoElement>("other").play();
    fireEvent.click(screen.getByRole("button", { name: "Open song.mp3" }));
    expect(pause.mock.contexts).toEqual([screen.getByTestId("other")]);
  });
});

describe("saving a copy", () => {
  const save = vi.fn();
  const press = async (item: MediaItem) => {
    page(<Opener item={item} among={[item]} />);
    fireEvent.click(screen.getByRole("button", { name: `Open ${item.name}` }));
    await act(async () => void fireEvent.click(screen.getByRole("button", { name: "Save" })));
  };
  beforeEach(() => {
    save.mockReset().mockResolvedValue({ success: true, saved: true });
    (window as { draggy?: unknown }).draggy = { media: { save, open: async () => ({ success: false, error: "" }) } };
  });

  it("asks for each kind of file by where it is, under a name with an ending", async () => {
    const drawing = '<svg title="é"/>';
    const cases: [MediaItem["source"], string, string, object][] = [
      [{ from: "stored", hash: HASH }, "clip.mp4", "clip.mp4", { hash: HASH }],
      [{ from: "project", workspaceId: "w", path: "C:\\p\\out\\song.mp3" }, "The song", "song.mp3", { workspaceId: "w", path: "C:\\p\\out\\song.mp3" }],
      [{ from: "created", file: "a cat.png", path: "/created/a cat.png" }, "A cat", "a cat.png", { workspaceId: null, path: "/created/a cat.png" }],
      [{ from: "created", file: "cat.png" }, "A cat", "cat.png", { workspaceId: null, path: "cat.png" }],
      [{ from: "inline", dataUrl: "data:image/jpeg;base64,QUJD" }, "Screenshot", "Screenshot.jpg", { data: "QUJD" }],
      [{ from: "inline", dataUrl: `data:image/svg+xml,${encodeURIComponent(drawing)}` }, "plane.svg", "plane.svg", { data: Buffer.from(drawing).toString("base64") }],
    ];
    for (const [source, name, saved, asked] of cases) {
      await press({ kind: "image", name, source });
      expect(save).toHaveBeenLastCalledWith(saved, asked);
      cleanup();
    }
  });

  it("says why when it did not work, and nothing when it was called off", async () => {
    save.mockResolvedValueOnce({ success: false, error: "The disk is full." });
    await press(picture("first"));
    expect(screen.getByRole("alert").textContent).toBe("The file was not saved: The disk is full.");
    save.mockResolvedValueOnce({ success: true, saved: false });
    await act(async () => void fireEvent.click(screen.getByRole("button", { name: "Save" })));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("is not offered for a web picture, whose bytes the app does not have", () => {
    const web: MediaItem = { kind: "image", name: "web", source: { from: "web", url: "https://a.org/x.png" } };
    page(<Opener item={web} among={[web]} />);
    fireEvent.click(screen.getByRole("button", { name: "Open web" }));
    expect(screen.queryByRole("button", { name: "Save" })).toBeNull();
  });
});

describe("a file that cannot be shown", () => {
  it("says so by its name and offers its own program and its folder", async () => {
    const reveal = vi.fn(async () => ({ success: true }));
    (window as { draggy?: unknown }).draggy = { files: { reveal } };
    const outside = vi.fn();
    render(
      <OpenOutsideContext.Provider value={outside}>
        <MediaProvider workspaceId="w" notify={() => {}}>
          <Opener item={SONG} among={[]} />
        </MediaProvider>
      </OpenOutsideContext.Provider>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Open song.mp3" }));
    fireEvent.error(document.querySelector("audio")!);
    await waitFor(() => expect(document.querySelector("audio")).toBeNull());
    expect(screen.getByRole("note").textContent).toContain("song.mp3");
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(outside).toHaveBeenCalledWith("/p/song.mp3", "w");
    fireEvent.click(screen.getByRole("button", { name: "Show in folder" }));
    expect(reveal).toHaveBeenCalledWith("w", "/p/song.mp3");
  });
});

describe("the viewer and the keyboard", () => {
  it("takes the focus, keeps Tab inside both ways and gives the focus back", () => {
    const opener = openPicture();
    const dialog = screen.getByRole("dialog");
    expect(dialog.contains(document.activeElement)).toBe(true);
    press("Tab", { shiftKey: true });
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Close" }));
    press("Tab");
    expect(document.activeElement).toBe(dialog.querySelector("button"));
    press("Escape");
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(document.activeElement).toBe(opener);
  });

  it("keeps Escape from stopping the agent", () => {
    const seen: boolean[] = [];
    const listen = (event: KeyboardEvent) => seen.push(escapeIsFree(event));
    document.addEventListener("keydown", listen);
    openPicture();
    press("Escape");
    press("Escape");
    document.removeEventListener("keydown", listen);
    // The viewer keeps the first press to itself, so only the one after it closed is heard.
    expect(seen).toEqual([true]);
  });

  it("leaves the keys to a layer above it", () => {
    openPicture();
    const layer = document.createElement("div");
    const close = registerOverlay(wholeWindow, () => layer);
    press("1");
    close();
    expect(level()).toBe("40%");
  });
});

describe("with motion on", () => {
  interface FakeAnimation { playbackRate: number; playState: string; play: () => void; cancel: () => void; currentTime: number }
  const made: FakeAnimation[] = [];

  beforeEach(() => {
    made.length = 0;
    vi.useFakeTimers();
    vi.stubGlobal("matchMedia", () => ({ matches: false }));
    (HTMLElement.prototype as { animate?: unknown }).animate = vi.fn(() => {
      const animation: FakeAnimation = { playbackRate: 1, playState: "running", play: vi.fn(), cancel: vi.fn(), currentTime: 0 };
      made.push(animation);
      return animation;
    });
  });
  afterEach(() => void delete (HTMLElement.prototype as { animate?: unknown }).animate);

  it("grows to the size it will have, not to one from before the stage was measured", () => {
    vi.spyOn(HTMLImageElement.prototype, "naturalWidth", "get").mockReturnValue(2000);
    vi.spyOn(HTMLImageElement.prototype, "naturalHeight", "get").mockReturnValue(1000);
    const animate = vi.mocked(HTMLElement.prototype.animate);
    const widths: string[] = [];
    const make = animate.getMockImplementation()!;
    animate.mockImplementation(function (this: HTMLElement, ...args) {
      widths.push(this.style.width);
      return make.apply(this, args);
    });
    openPicture();
    expect(widths).toEqual(["800px"]);
  });

  it("turns around when Escape comes while it grows, and again on a second press, with keys and focus right each time", () => {
    const opener = openPicture([picture("first"), picture("second")]);
    expect(made).toHaveLength(1);

    press("Escape");
    expect(made).toHaveLength(1);
    expect(made[0].playbackRate).toBeLessThan(0);
    expect(document.activeElement).toBe(opener);
    const dialog = document.querySelector('[role="dialog"]')!;
    expect(dialog.getAttribute("aria-hidden")).toBe("true");
    press("ArrowRight");
    expect(dialog.getAttribute("aria-label")).toBe("first");

    act(() => void vi.advanceTimersByTime(LEAVE_MS / 2));
    fireEvent.click(opener);
    expect(made).toHaveLength(1);
    expect(made[0].playbackRate).toBe(1);
    act(() => void vi.advanceTimersByTime(LEAVE_MS * 2));
    expect(screen.getByRole("dialog").contains(document.activeElement)).toBe(true);

    press("Escape");
    act(() => void vi.advanceTimersByTime(LEAVE_MS));
    expect(document.querySelector('[role="dialog"]')).toBeNull();
    expect(opener.querySelector("img")?.style.opacity).toBe("");
  });

  it("does not grow with reduced motion", () => {
    vi.stubGlobal("matchMedia", () => ({ matches: true }));
    openPicture();
    expect(made).toHaveLength(0);
  });
});
