// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { updateDraft } from "../chat/composerDrafts";
import { soundAttachment, soundRefOf } from "../chat/soundRef";
import { useChatSession } from "../chat/useChatSession";
import { UserTurn } from "../chat/UserTurn";
import { speechDownloadBytes, transcribeRecording, type HeardRecording, type RecordingProgress } from "../speech";
import { translations } from "../translations";
import type { AppSettings, Attachment, ChatSession } from "../types";
import { ComposerPreview } from "../ui/gallery/ComposerPreview";

/** An attached recording plays in the message, its words are written down here, and nobody is told the model heard it. */

vi.mock("../speech", async (original) => ({
  ...(await original<typeof import("../speech")>()),
  speechDownloadBytes: vi.fn(async () => 0),
  transcribeRecording: vi.fn(async () => ({ words: "buy milk", seconds: 70 })),
}));

const HASH = "c".repeat(64);
const en = translations.en;
const t = (key: string) => en[key] ?? key;
const memo = (name = "memo.m4a", type = "audio/x-m4a") => new File(["sound"], name, { type });
const words = (files: Attachment[]) => files.map((file) => soundRefOf(file)?.words);

let length: number | null;

beforeEach(() => {
  length = 65;
  vi.stubGlobal(
    "Audio",
    class {
      duration = length ?? 0;
      onloadedmetadata = () => {};
      onerror: (() => void) | null = null;
      set src(_address: string) {
        queueMicrotask(() => (length === null ? this.onerror?.() : this.onloadedmetadata()));
      }
      removeAttribute() {}
    },
  );
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: () => "blob:memo", revokeObjectURL: () => {} }));
  vi.mocked(speechDownloadBytes).mockResolvedValue(0);
  vi.mocked(transcribeRecording).mockResolvedValue({ words: "buy milk", seconds: 70 });
});

const cleaners: (() => void)[] = [];
afterEach(() => {
  act(() => cleaners.splice(0).forEach((clean) => clean()));
  cleanup();
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
  updateDraft("draft_new_chat", () => ({ files: [] }));
  delete (window as { draggy?: unknown }).draggy;
});

function session(video: Record<string, unknown> = {}, chat: Partial<ChatSession> = {}) {
  const importSound = vi.fn(async (name: string) => ({ success: true, hash: HASH, name, size: 5 }));
  (window as { draggy?: unknown }).draggy = { video: { importSound, ...video } };
  const { result } = renderHook(() =>
    useChatSession({
      model: "",
      chat: { id: "c", title: "", messages: [], updatedAt: 0, ...chat } as unknown as ChatSession,
      surface: "chat",
      settings: {} as AppSettings,
      skills: [],
      onNewChat: () => {},
      onOpenSettings: () => {},
      onPatchSettings: () => {},
      t,
    }),
  );
  cleaners.push(() => result.current.clearAttachments());
  return { result, importSound };
}

const show = (files: Attachment[], onSendMessage = vi.fn()) => {
  render(<ComposerPreview attachedFiles={files} onSendMessage={onSendMessage} />);
  return onSendMessage;
};

describe("attaching a recording", () => {
  it("stores it and puts its words beside it", async () => {
    const { result, importSound } = session();
    await act(() => result.current.processFiles([memo()]));

    expect(importSound).toHaveBeenCalledWith("memo.m4a", expect.any(Uint8Array));
    await waitFor(() => expect(words(result.current.attachedFiles)).toEqual(["buy milk"]));
    expect(soundRefOf(result.current.attachedFiles[0])).toMatchObject({ hash: HASH, duration_s: 65 });
    expect(result.current.fileErrors).toEqual([]);

    show(result.current.attachedFiles);
    expect(screen.getByText(en.soundWordsReady)).toBeTruthy();
    expect(screen.getByText("1:05")).toBeTruthy();
  });

  it("takes a recording of an hour, which its player counts a little longer", async () => {
    length = 3600.1;
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    expect(result.current.fileErrors).toEqual([]);
    expect(result.current.attachedFiles).toHaveLength(1);
  });

  it("learns the length from the sound itself where the player does not know it", async () => {
    length = 0;
    const { result } = session();
    await act(() => result.current.processFiles([memo("voice.ogg", "audio/ogg")]));
    await waitFor(() => expect(soundRefOf(result.current.attachedFiles[0])).toMatchObject({ words: "buy milk", duration_s: 70 }));
  });

  it("is not held up for ever by a player that never answers", async () => {
    vi.stubGlobal("Audio", class { removeAttribute() {} });
    vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout"] });
    const { result } = session();
    let reading = Promise.resolve();
    await act(async () => void (reading = result.current.processFiles([memo()])));
    await act(async () => {
      vi.advanceTimersByTime(10_000);
      vi.useRealTimers();
      await reading;
    });
    expect(result.current.attachedFiles).toHaveLength(1);
  });

  it("takes a video file without a picture as the recording it is", async () => {
    const { result, importSound } = session({ importBytes: async () => ({ success: false, code: "E_NO_VIDEO_STREAM", error: "" }) });
    await act(() => result.current.processFiles([memo("Recording.3gp", "video/3gpp")]));

    expect(importSound).toHaveBeenCalledTimes(1);
    expect(result.current.attachedFiles[0].type).toBe("audio/mp4");
    await waitFor(() => expect(words(result.current.attachedFiles)).toEqual(["buy milk"]));
  });

  it.each([
    [null, "unreadableSound"],
    [3661, "soundTooLong"],
  ])("refuses one of %s seconds and says why", async (seconds, reason) => {
    length = seconds;
    const { result, importSound } = session();
    await act(() => result.current.processFiles([memo()]));

    expect(result.current.attachedFiles).toEqual([]);
    expect(result.current.refusedFiles).toEqual([`memo.m4a - ${en[reason]}`]);
    expect(importSound).not.toHaveBeenCalled();
  });

  it("takes a picked one that only looks like a video as well", async () => {
    const { result } = session({
      pick: async () => ({ success: true, files: [{ path: "/home/me/call.3gp", name: "call.3gp", size: 5 }] }),
      import: async () => ({ success: false, code: "E_NO_VIDEO_STREAM", error: "" }),
      importBytes: async () => ({ success: false, code: "E_NO_VIDEO_STREAM", error: "" }),
      readPicked: async () => ({ success: true, data: btoa("sound") }),
    });
    await act(() => result.current.pickFiles());
    await waitFor(() => expect(words(result.current.attachedFiles)).toEqual(["buy milk"]));
  });

  it("keeps recordings out of a temporary chat, which leaves nothing on the disk", async () => {
    const { result, importSound } = session({}, { temporary: true });
    await act(() => result.current.processFiles([memo()]));
    expect(result.current.refusedFiles).toEqual([`memo.m4a - ${en.temporaryNoMedia}`]);
    expect(importSound).not.toHaveBeenCalled();
  });

  it("asks before it downloads speech recognition, and names the size", async () => {
    vi.mocked(speechDownloadBytes).mockResolvedValue(80e6);
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    show(result.current.attachedFiles);

    expect(await screen.findByText(en.soundNeedsModel.replace("{size}", "80 MB"))).toBeTruthy();
    expect(transcribeRecording).not.toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: en.soundDownload }));
    await waitFor(() => expect(words(result.current.attachedFiles)).toEqual(["buy milk"]));
  });

  it("offers another try when the words could not be written down", async () => {
    vi.mocked(transcribeRecording).mockRejectedValueOnce(new Error("no decoder"));
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    show(result.current.attachedFiles);

    expect(await screen.findByText(en.soundFailed)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: en.retry }));
    await waitFor(() => expect(words(result.current.attachedFiles)).toEqual(["buy milk"]));
  });

  it("says when speech recognition itself could not be downloaded", async () => {
    vi.mocked(speechDownloadBytes).mockResolvedValue(80e6);
    vi.mocked(transcribeRecording).mockRejectedValueOnce(new Error("no network"));
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    show(result.current.attachedFiles);
    fireEvent.click(await screen.findByRole("button", { name: en.soundDownload }));
    expect(await screen.findByText(en.soundDownloadFailed)).toBeTruthy();
    expect(screen.getByRole("button", { name: en.retry })).toBeTruthy();
  });

  it("says how far the words are, and sends a waiting message with them", async () => {
    let finish = (_heard: HeardRecording) => {};
    let report = (_progress: RecordingProgress) => {};
    vi.mocked(transcribeRecording).mockImplementation((_recording, onProgress) => {
      report = onProgress;
      return new Promise((resolve) => (finish = resolve));
    });
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    const onSendMessage = vi.fn();
    const ui = () => <ComposerPreview attachedFiles={result.current.attachedFiles} onSendMessage={onSendMessage} />;
    const { rerender } = render(ui());
    act(() => report({ stage: "writing", percent: 40 }));

    expect(screen.getByText(en.soundWriting.replace("{percent}", "40"))).toBeTruthy();
    expect(screen.getByTitle(en.sendsOnceWritten).hasAttribute("disabled")).toBe(false);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "sum this up" } });
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    expect(onSendMessage).not.toHaveBeenCalled();

    await act(async () => {
      finish({ words: "buy milk", seconds: 70 });
      rerender(ui());
    });
    expect(onSendMessage).toHaveBeenCalledTimes(1);
  });

  it("sends the words as well when Enter came while the recording was still being stored", async () => {
    let store = (_reply: unknown) => {};
    const { result } = session({ importSound: () => new Promise((resolve) => (store = resolve)) });
    const onSendMessage = vi.fn();
    const ui = () => <ComposerPreview attachedFiles={result.current.attachedFiles} reading={result.current.reading} onSendMessage={onSendMessage} />;
    let reading = Promise.resolve();
    await act(async () => void (reading = result.current.processFiles([memo()])));
    const { rerender } = render(ui());
    await waitFor(() => expect(screen.getByText(en.fileReading.replace("{name}", "memo.m4a"))).toBeTruthy());
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "sum this up" } });
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    await act(async () => {
      store({ success: true, hash: HASH, name: "memo.m4a", size: 5 });
      await reading;
    });
    rerender(ui());
    await waitFor(() => expect(onSendMessage).toHaveBeenCalledTimes(1));
    expect(words(onSendMessage.mock.calls[0][1])).toEqual(["buy milk"]);
  });

  it("leaves a waiting message in the box when speech recognition has to be downloaded first", async () => {
    let answer = (_bytes: number) => {};
    vi.mocked(speechDownloadBytes).mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    const onSendMessage = show(result.current.attachedFiles);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "sum this up" } });
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    await act(async () => answer(80e6));
    expect(screen.getByRole("button", { name: en.soundDownload })).toBeTruthy();
    expect(onSendMessage).not.toHaveBeenCalled();

    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    expect(onSendMessage).toHaveBeenCalledTimes(1);
  });

  it("lets the message go without the words when they take too long", async () => {
    let signal: AbortSignal | undefined;
    vi.mocked(transcribeRecording).mockImplementationOnce((_recording, _onProgress, stop) => {
      signal = stop;
      return new Promise(() => {});
    });
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    const onSendMessage = show(result.current.attachedFiles);
    fireEvent.click(await screen.findByRole("button", { name: en.stopTask }));
    expect(signal?.aborted).toBe(true);
    expect(screen.getByText(en.soundFailed)).toBeTruthy();
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "keep this" } });
    fireEvent.keyDown(screen.getByRole("textbox"), { key: "Enter" });
    expect(onSendMessage).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole("button", { name: en.retry }));
    await waitFor(() => expect(words(result.current.attachedFiles)).toEqual(["buy milk"]));
  });

  it("stops writing when the recording is removed", async () => {
    let signal: AbortSignal | undefined;
    vi.mocked(transcribeRecording).mockImplementation((_recording, _onProgress, stop) => {
      signal = stop;
      return new Promise(() => {});
    });
    const { result } = session();
    await act(() => result.current.processFiles([memo()]));
    expect(signal?.aborted).toBe(false);
    act(() => result.current.removeFile(0));
    expect(signal?.aborted).toBe(true);
  });
});

describe("a sent recording", () => {
  const turn = (heard: string | undefined) => {
    const sound = soundAttachment("audio/mp4", { kind: "sound", hash: HASH, name: "memo.m4a", duration_s: 65, words: heard });
    return render(
      <UserTurn
        msg={{ id: "u1", role: "user", content: "sum this up", attachments: [sound] }}
        idx={0}
        text="sum this up"
        onSwitchVersion={vi.fn()}
        copiedIndex={null}
        copyToClipboard={vi.fn()}
        totalVersions={1}
        currentVersionIndex={0}
        t={t}
      />,
    ).container;
  };

  const player = (container: HTMLElement) => container.querySelector("audio")!;
  const line = () => screen.getByRole<HTMLInputElement>("slider", { name: "Position in memo.m4a" });

  it("shows its length at once and keeps the words the model got folded away", () => {
    const container = turn("buy milk");
    expect(player(container).getAttribute("src")).toContain(HASH);
    expect(screen.getByText("1:05")).toBeTruthy();
    expect(container.querySelector("details")?.open).toBe(false);
    expect(container.querySelector("summary")?.textContent).toBe(en.soundSentWords);
    expect(screen.getByText("buy milk")).toBeTruthy();
  });

  it("plays, pauses and shows where it is", () => {
    const element = player(turn("buy milk"));
    const play = vi.spyOn(element, "play").mockResolvedValue();
    fireEvent.click(screen.getByRole("button", { name: "Play memo.m4a" }));
    expect(play).toHaveBeenCalledTimes(1);

    fireEvent.play(element);
    element.currentTime = 12.9;
    fireEvent.timeUpdate(element);
    expect(screen.getByRole("button", { name: "Pause memo.m4a" })).toBeTruthy();
    expect(screen.getByText("0:12")).toBeTruthy();
    expect(line().getAttribute("aria-valuetext")).toBe("0:12 of 1:05");
  });

  it("seeks with the mouse and with the keyboard, and never past an end", () => {
    const element = player(turn("buy milk"));
    fireEvent.change(line(), { target: { value: "58" } });
    expect(element.currentTime).toBe(58);
    fireEvent.keyDown(line(), { key: "ArrowRight" });
    expect(element.currentTime).toBe(63);
    fireEvent.keyDown(line(), { key: "ArrowRight" });
    expect(element.currentTime).toBeCloseTo(64.95);
    fireEvent.keyDown(line(), { key: "ArrowLeft" });
    expect(element.currentTime).toBeCloseTo(59.95);
    // A held key can come twice before the line is drawn again.
    act(() => ["ArrowDown", "ArrowDown"].forEach((key) => fireEvent.keyDown(line(), { key })));
    expect(element.currentTime).toBeCloseTo(49.95);
    fireEvent.change(line(), { target: { value: "2" } });
    fireEvent.keyDown(line(), { key: "ArrowLeft" });
    expect(element.currentTime).toBe(0);

    const play = vi.spyOn(element, "play").mockResolvedValue();
    fireEvent.change(line(), { target: { value: "65" } });
    fireEvent.keyDown(line(), { key: " " });
    expect(play).toHaveBeenCalledTimes(1);
    expect(element.currentTime).toBe(0);
  });

  it.each([[""], [undefined]])("says so when the model got no words (%j)", (heard) => {
    expect(turn(heard).textContent).toContain(en.soundSentNone);
  });
});
