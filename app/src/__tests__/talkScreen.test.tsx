// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { translations } from "../translations";
import { hearthHeat, isMicBlocked } from "../voice/talkHeat";
import { emptyConversationView, type ConversationConfig, type ConversationHooks } from "../voice/conversation";
import { engineFailure } from "../ai/engineErrors";
import type { MainColumnProps } from "../app/MainColumn";
import type { AppSettings } from "../types";

/** Talk opens on arrival, carries the chat into the conversation, files turns back into it, and
 * says plainly when the microphone is blocked. */

const opened: { config: ConversationConfig; hooks: ConversationHooks }[] = [];
let openResult: () => Promise<unknown> = () => new Promise(() => {});

vi.mock("../llama", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../llama")>()),
  listInstalledModels: async () => [],
}));

vi.mock("../voice/conversation", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../voice/conversation")>()),
  openConversation: (config: ConversationConfig, hooks: ConversationHooks) => {
    opened.push({ config, hooks });
    return openResult();
  },
}));

const { default: TalkScreen } = await import("../TalkScreen");
const { MainColumn } = await import("../app/MainColumn");

const t = (key: string) => translations.en[key] || key;
const settings = { language: "en", voiceEngine: "system", webMode: "off" } as unknown as AppSettings;

beforeEach(() => {
  opened.length = 0;
  openResult = () => new Promise(() => {});
});

afterEach(() => {
  cleanup();
  vi.restoreAllMocks();
});

describe("TalkScreen", () => {
  it("starts on arrival with the chat so far", async () => {
    const seed = [{ role: "user" as const, text: "Hello" }];
    render(<TalkScreen settings={settings} seed={seed} onTurn={() => {}} onLeave={() => {}} />);
    await act(async () => {});
    expect(opened).toHaveLength(1);
    expect(opened[0].config.history).toEqual(seed);
  });

  it("hands finished turns to the chat", async () => {
    const onTurn = vi.fn();
    render(<TalkScreen settings={settings} seed={[]} onTurn={onTurn} onLeave={() => {}} />);
    await act(async () => {});
    opened[0].hooks.onTurn?.({ id: 1, role: "assistant", text: "Hi" });
    expect(onTurn).toHaveBeenCalledWith({ id: 1, role: "assistant", text: "Hi" });
  });

  it.each([
    ["Windows", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36", "micBlockedWindows", /Settings > Privacy & security/],
    ["macOS", "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15", "micBlockedMac", /System Settings > Privacy & Security/],
    ["Linux", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15", "micBlockedLinux", /sound settings/],
  ])("names a blocked microphone and where %s allows it", async (_system, agent, key, place) => {
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue(agent);
    openResult = () => Promise.reject(new DOMException("Permission denied", "NotAllowedError"));
    render(<TalkScreen settings={settings} seed={[]} onTurn={() => {}} onLeave={() => {}} />);
    await act(async () => {});
    expect(screen.getByRole("status").textContent).toBe(t("micBlocked"));
    expect(screen.getByText(place).textContent).toBe(t(key));
    expect(screen.getByText(t("retry"))).toBeTruthy();
  });

  it("leaves for the chat on Escape, even while preparing", async () => {
    const onLeave = vi.fn();
    render(<TalkScreen settings={settings} seed={[]} onTurn={() => {}} onLeave={onLeave} />);
    await act(async () => {});
    fireEvent.keyDown(document, { key: "Escape" });
    expect(onLeave).toHaveBeenCalledOnce();
    expect(opened[0].config.signal?.aborted).toBe(true);
  });
});

describe("a cloud voice that ends", () => {
  const last = Date.UTC(2027, 0, 6);
  const openai = { ...settings, voiceEngine: "cloud", cloudProvider: "openai", cloudModel: "gpt-4o-mini-tts", cloudVoice: "nova" } as AppSettings;

  async function talkOn(now: number, saved: AppSettings) {
    vi.spyOn(Date, "now").mockReturnValue(now);
    const onUpdateSettings = vi.fn();
    const talk = (current: AppSettings) => <TalkScreen settings={current} seed={[]} onTurn={() => {}} onLeave={() => {}} onUpdateSettings={onUpdateSettings} />;
    const { rerender } = render(talk(saved));
    await act(async () => {});
    return { onUpdateSettings, rerender: (current: AppSettings) => rerender(talk(current)) };
  }

  it("keeps speaking until its last day", async () => {
    const { onUpdateSettings } = await talkOn(last - 1, openai);
    expect(opened[0].config.engine).toBe("cloud");
    expect(onUpdateSettings).not.toHaveBeenCalled();
    expect(screen.queryByText(t("cloudVoiceEnded"))).toBeNull();
  });

  it("gives way to the app's own voice from that day on, and says so in that conversation only", async () => {
    const { onUpdateSettings, rerender } = await talkOn(last, openai);
    if (screen.queryByRole("dialog")) {
      await act(async () => void fireEvent.click(screen.getByText(t("download"))));
    }
    expect(opened[0].config.engine).toBe("neural");
    const moved = { ...openai, ...onUpdateSettings.mock.calls[0][0] };
    expect(moved).toMatchObject({ voiceEngine: "neural", cloudProvider: "" });
    rerender(moved);
    expect(screen.getByText(t("cloudVoiceEnded"))).toBeTruthy();
    expect(onUpdateSettings).toHaveBeenCalledOnce();

    cleanup();
    await talkOn(last, moved);
    expect(screen.queryByText(t("cloudVoiceEnded"))).toBeNull();
  });

  it("leaves another provider's voice alone", async () => {
    const { onUpdateSettings } = await talkOn(last, { ...openai, cloudProvider: "gemini" });
    expect(opened[0].config.engine).toBe("cloud");
    expect(onUpdateSettings).not.toHaveBeenCalled();
  });
});

describe("a Talk whose error names a place in the app", () => {
  it("puts the button to the provider under the error", async () => {
    const error = engineFailure({ kind: "provider-invalid-key", params: { provider: "Anthropic" } });
    openResult = () => Promise.reject(new Error(error));
    const onOpenSettings = vi.fn();
    const column = { settings: { ...settings, modelName: "@anthropic/claude" }, t, viewMode: "talk", mode: "chat", currentChatId: "c1", projects: [], active: { id: "w1" }, onOpenSettings };
    render(<MainColumn {...(column as unknown as MainColumnProps)} />);
    await screen.findByText(error);
    await act(async () => void fireEvent.click(screen.getByRole("button", { name: t("errorOpenProvider") })));
    expect(onOpenSettings).toHaveBeenCalledWith("providers", { provider: "anthropic" });
  });
});

describe("a Talk that can no longer hear", () => {
  async function talking(onLeave = () => {}) {
    const stop = vi.fn();
    openResult = async () => ({ stop });
    render(<TalkScreen settings={settings} seed={[]} onTurn={() => {}} onLeave={onLeave} />);
    await act(async () => {});
    return stop;
  }

  it("says the microphone went away and offers to try again", async () => {
    const stop = await talking();
    act(() => opened[0].hooks.onMicLost?.());
    expect(stop).toHaveBeenCalledOnce();
    // What the closing conversation still reports is not shown over it.
    act(() => opened[0].hooks.onView({ ...emptyConversationView(), stage: "idle" }));
    expect(screen.getByText(t("micLost"))).toBeTruthy();
    fireEvent.click(screen.getByText(t("retry")));
    await act(async () => {});
    expect(opened).toHaveLength(2);
  });

  it("says when it hears itself, but not while a key is held to talk", async () => {
    await talking();
    const show = (inputMode: "hands-free" | "push-to-talk") =>
      act(() => opened[0].hooks.onView({ ...emptyConversationView(), stage: "live", hearsItself: true, inputMode }));
    show("hands-free");
    expect(screen.getByText(t("voiceHearsItself"))).toBeTruthy();
    show("push-to-talk");
    expect(screen.queryByText(t("voiceHearsItself"))).toBeNull();
  });

  it("ends when the window is closed", async () => {
    let close = () => {};
    window.draggy = { onWindowClosed: (callback: () => void) => ((close = callback), () => {}) } as unknown as typeof window.draggy;
    try {
      const onLeave = vi.fn();
      const stop = await talking(onLeave);
      act(() => close());
      expect(stop).toHaveBeenCalledOnce();
      expect(onLeave).toHaveBeenCalledOnce();
    } finally {
      delete (window as { draggy?: unknown }).draggy;
    }
  });
});

describe("hearthHeat", () => {
  const live = { live: true, muted: false };

  it("follows the microphone while listening", () => {
    expect(hearthHeat({ ...live, activity: "listening" }, 0.1, 0)).toBeGreaterThan(
      hearthHeat({ ...live, activity: "listening" }, 0, 0),
    );
  });

  it("burns low while thinking and lower still when muted", () => {
    const thinking = hearthHeat({ ...live, activity: "thinking" }, 0.5, 0);
    const muted = hearthHeat({ live: true, muted: true, activity: "listening" }, 0.5, 0);
    expect(thinking).toBeLessThan(0.2);
    expect(muted).toBeLessThan(thinking);
  });

  it("stays between 0 and 1", () => {
    for (const level of [0, 0.2, 1, 5]) {
      const heat = hearthHeat({ ...live, activity: "listening" }, level, 0);
      expect(heat).toBeGreaterThanOrEqual(0);
      expect(heat).toBeLessThanOrEqual(1);
    }
  });
});

describe("isMicBlocked", () => {
  it("tells a refused microphone from other failures", () => {
    expect(isMicBlocked(new DOMException("x", "NotAllowedError"))).toBe(true);
    expect(isMicBlocked(new Error("Permission denied by system"))).toBe(true);
    expect(isMicBlocked(new Error("Model not found"))).toBe(false);
    expect(isMicBlocked("nope")).toBe(false);
  });
});
