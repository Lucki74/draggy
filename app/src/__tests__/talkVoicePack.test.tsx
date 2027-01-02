// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { translations } from "../translations";
import { defaultSettings } from "../app/settings";
import { clearFakeDraggyApi, installFakeDraggyApi, type FakeApi } from "./helpers/draggyApi";
import type { ConversationConfig, ConversationHooks, ConversationView } from "../voice/conversation";
import type { ModelManager } from "../settings/useModelManager";
import type { AppSettings } from "../types";

/** Talk's first visit: nothing is fetched until the user says so, and the conversation starts by
 * itself once the pack is there. Then the controls only the local voice has. */

const opened: { config: ConversationConfig; hooks: ConversationHooks }[] = [];
const talk = {
  stop: vi.fn(),
  setMuted: vi.fn(),
  skip: vi.fn(),
  setVoice: vi.fn(async () => {}),
  setInputMode: vi.fn(),
  setPushToTalk: vi.fn(),
  level: () => 0,
  view: () => ({}) as ConversationView,
};

vi.mock("../llama", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../llama")>()),
  listInstalledModels: async () => [],
}));
vi.mock("../voice/conversation", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../voice/conversation")>()),
  openConversation: async (config: ConversationConfig, hooks: ConversationHooks) => {
    opened.push({ config, hooks });
    return talk;
  },
}));

const { default: TalkScreen } = await import("../TalkScreen");
const { TalkPage } = await import("../settings/ChatPages");
const { emptyConversationView } = await import("../voice/conversation");
const { noteProcessorSupport } = await import("../voice/nativeVoice");

const t = (key: string) => translations.en[key];
const settings: AppSettings = { ...defaultSettings };
const onLeave = vi.fn();
const onUpdateSettings = vi.fn();
let fake: FakeApi;
const api = () => fake.localVoice.api;

const show = async (patch: Partial<AppSettings> = {}) => {
  const screenOf = (next: AppSettings) => (
    <TalkScreen settings={next} seed={[]} onTurn={() => {}} onLeave={onLeave} onUpdateSettings={onUpdateSettings} />
  );
  const rendered = render(screenOf({ ...settings, ...patch }));
  await act(async () => {});
  return { ...rendered, update: (next: Partial<AppSettings>) => rendered.rerender(screenOf({ ...settings, ...patch, ...next })) };
};

const goLive = (patch: Partial<ConversationView> = {}) =>
  act(() =>
    opened[0].hooks.onView({
      ...emptyConversationView(),
      stage: "live",
      nativeVoice: true,
      activeVoice: "Miles",
      availableVoices: ["Miles", "Easton", "Sterling"],
      inputMode: "hands-free",
      ...patch,
    }),
  );

beforeEach(() => {
  opened.length = 0;
  vi.clearAllMocks();
  fake = installFakeDraggyApi();
});

afterEach(() => {
  cleanup();
  vi.useRealTimers();
  noteProcessorSupport(true);
  clearFakeDraggyApi();
});

describe("the voice pack, on the first visit to Talk", () => {
  it("explains itself and downloads nothing until asked", async () => {
    await show();
    expect(screen.getByRole("heading", { name: t("voicePackTitle") })).toBeTruthy();
    expect(screen.getByText(/590 MB/)).toBeTruthy();
    expect(api().download).not.toHaveBeenCalled();
    expect(opened).toHaveLength(0);
    fireEvent.click(screen.getByText(t("voicePackBack")));
    expect(onLeave).toHaveBeenCalledOnce();
    expect(api().download).not.toHaveBeenCalled();
  });

  it("shows the download as it goes and starts talking the moment it is done", async () => {
    let finish = () => {};
    api().download.mockImplementation(() => new Promise((resolve) => (finish = () => resolve({ success: true }))));
    await show();
    fireEvent.click(screen.getByText(t("voicePackDownload")));
    expect(api().download).toHaveBeenCalledOnce();
    act(() =>
      fake.localVoice.downloadProgress.emit({ file: "stt/cohere-transcribe.gguf", loaded: 236e6, total: 590e6, percent: 40, filesDone: 2, filesTotal: 11 }),
    );
    expect(screen.getByRole("status").textContent).toBe("cohere-transcribe.gguf: 40%");
    expect(screen.getByRole("progressbar").getAttribute("aria-valuenow")).toBe("40");
    expect(opened).toHaveLength(0);

    fake.localVoice.status.installed = true;
    await act(async () => finish());
    expect(opened).toHaveLength(1);
    expect(opened[0].config).toMatchObject({ engine: "neural", neuralVoice: "Miles", inputMode: "hands-free" });
    expect(screen.queryByText(t("voicePackTitle"))).toBeNull();
  });

  it("goes back to the question when the download is cancelled", async () => {
    let settle: (result: { success: boolean; cancelled?: boolean }) => void = () => {};
    api().download.mockImplementation(() => new Promise((resolve) => (settle = resolve)));
    await show();
    fireEvent.click(screen.getByText(t("voicePackDownload")));
    fireEvent.click(screen.getByText(t("cancel")));
    expect(api().cancelDownload).toHaveBeenCalledOnce();
    await act(async () => settle({ success: false, cancelled: true }));
    expect(screen.getByText(t("voicePackDownload"))).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(opened).toHaveLength(0);
  });

  it("says why a download failed and offers it again", async () => {
    api().download.mockResolvedValue({ success: false, error: "The server returned HTTP 503." });
    await show();
    await act(async () => void fireEvent.click(screen.getByText(t("voicePackDownload"))));
    expect(screen.getByRole("alert").textContent).toBe("The server returned HTTP 503.");
    expect(screen.getByText(t("voicePackDownload"))).toBeTruthy();
  });

  it("stops its own download when the user leaves", async () => {
    api().download.mockImplementation(() => new Promise(() => {}));
    const { unmount } = await show();
    fireEvent.click(screen.getByText(t("voicePackDownload")));
    unmount();
    expect(api().cancelDownload).toHaveBeenCalledOnce();
    expect(fake.localVoice.downloadProgress.count).toBe(0);
  });

  it("can be tried again when the pack could not be read", async () => {
    api().status.mockRejectedValueOnce(new Error("disk unavailable"));
    fake.localVoice.status.installed = true;
    await show();
    expect(screen.getByText("disk unavailable")).toBeTruthy();
    expect(opened).toHaveLength(0);
    await act(async () => void fireEvent.click(screen.getByText(t("retry"))));
    expect(opened).toHaveLength(1);
  });

  it("offers no download to a processor that cannot run it, and keeps the voice it had", async () => {
    fake.localVoice.status.supported = false;
    await show();
    expect(screen.queryByText(t("voicePackTitle"))).toBeNull();
    expect(api().download).not.toHaveBeenCalled();
    expect(screen.getByText(t("naturalVoiceAskTitle"))).toBeTruthy();
    await act(async () => void fireEvent.click(screen.getByText(t("download"))));
    expect(opened).toHaveLength(1);
    expect(opened[0].config).toMatchObject({ engine: "neural", neuralVoice: "F1", allowNaturalDownload: true });
  });

  it("notices when a download that Settings started has failed", async () => {
    vi.useFakeTimers();
    fake.localVoice.status.downloading = true;
    await show();
    expect(screen.queryByText(t("voicePackDownload"))).toBeNull();
    fake.localVoice.status.downloading = false;
    await act(async () => void (await vi.advanceTimersByTimeAsync(2100)));
    expect(screen.getByText(t("voicePackDownload"))).toBeTruthy();
    const asked = api().status.mock.calls.length;
    await act(async () => void (await vi.advanceTimersByTimeAsync(10_000)));
    expect(api().status).toHaveBeenCalledTimes(asked);
  });

  it.each([
    ["another language", { language: "fr" }],
    ["the system voice", { voiceEngine: "system" }],
  ] as const)("is not asked about for %s", async (_what, patch) => {
    await show(patch);
    expect(api().status).not.toHaveBeenCalled();
    if ("language" in patch && patch.language === "fr") {
      expect(screen.getByRole("dialog")).toBeTruthy();
      expect(screen.getByText(translations.fr.naturalVoiceAskTitle)).toBeTruthy();
      const cancelBtns = screen.getAllByText(translations.fr.cancel);
      await act(async () => void fireEvent.click(cancelBtns[cancelBtns.length - 1]));
      expect(opened).toHaveLength(1);
      expect(opened[0].config).toMatchObject({ allowNaturalDownload: false });
    } else {
      expect(opened).toHaveLength(1);
    }
  });
});

describe("the local voice's controls", () => {
  beforeEach(() => {
    fake.localVoice.status.installed = true;
  });

  it("switches the voice in place and keeps the choice", async () => {
    const { update } = await show();
    goLive();
    fireEvent.click(screen.getByRole("button", { name: "Voice: Miles" }));
    await act(async () => void fireEvent.click(screen.getByRole("menuitemradio", { name: "Sterling" })));
    expect(talk.setVoice).toHaveBeenCalledExactlyOnceWith("Sterling");
    expect(onUpdateSettings).toHaveBeenCalledExactlyOnceWith({ neuralVoice: "Sterling" });
    update({ neuralVoice: "Sterling" });
    await act(async () => {});
    expect(opened).toHaveLength(1);
    expect(talk.stop).not.toHaveBeenCalled();
    // The pill has the focus back by now, and Escape still ends the conversation.
    fireEvent.keyDown(document.activeElement!, { key: "Escape" });
    expect(onLeave).toHaveBeenCalledOnce();
  });

  it("does not keep a voice that could not be switched to", async () => {
    talk.setVoice.mockRejectedValueOnce(new Error("no such voice"));
    await show();
    goLive();
    fireEvent.click(screen.getByRole("button", { name: "Voice: Miles" }));
    await act(async () => void fireEvent.click(screen.getByRole("menuitemradio", { name: "Easton" })));
    expect(onUpdateSettings).not.toHaveBeenCalled();
    expect(screen.getByText("no such voice")).toBeTruthy();
  });

  it("turns push to talk on, and keeps it", async () => {
    await show();
    goLive();
    fireEvent.click(screen.getByRole("button", { name: t("pushToTalk") }));
    expect(talk.setInputMode).toHaveBeenCalledExactlyOnceWith("push-to-talk");
    expect(onUpdateSettings).toHaveBeenCalledExactlyOnceWith({ voiceInputMode: "push-to-talk" });
  });

  it("talks while Space is held, even with a button focused, and stops when the window loses it", async () => {
    await show();
    goLive({ inputMode: "push-to-talk" });
    expect(screen.getByRole("status").textContent).toBe(t("pushToTalkIdle"));
    const toggle = screen.getByRole("button", { name: t("pushToTalk") });
    toggle.focus();
    expect(fireEvent.keyDown(toggle, { key: " " })).toBe(false);
    fireEvent.keyDown(toggle, { key: " ", repeat: true });
    expect(talk.setPushToTalk.mock.calls).toEqual([[true]]);
    fireEvent.keyUp(toggle, { key: " " });
    expect(talk.setPushToTalk).toHaveBeenLastCalledWith(false);
    expect(talk.setMuted).not.toHaveBeenCalled();
    fireEvent.keyDown(document, { key: " " });
    fireEvent.blur(window);
    expect(talk.setPushToTalk.mock.calls).toEqual([[true], [false], [true], [false]]);
  });

  it("talks while the microphone button is held", async () => {
    await show();
    goLive({ inputMode: "push-to-talk" });
    const button = screen.getByRole("button", { name: new RegExp(t("pushToTalkHold")) });
    fireEvent.pointerDown(button, { button: 0 });
    expect(talk.setPushToTalk).toHaveBeenLastCalledWith(true);
    fireEvent.pointerUp(button);
    expect(talk.setPushToTalk).toHaveBeenLastCalledWith(false);
  });

  it("shows where a reply was cut, and what was left unsaid in the history", async () => {
    await show();
    goLive({
      lastInterrupted: { atS: 2.44, spoken: "The build takes", unspoken: "two minutes." },
      turns: [{ id: 1, role: "assistant", text: "The build takes", cut: true, interruptedAtS: 2.44, unspoken: "two minutes.", wordsHeard: 3 }],
    });
    expect(screen.getByText("Interrupted after 2.4 s")).toBeTruthy();
    expect(screen.queryByText("two minutes.")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("transcript") }));
    expect(screen.getByText("two minutes.")).toBeTruthy();
    goLive({ lastInterrupted: { atS: 0, spoken: "", unspoken: "two minutes." } });
    expect(screen.getByText(t("voiceCutUnheard"))).toBeTruthy();
  });

  it("offers none of them to the other voices", async () => {
    await show({ voiceEngine: "system" });
    goLive({ nativeVoice: undefined, availableVoices: undefined, activeVoice: undefined, inputMode: undefined });
    expect(screen.queryByRole("button", { name: /Voice:/ })).toBeNull();
    expect(screen.queryByRole("button", { name: t("pushToTalk") })).toBeNull();
    fireEvent.keyDown(document, { key: " " });
    expect(talk.setMuted).toHaveBeenCalledOnce();
  });
});

describe("Talk in Settings", () => {
  const manager = { installed: [] } as unknown as ModelManager;
  const onUpdate = vi.fn();
  const page = async (patch: Partial<AppSettings> = {}) => {
    render(<TalkPage settings={{ ...settings, ...patch }} onUpdate={onUpdate} manager={manager} t={t} />);
    await act(async () => {});
  };

  it("offers the seven local voices, the input mode and the pack in English", async () => {
    fake.localVoice.status.installed = true;
    await page();
    expect(screen.getByText("Ready, 7 voices")).toBeTruthy();
    fireEvent.click(screen.getByRole("combobox", { name: t("voiceLabel") }));
    expect(screen.getAllByRole("option").map((option) => option.textContent)).toEqual([
      "Miles", "Easton", "Russell", "Trevor", "Micah", "Preston", "Sterling",
    ]);
    fireEvent.click(screen.getByRole("option", { name: "Micah" }));
    expect(onUpdate).toHaveBeenCalledWith({ neuralVoice: "Micah" });
    fireEvent.click(screen.getByRole("radio", { name: t("pushToTalk") }));
    expect(onUpdate).toHaveBeenCalledWith({ voiceInputMode: "push-to-talk" });
  });

  it("fetches the pack only when asked, and previews only once it is there", async () => {
    await page();
    expect(api().download).not.toHaveBeenCalled();
    expect((screen.getByText(t("voicePreviewPlay")) as HTMLButtonElement).disabled).toBe(true);
    fake.localVoice.status.installed = true;
    await act(async () => void fireEvent.click(screen.getByText(t("download"))));
    expect(api().download).toHaveBeenCalledOnce();
    expect(screen.getByText("Ready, 7 voices")).toBeTruthy();
    expect((screen.getByText(t("voicePreviewPlay")) as HTMLButtonElement).disabled).toBe(false);
  });

  it("says while the preview loads, while it plays, and why it failed", async () => {
    const ended = { current: null as (() => void) | null };
    const node = () => ({ connect: () => {}, disconnect: () => {} });
    const value = () => ({ value: 0 });
    vi.stubGlobal(
      "AudioContext",
      class {
        state = "running";
        destination = {};
        resume = async () => {};
        close = async () => {};
        createBuffer = () => ({ duration: 5, getChannelData: () => new Float32Array(2) });
        createBufferSource = () => ({ ...node(), start: () => {}, set onended(end: () => void) { ended.current = end; } });
        createBiquadFilter = () => ({ ...node(), frequency: value(), Q: value(), gain: value() });
        createDynamicsCompressor = () => ({ ...node(), threshold: value(), ratio: value(), knee: value(), attack: value(), release: value() });
        createGain = () => ({ ...node(), gain: value() });
      },
    );
    fake.localVoice.status.installed = true;
    let answer: (clip: { success: boolean; pcm?: number[]; sampleRate?: number; error?: string }) => void = () => {};
    api().preview.mockImplementation(() => new Promise((resolve) => (answer = resolve)));
    await page();

    fireEvent.click(screen.getByText(t("voicePreviewPlay")));
    expect(screen.getByText(t("voicePreviewLoading"))).toBeTruthy();
    expect(screen.getByText(t("voicePreviewStop"))).toBeTruthy();
    await act(async () => answer({ success: true, pcm: [1, 2], sampleRate: 24000 }));
    expect(screen.queryByText(t("voicePreviewLoading"))).toBeNull();
    expect(screen.getByText(t("voicePreviewPlaying"))).toBeTruthy();
    act(() => ended.current?.());
    expect(screen.queryByText(t("voicePreviewPlaying"))).toBeNull();

    fireEvent.click(screen.getByText(t("voicePreviewPlay")));
    await act(async () => answer({ success: false, error: "" }));
    expect(screen.getByText(t("voicePreviewFailed"))).toBeTruthy();
    expect(screen.getByText(t("voicePreviewPlay"))).toBeTruthy();
    vi.unstubAllGlobals();
  });

  it("leaves the other languages as they were", async () => {
    await page({ language: "fr" });
    expect(api().status).not.toHaveBeenCalled();
    expect(screen.queryByText(t("voicePack"))).toBeNull();
    expect(screen.getByRole("switch", { name: t("voiceSounds") })).toBeTruthy();
    fireEvent.click(screen.getByRole("combobox", { name: t("voiceLabel") }));
    expect(screen.getAllByRole("option")).toHaveLength(10);
  });
});

describe("the consent for a cloud voice", () => {
  it("stays as it was, with a message, when a change could not be saved", async () => {
    let saves = false;
    let consent: Record<string, string[]> = { groq: ["text"] };
    const model = { id: "canopylabs/orpheus-v1-english", voices: ["troy"] };
    Object.assign(window.draggy!, {
      tts: {
        providers: async () => ({ providers: [{ id: "groq", name: "Groq", configured: true, models: [model] }], consent }),
        revokeConsent: async () => {
          if (saves) consent = {};
          return { success: saves };
        },
      },
    });
    render(<TalkPage settings={{ ...settings, voiceEngine: "cloud" }} onUpdate={() => {}} manager={{ installed: [] } as unknown as ModelManager} t={t} />);
    await act(async () => {});
    const revoke = async () => {
      fireEvent.click(screen.getByRole("button", { name: t("cloudConsentRevoke") }));
      await act(async () => {});
    };

    await revoke();
    expect(screen.getByRole("alert").textContent).toBe(t("cloudConsentNotSaved"));
    expect(screen.queryByText(t("cloudConsentAllowed"))).not.toBeNull();

    saves = true;
    await revoke();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("button", { name: t("cloudConsentGrant") })).not.toBeNull();
  });
});
