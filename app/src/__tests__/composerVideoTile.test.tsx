// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { useChatSession } from "../chat/useChatSession";
import { updateDraft } from "../chat/composerDrafts";
import { formatVideoRef } from "../chat/videoRef";
import { MediaProvider } from "../media/MediaProvider";
import { translations } from "../translations";
import type { AppSettings, Attachment, ChatSession } from "../types";

/** "Add files" takes videos too, and a video gets the image's square tile. Both open large. */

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

const session = () =>
  renderHook(() =>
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
  ).result;

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  act(() => updateDraft("draft_new_chat", () => ({ files: [] })));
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
    const pick = vi.fn(async () => ({
      success: true,
      files: [
        { path: "/home/me/clip.mp4", name: "clip.mp4", size: 300 * 1024 * 1024 },
        { path: "/home/me/shot.png", name: "shot.png", size: 4 },
      ],
    }));
    const importPath = vi.fn(async () => ({ success: true, hash: HASH, name: "clip.mp4", size: 1, meta: null }));
    (window as { draggy?: unknown }).draggy = {
      video: {
        pick,
        readPicked: async () => ({ success: true, data: btoa("\x89PNG") }),
        import: importPath,
        index: async () => ({ success: false, error: "" }),
        poster: async () => ({ success: false, error: "" }),
        onIndexProgress: () => () => {},
      },
    };
    const result = session();
    await act(() => result.current.pickFiles());

    expect(pick).toHaveBeenCalledWith();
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

describe("a file that takes a while to read", () => {
  it("shows its name at once, and holds the message back until it is there", async () => {
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    let finish = (_reply: unknown) => {};
    (window as { draggy?: unknown }).draggy = {
      video: {
        pick: async () => ({ success: true, files: [{ path: "/home/me/clip.mp4", name: "clip.mp4", size: 9 }] }),
        import: () => new Promise((resolve) => (finish = resolve)),
        index: async () => ({ success: false, error: "" }),
        poster: async () => ({ success: false, error: "" }),
        onIndexProgress: () => () => {},
      },
    };
    const onSendMessage = vi.fn();
    const box = session();
    const ui = () => <ComposerPreview attachedFiles={box.current.attachedFiles} readingFiles={box.current.readingFiles} onSendMessage={onSendMessage} />;
    let picking = Promise.resolve();
    await act(async () => void (picking = box.current.pickFiles()));
    act(() => vi.advanceTimersByTime(200));
    const { rerender } = render(ui());
    expect(screen.getByText("Reading clip.mp4")).toBeTruthy();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "what is this" } });
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    expect(onSendMessage).not.toHaveBeenCalled();

    await act(async () => {
      finish({ success: true, hash: HASH, name: "clip.mp4", size: 1, meta: null });
      await picking;
    });
    rerender(ui());
    expect(screen.queryByText("Reading clip.mp4")).toBeNull();
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    expect(onSendMessage).toHaveBeenCalledTimes(1);
  });

  it("leaves what was said about another file meanwhile on screen", async () => {
    let finish = (_reply: unknown) => {};
    (window as { draggy?: unknown }).draggy = {
      video: {
        pick: async () => ({ success: true, files: [{ path: "/home/me/clip.mp4", name: "clip.mp4", size: 9 }] }),
        import: () => new Promise((resolve) => (finish = resolve)),
      },
    };
    const box = session();
    let picking = Promise.resolve();
    await act(async () => void (picking = box.current.pickFiles()));
    await act(() => box.current.processFiles([new File([new Uint8Array(64)], "odd.bin")]));
    expect(box.current.fileErrors.join()).toContain("odd.bin");
    await act(async () => {
      finish({ success: false, error: "broken" });
      await picking;
    });
    expect(box.current.fileErrors.join()).toMatch(/odd\.bin.*clip\.mp4/);
  });
});

describe("what waits in the message box", () => {
  const waiting = () =>
    render(
      <MediaProvider workspaceId="w" notify={() => {}}>
        <ComposerPreview attachedFiles={[IMAGE, VIDEO]} />
      </MediaProvider>,
    );

  it("opens large in the viewer, which steps through the files of this message", () => {
    waiting();
    fireEvent.click(screen.getByRole("button", { name: "Show full size: shot.png" }));
    expect(screen.getByRole("dialog", { name: "shot.png" })).toBeTruthy();
    fireEvent.keyDown(document.activeElement ?? document.body, { key: "ArrowRight" });
    expect(screen.getByRole("dialog", { name: "clip.mp4" }).querySelector("video")?.getAttribute("src")).toBe(`draggy://video/${HASH}`);
  });

  it("opens the video from its poster", () => {
    waiting();
    fireEvent.click(screen.getByRole("button", { name: "Play clip.mp4" }));
    expect(screen.getByRole("dialog", { name: "clip.mp4" })).toBeTruthy();
  });

  it("has tiles of one size", () => {
    waiting();
    const image = sizeOf(screen.getByRole("img", { name: "shot.png" }));
    expect(image).toContain("w-[100px]");
    expect(sizeOf(screen.getByTestId("video-tile"))).toEqual(image);
  });
});
