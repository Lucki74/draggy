import { draggyUrl } from "./appUrl";
import { logSwallow } from "./logger";
import { uiText, workerFailure } from "./i18n";
export const SPEECH_MODEL = "onnx-community/whisper-base";

/** Moonshine was trained for live speech rather than 30-second broadcast clips: it encodes only the
 * audio it is given instead of padding every utterance to half a minute, so a two-second answer is
 * transcribed several times faster than by Whisper, at better accuracy than Whisper base. English
 * only, so every other language keeps Whisper. */
export const LIVE_SPEECH_MODEL = "onnx-community/moonshine-base-ONNX";

/** The recogniser for a conversation in `language`; dictation without a language keeps Whisper. */
export function speechModelFor(language?: string | null): string {
  return language === "en" ? LIVE_SPEECH_MODEL : SPEECH_MODEL;
}

const CACHE_HOST = draggyUrl("models/");
const ORT_ASSET_DIR = "ort/";
const SAMPLE_RATE = 16000;
const MIN_SAMPLES = SAMPLE_RATE / 4;

export interface SpeechProgress {
  file: string;
  loaded: number;
  total: number;
  percent: number;
}

export interface Recorder {
  /** Live level source for the recording waveform. */
  analyser: AnalyserNode | null;
  stop: () => Promise<Blob>;
  cancel: () => void;
}

interface WorkerReply {
  type: "ready" | "result" | "error" | "progress";
  id?: number;
  text?: string;
  message?: string;
  key?: string;
  values?: Record<string, string>;
  device?: "webgpu" | "wasm";
  file?: string;
  loaded?: number;
  total?: number;
  percent?: number;
}

let worker: Worker | null = null;
let readyPromise: Promise<void> | null = null;
/** The model the worker has, or is loading. */
let readyModel = "";
let nextId = 1;

const pending = new Map<
  number,
  { resolve: (text: string) => void; reject: (error: Error) => void }
>();
let progressListener: ((progress: SpeechProgress) => void) | null = null;

export function isSpeechSupported(): boolean {
  return (
    typeof navigator !== "undefined" &&
    typeof navigator.mediaDevices?.getUserMedia === "function" &&
    typeof MediaRecorder !== "undefined"
  );
}

function ensureWorker(): Worker {
  if (worker) return worker;

  worker = new Worker(new URL("./speechWorker.ts", import.meta.url), {
    type: "module",
  });

  worker.onmessage = (event: MessageEvent<WorkerReply>) => {
    const reply = event.data;

    if (reply.type === "progress") {
      progressListener?.({
        file: reply.file || "",
        loaded: reply.loaded || 0,
        total: reply.total || 0,
        percent: reply.percent || 0,
      });
      return;
    }

    if (reply.id === undefined) return;
    const entry = pending.get(reply.id);
    if (!entry) return;
    pending.delete(reply.id);

    if (reply.type === "ready") {
      entry.resolve("");
    } else if (reply.type === "error") {
      entry.reject(workerFailure(reply));
    } else {
      entry.resolve(reply.text || "");
    }
  };

  worker.onerror = (event) => {
    const failure = new Error(event.message || uiText("speechFailedToStart"));
    pending.forEach((entry) => entry.reject(failure));
    pending.clear();
    readyPromise = null;
    worker?.terminate();
    worker = null;
  };

  return worker;
}

export function prepareSpeech(
  onProgress?: (progress: SpeechProgress) => void,
  language?: string | null,
): Promise<void> {
  progressListener = onProgress || null;
  const model = language === undefined && readyModel ? readyModel : speechModelFor(language);

  if (!readyPromise || readyModel !== model) {
    readyModel = model;
    readyPromise = new Promise<void>((resolve, reject) => {
      const id = nextId++;
      pending.set(id, { resolve: () => resolve(), reject });
      ensureWorker().postMessage({
        type: "init",
        id,
        model,
        cacheHost: window.draggy ? CACHE_HOST : null,
        wasmPath: new URL(ORT_ASSET_DIR, document.baseURI).href,
      });
    }).catch((error) => {
      readyPromise = null;
      readyModel = "";
      throw error;
    });
  }

  return readyPromise;
}

export interface TranscribeOptions {
  /** ISO 639-1 code. Skips Whisper's language detection pass when given. */
  language?: string | null;
  onProgress?: (progress: SpeechProgress) => void;
}

/** True while the engine is working, so callers can avoid queueing behind it. */
export async function transcribeSamples(
  samples: Float32Array,
  options: TranscribeOptions | ((progress: SpeechProgress) => void) = {},
): Promise<string> {
  const settings: TranscribeOptions =
    typeof options === "function" ? { onProgress: options } : options;

  if (samples.length < MIN_SAMPLES) return "";

  await prepareSpeech(settings.onProgress, settings.language);

  return new Promise<string>((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });

    const copy = samples.slice();
    ensureWorker().postMessage(
      {
        type: "transcribe",
        id,
        samples: copy,
        language: settings.language ?? null,
      },
      [copy.buffer],
    );
  });
}

/** Records the microphone. `onLost` hears that it was unplugged; `stop` still gives back what was said until then. */
export async function startRecording(onLost?: () => void): Promise<Recorder> {
  const stream = await navigator.mediaDevices.getUserMedia({ audio: true });
  const recorder = new MediaRecorder(stream);
  const chunks: Blob[] = [];

  recorder.ondataavailable = (event) => {
    if (event.data.size > 0) chunks.push(event.data);
  };
  recorder.start();

  let context: AudioContext | null = null;
  let analyser: AnalyserNode | null;
  try {
    context = new AudioContext();
    analyser = context.createAnalyser();
    analyser.fftSize = 256;
    context.createMediaStreamSource(stream).connect(analyser);
  } catch (error) {
    logSwallow("speech", error, "level meter unavailable, recording continues");
    analyser = null;
  }

  const releaseMicrophone = () => {
    stream.getTracks().forEach((track) => track.stop());
    void context?.close();
  };

  let isWanted = true;
  // The browser stops the recorder itself when the microphone goes, so this has to listen from the start.
  const recorded = new Promise<Blob>((resolve) => {
    recorder.onstop = () => {
      releaseMicrophone();
      resolve(new Blob(chunks, { type: recorder.mimeType || "audio/webm" }));
      if (isWanted) onLost?.();
    };
  });
  const finish = () => {
    isWanted = false;
    if (recorder.state !== "inactive") recorder.stop();
  };

  return {
    analyser,
    stop: () => {
      finish();
      return recorded;
    },
    cancel: finish,
  };
}

export async function decodeToMono(blob: Blob): Promise<Float32Array> {
  const context = new AudioContext({ sampleRate: SAMPLE_RATE });
  try {
    const decoded = await context.decodeAudioData(await blob.arrayBuffer());
    if (decoded.numberOfChannels === 1) return decoded.getChannelData(0);

    const left = decoded.getChannelData(0);
    const right = decoded.getChannelData(1);
    const mixed = new Float32Array(left.length);
    for (let i = 0; i < left.length; i++) {
      mixed[i] = (left[i] + right[i]) / 2;
    }
    return mixed;
  } finally {
    await context.close();
  }
}

export async function transcribe(
  blob: Blob,
  options?: TranscribeOptions | ((progress: SpeechProgress) => void),
): Promise<string> {
  return transcribeSamples(await decodeToMono(blob), options);
}
