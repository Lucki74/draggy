import { workerThreads } from "./voice/threads";
import { createFileProgressTracker } from "./utils";
import { speechDevice, type SpeechDevice } from "./speechDevice";
import { atStage, completePipeline, type SpeechLibrary } from "./speechPipeline";
import { ShownFailure, failureReply } from "./shownFailure";

const SAMPLE_RATE = 16000;
const CHUNKING_THRESHOLD = SAMPLE_RATE * 28;

type Transcriber = (
  audio: Float32Array,
  options?: Record<string, unknown>,
) => Promise<{ text: string }>;

interface InitRequest {
  type: "init";
  id: number;
  model: string;
  cacheHost: string | null;
  wasmPath: string;
}

interface TranscribeRequest {
  type: "transcribe";
  id: number;
  samples: Float32Array;
  language: string | null;
}

type Request = InitRequest | TranscribeRequest;

let transcriber: Transcriber | null = null;
let loadedModel = "";
let device: SpeechDevice = "wasm";

const isWhisper = () => loadedModel.includes("whisper");

/** The parts of a loaded Whisper that name the language of a recording. */
interface WhisperParts {
  processor(samples: Float32Array): Promise<{ input_features: unknown }>;
  tokenizer: { decode(tokens: number[]): string };
  model: {
    generation_config: { decoder_start_token_id: number };
    generate(options: Record<string, unknown>): Promise<{ tolist(): (number | bigint)[][] }>;
  };
}

/** The language Whisper hears: the first token it writes when it is given none. The library itself would assume English. */
async function heardLanguage(whisper: WhisperParts, samples: Float32Array): Promise<string | null> {
  const { input_features } = await whisper.processor(samples);
  const start = whisper.model.generation_config.decoder_start_token_id;
  const written = await whisper.model.generate({ inputs: input_features, decoder_input_ids: [start], max_new_tokens: 1 });
  const token = whisper.tokenizer.decode([Number(written.tolist()[0].at(-1))]);
  return /^<\|([a-z]+)\|>$/.exec(token)?.[1] ?? null;
}

async function load(request: InitRequest): Promise<void> {
  const lib = await import("@huggingface/transformers");
  const { pipeline, env } = lib;

  if (request.cacheHost) {
    env.remoteHost = request.cacheHost;
    env.useBrowserCache = false;
  }
  env.allowLocalModels = false;

  const wasmBackend = env.backends.onnx.wasm;
  if (wasmBackend) {
    wasmBackend.numThreads = workerThreads();
    wasmBackend.wasmPaths = request.wasmPath;
  }

  device = await speechDevice();
  const track = createFileProgressTracker();
  transcriber = null;
  loadedModel = "";

  const instance = await atStage("download", () => pipeline(
    "automatic-speech-recognition",
    request.model,
    {
      device,
      dtype:
        device === "webgpu"
          ? { encoder_model: "fp32", decoder_model_merged: "q4" }
          : "q8",
      progress_callback: (event: {
        status?: string;
        file?: string;
        loaded?: number;
        total?: number;
      }) => {
        if (event.status !== "progress") return;
        self.postMessage({
          type: "progress",
          file: event.file || "",
          loaded: event.loaded || 0,
          total: event.total || 0,
          percent: track(event),
        });
      },
    },
  ));

  loadedModel = request.model;
  const speechLib = {
    ...(lib as unknown as SpeechLibrary),
    loadJson: async (model: string, file: string) => {
      const path = env.remotePathTemplate.replace("{model}", model).replace("{revision}", "main");
      const response = await fetch(`${env.remoteHost}${path}${file}`);
      if (!response.ok) throw new Error(`${file}: HTTP ${response.status}`);
      return response.json();
    },
  } as SpeechLibrary;
  await completePipeline(instance as unknown as { tokenizer?: unknown; processor?: unknown }, request.model, speechLib);
  transcriber = instance as unknown as Transcriber;
  const warm = transcriber;
  await atStage("warm-up", () => warm(new Float32Array(SAMPLE_RATE), isWhisper() ? { return_timestamps: false } : {}));
}

self.onmessage = async (event: MessageEvent<Request>) => {
  const request = event.data;

  try {
    if (request.type === "init") {
      if (!transcriber || loadedModel !== request.model) await load(request);
      self.postMessage({ type: "ready", id: request.id, device });
      return;
    }

    if (!transcriber) throw new ShownFailure("speechNotReady");

    const samples = request.samples;
    const run = transcriber;
    const language =
      request.language ??
      (isWhisper() ? await atStage("transcribe", () => heardLanguage(run as unknown as WhisperParts, samples)) : null);

    // Telling Whisper the language up front skips its detection pass and stops
    // it from switching language halfway through a conversation.
    // Moonshine takes no language, task or chunking options; they are Whisper's.
    const options: Record<string, unknown> = isWhisper() ? { return_timestamps: false } : {};
    if (isWhisper() && language) {
      options.language = language;
      options.task = "transcribe";
    }
    if (isWhisper() && samples.length > CHUNKING_THRESHOLD) {
      options.chunk_length_s = 30;
      options.stride_length_s = 5;
    }

    const result = await atStage("transcribe", () => run(samples, options));

    self.postMessage({
      type: "result",
      id: request.id,
      text: (result?.text || "").trim(),
      language,
    });
  } catch (error) {
    self.postMessage({
      type: "error",
      id: request.id,
      ...failureReply(error),
    });
  }
};
