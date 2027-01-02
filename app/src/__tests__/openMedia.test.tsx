// @vitest-environment jsdom
import type { ReactNode } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ReactMarkdown from "react-markdown";
import { INLINE_COMPONENTS, MARKDOWN_COMPONENTS, REHYPE_PLUGINS, REMARK_PLUGINS } from "../chat/markdown";
import { UserTurn } from "../chat/UserTurn";
import { VideoStepFrames } from "../chat/VideoAttachment";
import { formatVideoRef } from "../chat/videoRef";
import { WorkBlock } from "../chat/WorkBlock";
import CreatedFiles from "../CreatedFiles";
import { defaultSettings } from "../app/settings";
import { MediaProvider } from "../media/MediaProvider";
import { chatMedia, type MediaItem } from "../media/mediaItem";
import { ChatMediaContext } from "../media/openMedia";
import { translations } from "../translations";
import type { Attachment, Message, SearchStep } from "../types";

// A picture, a video or a sound opens in the one viewer, wherever it is pressed.

const HASH = "a".repeat(64);
const t = (key: string) => translations.en[key] ?? key;
const VIDEO: Attachment = { name: "clip.mp4", type: "video/mp4", content: formatVideoRef({ kind: "video", hash: HASH, name: "clip.mp4", meta: null }) };
const PHOTO: Attachment = { name: "photo.png", type: "image/png", content: "data:image/png;base64,AA" };

let read = vi.fn();
let notify = vi.fn();
const openFile = vi.fn(async () => ({ success: true }));

/** The files on disk, by the path the page asks for. */
function onDisk(files: Record<string, string>) {
  read.mockImplementation(async (_workspace: string, path: string) =>
    files[path] ? { success: true, path: `/project/${path}`, dataUrl: files[path] } : { success: false, error: `There is no ${path}.` },
  );
}

beforeEach(() => {
  read = vi.fn();
  notify = vi.fn();
  openFile.mockClear();
  onDisk({});
  (window as { draggy?: unknown }).draggy = {
    openFile,
    files: { read },
    listCreatedFiles: async () => ({ success: true, files: [{ name: "made.png", path: "/created/made.png", size: 1, modified: 1, extension: "png" }] }),
    readCreatedFile: async () => ({ success: true, text: "<svg/>", truncated: false, binary: false }),
    video: { poster: async () => ({ success: false }), frames: async () => ({ success: false }) },
  };
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  delete (window as { draggy?: unknown }).draggy;
});

const app = (children: ReactNode, chat: MediaItem[] = []) =>
  render(
    <MediaProvider workspaceId="w1" notify={notify}>
      <ChatMediaContext.Provider value={() => chat}>{children}</ChatMediaContext.Provider>
    </MediaProvider>,
  );
const answer = (text: string, chat?: MediaItem[]) =>
  app(<ReactMarkdown remarkPlugins={REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={MARKDOWN_COMPONENTS}>{text}</ReactMarkdown>, chat);
const dialog = (name: string) => screen.findByRole("dialog", { name });

describe("a link in an answer", () => {
  it("to a picture opens the viewer, and has no address the window could follow", async () => {
    onDisk({ "plane.svg": "data:image/svg+xml,<svg/>" });
    const { container } = answer("[See the plane](plane.svg)");
    expect(container.querySelector("a")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "See the plane" }));
    const viewer = await dialog("plane.svg");
    // Drawn as a picture and never as a document, so nothing in the file can run.
    expect(viewer.querySelector("img[alt='plane.svg']")?.getAttribute("src")).toBe("data:image/svg+xml,<svg/>");
    expect(viewer.querySelector("svg[xmlns], iframe, object, embed")).toBeNull();
    expect(read).toHaveBeenCalledWith("w1", "plane.svg");
  });

  it("to a sound or a video opens the player", async () => {
    onDisk({ "out/my song.mp3": "data:audio/mpeg;base64,AA", "clip.webm": "data:video/webm;base64,AA" });
    answer("[song](./out/my%20song.mp3) and [clip](clip.webm)");
    fireEvent.click(screen.getByRole("button", { name: "song" }));
    expect((await dialog("my song.mp3")).querySelector("audio")).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: "clip" }));
    expect((await dialog("clip.webm")).querySelector("video")).not.toBeNull();
  });

  it("takes the chat's own file first, then the folder's, then a created one", async () => {
    onDisk({ "photo.png": "data:image/png;base64,folder", "made.png": "data:image/png;base64,folder" });
    answer("[a](photo.png) [b](made.png)", chatMedia([{ id: "m", role: "user", content: "", attachments: [PHOTO] } as Message]));
    fireEvent.click(screen.getByRole("button", { name: "a" }));
    expect((await dialog("photo.png")).querySelector("img[alt='photo.png']")?.getAttribute("src")).toBe(PHOTO.content);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: "b" }));
    expect((await dialog("made.png")).querySelector("img[alt='made.png']")?.getAttribute("src")).toBe("data:image/png;base64,folder");
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    onDisk({});
    fireEvent.click(screen.getByRole("button", { name: "b" }));
    expect((await dialog("made.png")).querySelector("img[alt='made.png']")?.getAttribute("src")).toBe("draggy://images/made.png");
  });

  it("to a file that is not there says so by its name", async () => {
    answer("[gone](gone.png)");
    fireEvent.click(screen.getByRole("button", { name: "gone" }));
    await waitFor(() => expect(notify).toHaveBeenCalledWith("gone.png is no longer there."));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("to a file over the size the app reads still offers its own program", async () => {
    read.mockResolvedValue({ success: false, error: "That file is 30 MB, over the 20 MB limit." });
    answer("[long](long.mp4)");
    fireEvent.click(screen.getByRole("button", { name: "long" }));
    await dialog("long.mp4");
    expect(await screen.findByText(t("mediaUnavailable"))).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    expect(openFile).toHaveBeenCalledWith("long.mp4", "w1");
  });

  it("to the web, to a heading or to another kind of file stays a link", () => {
    answer("[a](https://a.org/x.png) [b](#top) [c](notes.txt)");
    expect(screen.getAllByRole("link").map((link) => link.getAttribute("href"))).toEqual(["https://a.org/x.png", "#user-content-top", "notes.txt"].map((href, at) => (at === 1 ? expect.stringContaining("top") : href)));
  });
});

describe("a file an answer places", () => {
  it("is drawn when it is a picture, and is a button with its name when it plays", async () => {
    onDisk({ "chart.png": "data:image/png;base64,AA", "song.mp3": "data:audio/mpeg;base64,AA" });
    answer("![Sales](chart.png)\n\n![](song.mp3)");
    expect((await screen.findByAltText("chart.png")).getAttribute("src")).toBe("data:image/png;base64,AA");
    fireEvent.click(await screen.findByRole("button", { name: "Play song.mp3" }));
    expect((await dialog("song.mp3")).querySelector("audio")).not.toBeNull();
  });

  it("gets a width when it is a drawing, which may name none of its own", async () => {
    onDisk({ "plane.svg": "data:image/svg+xml,<svg/>", "chart.png": "data:image/png;base64,AA" });
    answer("![](plane.svg)\n\n![](chart.png)");
    expect((await screen.findByAltText("plane.svg")).parentElement?.classList).toContain("drawing");
    expect((await screen.findByAltText("chart.png")).parentElement?.classList).not.toContain("drawing");
  });

  it("says so when it is not there", async () => {
    answer("![](gone.png)");
    expect((await screen.findByRole("note")).textContent).toBe("gone.png is no longer there.");
  });

  it("is never looked for on another computer", async () => {
    // Drawn without a click, so asking for the file would already reach the other side.
    for (const path of ["\\\\\\\\host\\\\share\\\\x.png", ".//%2Fhost/x.png", "%5C%5Chost%5Cx.png"]) {
      answer(`![](${path})`);
      await screen.findByRole("note");
      cleanup();
    }
    expect(read).not.toHaveBeenCalled();
  });
});

describe("what a chat shows", () => {
  const turn = (attachments: Attachment[]) => {
    const msg = { id: "m", role: "user", content: "Look", attachments } as Message;
    const props = { msg, idx: 0, text: "Look", onSwitchVersion: () => {}, copiedIndex: null, copyToClipboard: () => {}, totalVersions: 1, currentVersionIndex: 0, t };
    return app(<UserTurn {...props} />, chatMedia([msg]));
  };

  it("opens a sent picture and steps on to the sent video", async () => {
    turn([PHOTO, VIDEO]);
    fireEvent.click(screen.getByRole("button", { name: "Show full size: photo.png" }));
    await dialog("photo.png");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    expect((await dialog("clip.mp4")).querySelector("video")?.getAttribute("src")).toBe(`draggy://video/${HASH}`);
  });

  it("opens a sent video from its poster", async () => {
    turn([VIDEO]);
    fireEvent.click(screen.getByRole("button", { name: "Play clip.mp4" }));
    expect((await dialog("clip.mp4")).querySelector("video")?.autoplay).toBe(true);
  });

  it("opens the video at the moment of a frame a step looked at", async () => {
    app(<VideoStepFrames hash={HASH} times={[72]} />, chatMedia([{ id: "m", role: "user", content: "", attachments: [VIDEO] } as Message]));
    fireEvent.click(screen.getByRole("button", { name: "Play 1m12s" }));
    const video = (await dialog("clip.mp4")).querySelector("video")!;
    fireEvent.loadedMetadata(video);
    expect(video.currentTime).toBe(72);
  });

  it("opens the media file of a step, and leaves any other file to its program", async () => {
    onDisk({ "/project/plane.png": "data:image/png;base64,AA" });
    const step = (filepath: string): SearchStep =>
      ({ id: filepath, type: "create_file", content: "", filename: filepath.split("/").pop(), filepath, fileContent: "x", isComplete: true }) as SearchStep;
    app(<WorkBlock step={step("/project/plane.png")} t={t} />);
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    await dialog("plane.png");
    expect(openFile).not.toHaveBeenCalled();
    cleanup();
    app(<WorkBlock step={step("/project/notes.txt")} t={t} />);
    fireEvent.click(screen.getByRole("button", { name: "Open" }));
    await waitFor(() => expect(openFile).toHaveBeenCalled());
  });

  it("keeps a link inside a line of a step a button too", () => {
    app(<ReactMarkdown components={INLINE_COMPONENTS}>{"Saved [plane](plane.png)"}</ReactMarkdown>);
    expect(screen.getByRole("button", { name: "plane" })).toBeTruthy();
  });
});

describe("the created files", () => {
  it("open a picture large and step through the others, an SVG among them", async () => {
    const file = (name: string) => ({ name, path: `/created/${name}`, size: 1, modified: Date.now(), extension: name.split(".")[1] });
    (window.draggy as unknown as { listCreatedFiles: unknown }).listCreatedFiles = async () => ({ success: true, files: [file("cat.png"), file("notes.txt"), file("plane.svg")] });
    app(<CreatedFiles settings={defaultSettings} />);
    fireEvent.click(await screen.findByText("cat.png"));
    fireEvent.click(await screen.findByRole("button", { name: "Show full size: cat.png" }));
    await dialog("cat.png");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    const viewer = await dialog("plane.svg");
    await waitFor(() => expect(viewer.querySelector("img[alt='plane.svg']")?.getAttribute("src")).toMatch(/^data:image\/svg\+xml/));
  });
});
