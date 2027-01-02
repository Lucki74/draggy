// @vitest-environment jsdom
import type { ReactNode } from "react";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import ReactMarkdown from "react-markdown";
import { INLINE_COMPONENTS, REHYPE_PLUGINS, REPLY_COMPONENTS, REPLY_REMARK_PLUGINS } from "../chat/markdown";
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

/** The app's answer to `media.open`, for a project's folder or, without one, for the created files. */
let find = vi.fn();
let notify = vi.fn();
const openFile = vi.fn(async () => ({ success: true }));
const readText = vi.fn(async () => ({ success: true, text: "", truncated: false, binary: false }));

/** The files on disk, by the path the page asks for and with the address the app gives each. */
function onDisk(project: Record<string, string>, created: Record<string, string> = {}) {
  find.mockImplementation(async (workspace: string | null, path: string) => {
    const address = (workspace === null ? created : project)[path];
    const folder = workspace === null ? "/created" : "/project";
    return address
      ? { success: true, address: `media/${address}`, path: path.startsWith("/") ? path : `${folder}/${path}`, bytes: 1 }
      : { success: false, error: `There is no ${path}.` };
  });
}

beforeEach(() => {
  find = vi.fn();
  notify = vi.fn();
  openFile.mockClear();
  readText.mockClear();
  onDisk({});
  (window as { draggy?: unknown }).draggy = {
    openFile,
    media: { open: find },
    listCreatedFiles: async () => ({ success: true, files: [{ name: "made.png", path: "/created/made.png", size: 1, modified: 1, extension: "png" }] }),
    readCreatedFile: readText,
    video: { poster: async () => ({ success: false }), frames: async () => ({ success: false }) },
  };
});
afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
  delete (window as { draggy?: unknown }).draggy;
});

const app = (children: ReactNode, chat: MediaItem[] = [], workspaceId = "w1") =>
  render(
    <MediaProvider workspaceId={workspaceId} notify={notify}>
      <ChatMediaContext.Provider value={() => chat}>{children}</ChatMediaContext.Provider>
    </MediaProvider>,
  );
const answer = (text: string, chat?: MediaItem[], workspaceId?: string) =>
  app(<ReactMarkdown remarkPlugins={REPLY_REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={REPLY_COMPONENTS}>{text}</ReactMarkdown>, chat, workspaceId);
const dialog = (name: string) => screen.findByRole("dialog", { name });

describe("a link in an answer", () => {
  it("to a picture opens the viewer, and has no address the window could follow", async () => {
    onDisk({ "plane.svg": "plane" });
    const { container } = answer("[See the plane](plane.svg)", [], "chat:c1");
    expect(container.querySelector("a")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "See the plane" }));
    const viewer = await dialog("plane.svg");
    // Drawn as a picture and never as a document, so nothing in the file can run.
    expect(viewer.querySelector("img[alt='plane.svg']")?.getAttribute("src")).toBe("draggy://media/plane");
    expect(viewer.querySelector("svg[xmlns], iframe, object, embed")).toBeNull();
    expect(find).toHaveBeenCalledWith("chat:c1", "plane.svg");
  });

  it("opens from the keyboard as well", async () => {
    onDisk({ "a.png": "a" });
    answer("[one](a.png)", [], "chat:c1");
    const link = screen.getByRole("button", { name: "one" });
    link.focus();
    fireEvent.keyDown(link, { key: "Enter" });
    await dialog("a.png");
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    await waitFor(() => expect(document.activeElement).toBe(link));
    fireEvent.keyDown(link, { key: " " });
    await dialog("a.png");
  });

  it("to an SVG in a project stays a link, which the file pane shows with its source", () => {
    answer("[icon](icons/plane.svg)");
    expect(screen.getByRole("link", { name: "icon" }).getAttribute("href")).toBe("icons/plane.svg");
  });

  it("to a sound or a video opens the player", async () => {
    onDisk({ "out/my song.mp3": "song", "clip.webm": "clip" });
    answer("[song](./out/my%20song.mp3) and [clip](clip.webm)");
    fireEvent.click(screen.getByRole("button", { name: "song" }));
    expect((await dialog("my song.mp3")).querySelector("audio")).not.toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: "clip" }));
    expect((await dialog("clip.webm")).querySelector("video")).not.toBeNull();
  });

  it("takes the chat's own file first, then the folder's, then a created one", async () => {
    const created = { "made.png": "made" };
    onDisk({ "photo.png": "photo", "made.png": "own" }, created);
    answer("[a](photo.png) [b](made.png)", chatMedia([{ id: "m", role: "user", content: "", attachments: [PHOTO] } as Message]));
    fireEvent.click(screen.getByRole("button", { name: "a" }));
    expect((await dialog("photo.png")).querySelector("img[alt='photo.png']")?.getAttribute("src")).toBe(PHOTO.content);
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    fireEvent.click(screen.getByRole("button", { name: "b" }));
    expect((await dialog("made.png")).querySelector("img[alt='made.png']")?.getAttribute("src")).toBe("draggy://media/own");
    fireEvent.click(screen.getByRole("button", { name: "Close" }));
    onDisk({}, created);
    fireEvent.click(screen.getByRole("button", { name: "b" }));
    expect((await dialog("made.png")).querySelector("img[alt='made.png']")?.getAttribute("src")).toBe("draggy://images/made.png");
  });

  it("to a file that is not there says so by its name", async () => {
    answer("[gone](gone.png)");
    fireEvent.click(screen.getByRole("button", { name: "gone" }));
    await waitFor(() => expect(notify).toHaveBeenCalledWith("gone.png is no longer there."));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("to a file outside the folder says that, and does not say it is gone", async () => {
    find.mockResolvedValue({ success: false, error: "That path is outside the folder this conversation can reach." });
    answer("[a](../a.png)");
    fireEvent.click(screen.getByRole("button", { name: "a" }));
    await waitFor(() => expect(notify).toHaveBeenCalledOnce());
    expect(notify).not.toHaveBeenCalledWith(expect.stringContaining("no longer there"));
  });

  it("to the web, to a heading or to another kind of file stays a link", () => {
    answer("[a](https://a.org/x.png) [b](#top) [c](notes.txt)");
    expect(screen.getAllByRole("link").map((link) => link.getAttribute("href"))).toEqual(["https://a.org/x.png", "#user-content-top", "notes.txt"].map((href, at) => (at === 1 ? expect.stringContaining("top") : href)));
  });
});

describe("a file an answer places", () => {
  it("is drawn when it is a picture, plays in place when it is a sound, and opens large when it is a video", async () => {
    onDisk({ "chart.png": "chart", "song.mp3": "song", "clip.mp4": "clip" });
    const { container } = answer("![Sales](chart.png)\n\n![](song.mp3)\n\n![](clip.mp4)");
    expect((await screen.findByAltText("chart.png")).getAttribute("src")).toBe("draggy://media/chart");
    expect(await screen.findByRole("button", { name: "Play song.mp3" })).toBeTruthy();
    expect(container.querySelector("audio")?.getAttribute("src")).toBe("draggy://media/song");
    fireEvent.click(await screen.findByRole("button", { name: "Play clip.mp4" }));
    expect((await dialog("clip.mp4")).querySelector("video")).not.toBeNull();
  });

  it("shows a frame of a video before it is opened, and the name of one without a frame", async () => {
    onDisk({ "trip.mp4": "trip", "broken.mp4": "broken" });
    const poster = vi.fn(async (video: { address?: string }) =>
      video.address === "media/trip" ? { success: true, image: { mime: "image/jpeg", data: "FRAME" } } : { success: false, error: "no frame" },
    );
    window.draggy!.video.poster = poster as never;
    answer("![](trip.mp4)\n\n![](broken.mp4)");
    const trip = await screen.findByRole("button", { name: "Play trip.mp4" });
    await waitFor(() => expect(trip.querySelector("img")?.getAttribute("src")).toBe("data:image/jpeg;base64,FRAME"));
    expect(trip.textContent).toBe("");
    const broken = await screen.findByRole("button", { name: "Play broken.mp4" });
    await waitFor(() => expect(poster).toHaveBeenCalledWith({ address: "media/broken" }));
    expect(broken.textContent).toBe("broken.mp4");
    expect(broken.querySelector("img, video")).toBeNull();
  });

  it("is stepped through with what else the chat shows", async () => {
    onDisk({ "a.png": "a", "b.png": "b", "song.mp3": "song" });
    const sent = chatMedia([{ id: "m", role: "user", content: "", attachments: [PHOTO] } as Message]);
    app(
      <div data-region="transcript">
        <ReactMarkdown remarkPlugins={REPLY_REMARK_PLUGINS} rehypePlugins={REHYPE_PLUGINS} components={REPLY_COMPONENTS}>
          {"![](a.png)\n\n![](b.png)\n\n![](song.mp3)"}
        </ReactMarkdown>
      </div>,
      sent,
    );
    fireEvent.click(await screen.findByRole("button", { name: `${t("imageEnlarge")}: b.png` }));
    expect((await dialog("b.png")).textContent).toContain("3 / 4");
    fireEvent.click(screen.getByRole("button", { name: t("mediaPrevious") }));
    await dialog("a.png");
    fireEvent.click(screen.getByRole("button", { name: t("mediaPrevious") }));
    await dialog("photo.png");
  });

  it.each([
    ['<video controls style="width: 100%"><source src="clip.mp4"></video>', "clip.mp4"],
    ['<div style="text-align: center">\n<video controls src="clip.mp4"></video>\n</div>', "clip.mp4"],
    ['- Here:\n  <div style="margin: 0"><audio controls src="song.mp3"></audio></div>', "song.mp3"],
    ['Listen: <audio controls src="song.mp3"></audio>', "song.mp3"],
    ["![](file:///home/me/clip.mp4)", "/home/me/clip.mp4"],
    ["![](C:\\Users\\me\\song.mp3)", "C:/Users/me/song.mp3"],
  ])("is found however the model writes it: %s", async (text, path) => {
    onDisk({ [path]: "x" });
    answer(text);
    expect(await screen.findByRole("button", { name: `Play ${path.split("/").pop()}` })).toBeTruthy();
  });

  it("is opened in the browser when it plays and lies on the web, and nothing of it is loaded", () => {
    const { container } = answer('![](https://a.org/clip.mp4)\n\n![](https://a.org/song.mp3)\n\n<video src="https://a.org/watch?id=1"></video>');
    expect(screen.getAllByRole("link").map((link) => [link.textContent, link.getAttribute("href")])).toEqual([
      ["Open the video in the browser:a.org", "https://a.org/clip.mp4"],
      ["Open the sound in the browser:a.org", "https://a.org/song.mp3"],
      ["Open the video in the browser:a.org", "https://a.org/watch?id=1"],
    ]);
    expect(container.querySelector("video, audio, img")).toBeNull();
  });

  it("never takes the answer down when its web address is none", () => {
    answer("Before ![](https://%zz/a.png) ![](<https://a b.org/x.mp4>) after");
    expect(screen.getByText(/Before/).textContent).toContain("after");
  });

  it("gets a width when it is a drawing, which may name none of its own", async () => {
    onDisk({ "plane.svg": "plane", "chart.png": "chart" });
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
    expect(find).not.toHaveBeenCalled();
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
    onDisk({ "/project/plane.png": "plane" });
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
  const made = (...names: string[]) => {
    const files = names.map((name) => ({ name, path: `/created/${name}`, size: 1, modified: Date.now(), extension: name.split(".")[1] }));
    (window.draggy as unknown as { listCreatedFiles: unknown }).listCreatedFiles = async () => ({ success: true, files });
    onDisk({}, Object.fromEntries(names.map((name) => [`/created/${name}`, name])));
  };

  it("play a video and a sound, which nobody reads as text", async () => {
    made("clip.mp4", "song.mp3");
    app(<CreatedFiles settings={defaultSettings} />);
    fireEvent.click(await screen.findByText("song.mp3"));
    fireEvent.click(await screen.findByRole("button", { name: "Play song.mp3" }));
    const player = (await dialog("song.mp3")).querySelector("audio");
    await waitFor(() => expect(player?.getAttribute("src")).toBe("draggy://media/song.mp3"));
    fireEvent.keyDown(document.activeElement!, { key: "ArrowLeft" });
    expect((await dialog("clip.mp4")).querySelector("video")).not.toBeNull();
    expect(readText).not.toHaveBeenCalled();
  });

  it("open a picture large and step through the others, an SVG among them", async () => {
    made("cat.png", "notes.txt", "plane.svg");
    app(<CreatedFiles settings={defaultSettings} />);
    fireEvent.click(await screen.findByText("cat.png"));
    fireEvent.click(await screen.findByRole("button", { name: "Show full size: cat.png" }));
    await dialog("cat.png");
    fireEvent.keyDown(document.activeElement!, { key: "ArrowRight" });
    const viewer = await dialog("plane.svg");
    await waitFor(() => expect(viewer.querySelector("img[alt='plane.svg']")?.getAttribute("src")).toBe("draggy://media/plane.svg"));
  });
});
