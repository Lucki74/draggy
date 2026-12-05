import { draggyUrl } from "../appUrl";
import { LIVE_SPEECH_MODEL, SPEECH_MODEL, speechModelFor } from "../speech";
import { SUPERTONIC_FILES, SUPERTONIC_REPO } from "./supertonic";
import { resolveNeuralVoice } from "./neuralVoice";
import { loggedFetch, logSwallow } from "../logger";
import { ShownFailure } from "../shownFailure";

/** What Talk fetches on first use besides the chat model: the speech recognizer and the Supertonic
 * voice. Setup's Voice option downloads the same files into the same cache, so Talk finds them there. */

export type SpeechDevice = "webgpu" | "wasm";

export interface VoicePart {
  /** Under draggy://models/, which fetches from Hugging Face once and keeps the file. */
  path: string;
  bytes: number;
}

/** Byte sizes from Hugging Face. The weights follow speechWorker's dtype: fp32 encoder and q4 decoder on WebGPU, q8 elsewhere. */
const RECOGNIZERS: Record<string, { label: string; common: Record<string, number> } & Record<SpeechDevice, Record<string, number>>> = {
  [LIVE_SPEECH_MODEL]: {
    label: "Moonshine Base",
    common: {
      "config.json": 922,
      "generation_config.json": 147,
      "preprocessor_config.json": 128,
      "tokenizer.json": 3761754,
      "tokenizer_config.json": 135735,
    },
    webgpu: { "onnx/encoder_model.onnx": 80818781, "onnx/decoder_model_merged_q4.onnx": 72781828 },
    wasm: { "onnx/encoder_model_quantized.onnx": 20513063, "onnx/decoder_model_merged_quantized.onnx": 42498870 },
  },
  [SPEECH_MODEL]: {
    label: "Whisper Base",
    common: {
      "config.json": 2243,
      "generation_config.json": 3832,
      "preprocessor_config.json": 339,
      "tokenizer.json": 2480466,
      "tokenizer_config.json": 282682,
    },
    webgpu: { "onnx/encoder_model.onnx": 82468078, "onnx/decoder_model_merged_q4.onnx": 123602419 },
    wasm: { "onnx/encoder_model_quantized.onnx": 23201314, "onnx/decoder_model_merged_quantized.onnx": 53693315 },
  },
};

const SUPERTONIC_BYTES: Record<string, number> = {
  [SUPERTONIC_FILES.config]: 8253,
  [SUPERTONIC_FILES.indexer]: 277676,
  [SUPERTONIC_FILES.durationPredictor]: 3700147,
  [SUPERTONIC_FILES.textEncoder]: 36416150,
  [SUPERTONIC_FILES.vectorEstimator]: 256534781,
  [SUPERTONIC_FILES.vocoder]: 101424195,
};

const STYLE_BYTES: Record<string, number> = {
  F1: 292046, F2: 292423, F3: 290794, F4: 291808, F5: 291479,
  M1: 291748, M2: 292055, M3: 290198, M4: 291522, M5: 291469,
};

const inRepo = (repo: string, files: Record<string, number>): VoicePart[] =>
  Object.entries(files).map(([file, bytes]) => ({ path: `${repo}/resolve/main/${file}`, bytes }));

/** The recognizer for `language` on `device`, and Supertonic with the voice the settings name. */
export function voiceParts(
  language: string,
  device: SpeechDevice,
  voice: string,
): { reference: string; label: string; parts: VoicePart[] } {
  const recognizerModel = speechModelFor(language);
  const recognizer = RECOGNIZERS[recognizerModel];
  const style = resolveNeuralVoice(voice);
  return {
    // Names what is in the list, so a changed language queues the new files rather than the old ones.
    reference: `voice:${recognizerModel}:${device}:${style}`,
    label: `${recognizer.label} + Supertonic 3`,
    parts: [
      ...inRepo(recognizerModel, { ...recognizer.common, ...recognizer[device] }),
      ...inRepo(SUPERTONIC_REPO, { ...SUPERTONIC_BYTES, [SUPERTONIC_FILES.voice(style)]: STYLE_BYTES[style] }),
    ],
  };
}

/** How long setup waits for the adapter before it counts the wasm weights. */
const PROBE_MS = 2000;

/** The same probe both voice workers make before they pick their weights. Setup waits for it, so a
 * request that never settles counts as no adapter, the workers' answer for a failed probe. */
export async function speechDevice(): Promise<SpeechDevice> {
  try {
    const timeout = new Promise<null>((resolve) => setTimeout(() => resolve(null), PROBE_MS));
    return (await Promise.race([navigator.gpu?.requestAdapter(), timeout])) ? "webgpu" : "wasm";
  } catch (error) {
    logSwallow("voice", error, "webgpu probe failed: the wasm weights are counted");
    return "wasm";
  }
}

/** Fetches each part through the cache host, which stores the whole file before it answers. */
export async function fetchVoiceParts(
  parts: readonly VoicePart[],
  onProgress: (progress: { percent: number }) => void,
  signal: AbortSignal,
): Promise<void> {
  const total = parts.reduce((sum, part) => sum + part.bytes, 0);
  let done = 0;
  for (const part of parts) {
    const response = await loggedFetch(draggyUrl(`models/${part.path}`), { signal });
    if (!response.ok) throw new ShownFailure("voiceDownloadFailed", { path: part.path, status: String(response.status) });
    await response.arrayBuffer();
    done += part.bytes;
    onProgress({ percent: Math.round((done / total) * 100) });
  }
}
