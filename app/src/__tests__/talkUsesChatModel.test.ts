// @vitest-environment jsdom
import { beforeEach, describe, expect, it, vi } from "vitest";
import { translations } from "../translations";
import type { ConversationConfig, ConversationView } from "../voice/conversation";

/** Talk answers with the chat model chosen in setup, never with a second one sized to the card, and
 * leaves every model already on disk where it is. */

const pullModel = vi.fn(async () => {});
const startCapture = vi.fn(async () => ({ context: {}, stop() {}, pause() {}, resume() {} }));
const deleteModel = vi.fn(async () => true);

vi.mock("../llama", async (importOriginal) => ({
  ...(await importOriginal<typeof import("../llama")>()),
  pullModel: (...args: unknown[]) => pullModel(...(args as [])),
  warmModel: async () => {},
}));

vi.mock("../speech", () => ({ prepareSpeech: async () => {}, transcribeSamples: async () => "" }));
vi.mock("../voice/gate", () => ({ createGate: () => ({ push() {}, reset() {}, state: () => ({ speaking: false }) }) }));
vi.mock("../voice/capture", () => ({ startCapture: (...args: unknown[]) => startCapture(...(args as [])) }));
vi.mock("../voice/vad", () => ({ createDetector: async () => ({ kind: "energy", push() {}, reset() {}, stop() {} }) }));
vi.mock("../voice/systemVoice", () => ({
  isSystemVoiceSupported: () => true,
  createSystemVoice: () => ({ id: "system", dispose() {} }),
}));
vi.mock("../voice/speaker", () => ({
  createSpeaker: () => ({ push() {}, flush() {}, say() {}, cancel() {}, duck() {}, resume() {}, suspend() {}, suspended: () => false, dispose() {} }),
}));

const { openConversation } = await import("../voice/conversation");

/** Build 18's Talk download on a 16 GB card, still on disk. */
const OLD_VOICE_MODEL = "Ministral-3-14B-Instruct-2512-Q4_K_M.gguf";

const base: ConversationConfig = {
  language: "en",
  preferredModel: "",
  chatModel: "Qwen3-8B-Q4_K_M.gguf",
  installed: ["Qwen3-8B-Q4_K_M.gguf"],
  engine: "system",
  systemVoice: "",
  neuralVoice: "",
  rate: 1,
  searchEnabled: false,
  sounds: false,
};

const strings = {
  preparing: "preparing",
  warmingUp: "warming",
  loadingSpeechModel: "speech",
  loadingNeuralVoice: "voice",
  lookingItUp: "looking",
  noVoiceOutput: "none",
  noModel: translations.en.noModelSelected,
};

const open = async (config: ConversationConfig) => {
  const views: ConversationView[] = [];
  await openConversation(config, { onView: (view) => views.push(view), onStep: () => {}, strings });
  return views;
};

beforeEach(() => {
  pullModel.mockClear();
  startCapture.mockClear();
  deleteModel.mockClear();
  (window as unknown as { draggy: unknown }).draggy = { gguf: { listModels: async () => [], deleteModel } };
});

describe("the model Talk answers with", () => {
  it("is the chat model from the Local model step, with nothing downloaded", async () => {
    const views = await open(base);
    expect(views.at(-1)?.model).toBe("Qwen3-8B-Q4_K_M.gguf");
    expect(pullModel).not.toHaveBeenCalled();
  });

  it("is a provider's model for a cloud-only user, with nothing downloaded", async () => {
    const views = await open({ ...base, chatModel: "@openai/gpt-5-mini", installed: [] });
    expect(views.at(-1)?.model).toBe("@openai/gpt-5-mini");
    expect(pullModel).not.toHaveBeenCalled();
  });

  it("is missing after a skipped setup: Talk says No model before the microphone and downloads nothing", async () => {
    await expect(open({ ...base, chatModel: "", installed: [] })).rejects.toThrow(translations.en.noModelSelected);
    expect(startCapture).not.toHaveBeenCalled();
    expect(pullModel).not.toHaveBeenCalled();
  });

  it("leaves build 18's voice model on disk and uses it only when pinned under Settings", async () => {
    const installed = ["Qwen3-8B-Q4_K_M.gguf", OLD_VOICE_MODEL];
    const automatic = await open({ ...base, installed });
    expect(automatic.at(-1)?.model).toBe("Qwen3-8B-Q4_K_M.gguf");
    const pinned = await open({ ...base, installed, preferredModel: OLD_VOICE_MODEL });
    expect(pinned.at(-1)?.model).toBe(OLD_VOICE_MODEL);
    expect(deleteModel).not.toHaveBeenCalled();
    expect(pullModel).not.toHaveBeenCalled();
  });
});
