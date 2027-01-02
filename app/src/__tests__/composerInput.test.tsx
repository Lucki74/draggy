// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen } from "@testing-library/react";
import { bareCommand } from "../chat/slashCommands";
import { useChatSession } from "../chat/useChatSession";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";
import { translations } from "../translations";
import type { AppSettings, ChatSession } from "../types";

/** The message box keeps what was typed, and says so when something could not be added. */

const speech = vi.hoisted(() => ({ startRecording: vi.fn(), transcribe: vi.fn() }));
vi.mock("../speech", () => ({ ...speech, isSpeechSupported: () => true }));

const nothing = () => {};
let nextId = 0;

function open(t = (key: string) => key) {
  const chat = { id: `chat-${++nextId}`, title: "", messages: [{ id: "m", role: "user", content: "Hi" }], updatedAt: 0 } as unknown as ChatSession;
  const onNewChat = vi.fn();
  const settings = {} as AppSettings;
  const view = renderHook(() =>
    useChatSession({ model: "", chat, surface: "chat", settings, skills: [], onNewChat, onOpenSettings: nothing, onPatchSettings: nothing, t }),
  );
  return { ...view, session: () => view.result.current, onNewChat };
}

beforeEach(() => localStorage.clear());
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  delete (window as { draggy?: unknown }).draggy;
});

describe("a built-in command", () => {
  it.each([
    ["/new sort this table", 4, "sort this table"],
    ["/ne\nsort this table", 3, "sort this table"],
    ["/new", 4, ""],
  ])("typed as %j removes only itself", (typed, caret, left) => {
    const { session, onNewChat } = open();
    act(() => {
      session().setInput(typed);
      session().setCaret(caret);
    });
    act(() => void session().runSlashCommand("new"));
    expect(session().input).toBe(left);
    expect(onNewChat).toHaveBeenCalledOnce();
  });
});

describe("/permissions in Code", () => {
  it.each([false, true])("opens the permission menu, during a reply: %s", (generating) => {
    render(<ComposerPreview generating={generating} slashMatches={[{ id: "permissions", label: "permissionMode" }]} />);
    const picker = () => screen.getByTestId("permission-shield").closest("button")!.getAttribute("aria-expanded");
    expect(picker()).toBe("false");
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    expect(picker()).toBe("true");
  });

  it("is not a command in Chat", () => {
    expect(bareCommand("/permissions", "code")).toBe("permissions");
    expect(bareCommand("/permissions", "chat")).toBeNull();
  });
});

describe("the microphone", () => {
  /** A microphone that opens when the test says so. */
  const slowMicrophone = () => {
    const recorder = { analyser: null, stop: vi.fn(), cancel: vi.fn() };
    let ready = nothing;
    speech.startRecording.mockImplementation(() => new Promise((resolve) => (ready = () => resolve(recorder))));
    return { recorder, ready: () => act(async () => ready()) };
  };

  it("opens once when it is clicked twice", async () => {
    const { ready } = slowMicrophone();
    const { session } = open();
    act(() => void session().handleMicClick());
    expect(session().micState).toBe("starting");
    act(() => void session().handleMicClick());
    await ready();
    expect(session().micState).toBe("recording");
    expect(speech.startRecording).toHaveBeenCalledOnce();
  });

  it("opens once when both clicks come before the button changed", async () => {
    const { ready } = slowMicrophone();
    const { session } = open();
    act(() => {
      void session().handleMicClick();
      void session().handleMicClick();
    });
    await ready();
    expect(session().micState).toBe("recording");
    expect(speech.startRecording).toHaveBeenCalledOnce();
  });

  it("is let go when the message box closed while it was opening", async () => {
    const { ready, recorder } = slowMicrophone();
    const { session, unmount } = open();
    act(() => void session().handleMicClick());
    unmount();
    await ready();
    expect(recorder.cancel).toHaveBeenCalledOnce();
  });

  /** A recording under way, and what the recorder says when the microphone is pulled out. */
  const recording = async () => {
    const recorder = { analyser: null, stop: vi.fn(async () => new Blob()), cancel: vi.fn() };
    speech.startRecording.mockResolvedValue(recorder);
    const { session } = open();
    await act(() => session().handleMicClick());
    return { session, unplug: speech.startRecording.mock.calls[0][0] as () => void };
  };

  it("keeps what was said when it is unplugged, says so, and can be used again", async () => {
    speech.transcribe.mockResolvedValue("Sort by date");
    const { session, unplug } = await recording();
    await act(async () => unplug());
    expect(session().input).toBe("Sort by date");
    expect(session().fileErrors).toEqual(["micLost"]);
    expect(session().micState).toBe("idle");
    await act(() => session().handleMicClick());
    expect(session().micState).toBe("recording");
  });

  it("says that it is gone when it was unplugged before a word was said", async () => {
    speech.transcribe.mockRejectedValue(new Error("Unable to decode audio data"));
    const { session, unplug } = await recording();
    await act(async () => unplug());
    expect(session().fileErrors).toEqual(["micLost"]);
    expect(session().micState).toBe("idle");
  });

  it("puts the words in once when it is clicked just after it was unplugged", async () => {
    speech.transcribe.mockResolvedValue("Sort by date");
    const { session, unplug } = await recording();
    await act(async () => {
      unplug();
      await session().handleMicClick();
    });
    expect(session().input).toBe("Sort by date");
    expect(speech.transcribe).toHaveBeenCalledOnce();
  });
});

describe("adding files", () => {
  const video = { pick: vi.fn(), readPicked: vi.fn(), import: vi.fn(), index: vi.fn(async () => ({ success: false })) };
  beforeEach(() => {
    (window as { draggy?: unknown }).draggy = { video };
  });
  const picks = (files: { path: string; name: string; size: number; data?: string }[]) => {
    video.pick.mockResolvedValue({ success: true, files });
    video.readPicked.mockImplementation(async (path: string) => ({ success: true, data: files.find((file) => file.path === path)?.data }));
  };

  it.each([
    ["fails", () => Promise.reject(new Error("no portal"))],
    ["is refused", async () => ({ success: false, error: "busy" })],
  ])("says so when the picker %s", async (_, answer) => {
    video.pick.mockImplementation(answer);
    const { session } = open();
    await act(() => session().pickFiles());
    expect(session().fileErrors).toEqual(["filePickerFailed"]);
  });

  it("says nothing when the user closes the picker", async () => {
    video.pick.mockResolvedValue({ success: false, cancelled: true, error: "" });
    const { session } = open();
    await act(() => session().pickFiles());
    expect(session().fileErrors).toEqual([]);
  });

  it("keeps the other files when a video cannot be imported", async () => {
    picks([
      { path: "/a.mp4", name: "a.mp4", size: 5 },
      { path: "/b.csv", name: "b.csv", size: 3, data: btoa("1,2") },
    ]);
    video.import.mockRejectedValue(new Error("disk full"));
    const { session } = open();
    await act(() => session().pickFiles());
    expect(session().attachedFiles.map((file) => file.name)).toEqual(["b.csv"]);
    expect(session().refusedFiles).toEqual(["a.mp4 - unsupportedFile"]);
  });

  it("says plainly that a video is damaged, not what ffmpeg printed", async () => {
    picks([{ path: "/a.mp4", name: "a.mp4", size: 5 }]);
    video.import.mockResolvedValue({ success: false, code: "E_FFMPEG_FAILED", error: "ffmpeg exited with Some(1): moov atom not found" });
    const { session } = open();
    await act(() => session().pickFiles());
    expect(session().refusedFiles).toEqual(["a.mp4 - unreadableVideo"]);
  });

  it("takes a file of any name whose contents are text, and offers every file for it", async () => {
    const zip = "PK\x03\x04\x00\x00";
    const big = (start: string) => btoa(start + "\xc3\xa9".repeat(600_000));
    const entry = (name: string, data: string) => ({ path: `/${name}`, name, size: atob(data).length, data });
    picks([
      entry("Dockerfile", btoa("FROM alpine")),
      entry("LICENSE", btoa("MIT")),
      entry("main.tf", btoa("terraform {}")),
      entry("small.zip", btoa(zip)),
      entry("big.zip", big(zip)),
      entry("big.proto", big("x")),
    ]);
    const { session } = open((key) => translations.en[key]);
    await act(() => session().pickFiles());
    expect(video.pick).toHaveBeenLastCalledWith();
    expect(session().attachedFiles.map((file) => [file.name, file.content])).toEqual([
      ["Dockerfile", "FROM alpine"],
      ["LICENSE", "MIT"],
      ["main.tf", "terraform {}"],
    ]);
    expect(session().refusedFiles).toEqual([
      "small.zip - unsupported file type",
      "big.zip - unsupported file type",
      "big.proto is 1.3 MB, but a text file can be at most 1 MB.",
    ]);
  });

  it("names the limit of a picked file that is too large, without reading it, and takes the next one", async () => {
    picks([
      { path: "/scan.pdf", name: "scan.pdf", size: 31_000_000 },
      { path: "/film.mp4", name: "film.mp4", size: 5_000_000_000 },
      { path: "/b.csv", name: "b.csv", size: 3, data: btoa("1,2") },
    ]);
    const { session } = open((key) => translations.en[key]);
    await act(() => session().pickFiles());
    expect(session().refusedFiles).toEqual([
      "scan.pdf is 31 MB, but a document can be at most 25 MB.",
      "film.mp4 is 5 GB, but a video can be at most 4 GB.",
    ]);
    expect(video.import).not.toHaveBeenCalled();
    expect(session().attachedFiles.map((file) => file.name)).toEqual(["b.csv"]);
  });
});

describe("the message box", () => {
  it("sends a message with an unreadable character as it was typed", () => {
    const onSendMessage = vi.fn();
    render(<ComposerPreview onSendMessage={onSendMessage} attachedFiles={[]} />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "Why is this Caf\uFFFD?\u0007" } });
    fireEvent.click(screen.getByRole("button", { name: "Send" }));
    expect(onSendMessage).toHaveBeenCalledWith("Why is this Caf\uFFFD?", [], undefined);
  });

  it("names the highlighted command to a screen reader", () => {
    render(<ComposerPreview slashMatches={[{ id: "new", label: "New" }, { id: "image", label: "Image" }]} />);
    const field = screen.getByRole("textbox");
    const highlighted = screen.getByRole("option", { selected: true });
    expect(field.getAttribute("aria-activedescendant")).toBe(highlighted.id);
    expect(field.getAttribute("aria-controls")).toBe(screen.getByRole("listbox").id);
  });

  it("names the highlighted file to a screen reader, and nothing once the list is closed", async () => {
    render(<ComposerPreview />);
    const field = screen.getByRole<HTMLTextAreaElement>("textbox");
    fireEvent.change(field, { target: { value: "@ment", selectionStart: 5, selectionEnd: 5 } });
    expect(field.getAttribute("aria-activedescendant") ?? "").toBe("");
    const option = await screen.findByRole("option", { selected: true });
    expect(field.getAttribute("aria-activedescendant")).toBe(option.id);
    fireEvent.keyDown(field, { key: "Escape" });
    expect(field.hasAttribute("aria-activedescendant")).toBe(false);
  });
});
