import { draggyUrl } from "./appUrl";
import { loggedFetch, logSwallow, swallowed } from "./logger";
import { uiText, workerFailure } from "./i18n";
import { speechDevice, type SpeechDevice } from "./speechDevice";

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
  /** The language the words were heard in, null when nobody knows. */
  language?: string | null;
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
  { resolve: (reply: WorkerReply) => void; reject: (error: Error) => void }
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

    if (reply.type === "error") entry.reject(workerFailure(reply));
    else entry.resolve(reply);
  };

  worker.onerror = (event) => dropWorker(event.message);

  return worker;
}

function dropWorker(reason?: string): void {
  const failure = new Error(reason || uiText("speechFailedToStart"));
  pending.forEach((entry) => entry.reject(failure));
  pending.clear();
  readyPromise = null;
  worker?.terminate();
  worker = null;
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
  return (await askWorker(samples, settings.language ?? null)).text ?? "";
}

function askWorker(samples: Float32Array, language: string | null): Promise<WorkerReply> {
  return new Promise((resolve, reject) => {
    const id = nextId++;
    pending.set(id, { resolve, reject });

    const copy = samples.slice();
    ensureWorker().postMessage({ type: "transcribe", id, samples: copy, language }, [copy.buffer]);
  });
}

const PIECE_SAMPLES = SAMPLE_RATE * 28;
const PAUSE_SEARCH_SAMPLES = SAMPLE_RATE * 6;
const PAUSE_SAMPLES = SAMPLE_RATE / 5;
/** Whisper invents words for silence, so a piece this quiet is not given to it. */
const SILENT_PEAK = 0.01;

const loudest = (samples: Float32Array) => samples.reduce((peak, one) => Math.max(peak, Math.abs(one)), 0);

/** A long recording in pieces Whisper takes at once, each cut in the quietest moment near its end. */
export function cutAtPauses(samples: Float32Array): Float32Array[] {
  const pieces: Float32Array[] = [];
  let from = 0;
  while (samples.length - from > PIECE_SAMPLES) {
    const end = from + PIECE_SAMPLES;
    let cut = end;
    let quietest = Infinity;
    for (let at = end - PAUSE_SEARCH_SAMPLES; at < end; at += PAUSE_SAMPLES) {
      const loudness = loudest(samples.subarray(at, at + PAUSE_SAMPLES));
      if (loudness > quietest) continue;
      quietest = loudness;
      cut = at + PAUSE_SAMPLES / 2;
    }
    pieces.push(samples.subarray(from, cut));
    from = cut;
  }
  pieces.push(samples.subarray(from));
  return pieces;
}

export type RecordingProgress = { stage: "loading" | "writing"; percent: number };

/** What was said in a recording, and how long it is: WebKitGTK's player often does not know that of an Ogg file. */
export interface HeardRecording {
  words: string;
  seconds: number;
}

const LOOK_EVERY_MS = 500;

/** Loads speech recognition for a recording, saying how much of a download has come. Stopped, it gives the download up. */
async function loadForRecording(onProgress: (progress: RecordingProgress) => void, signal: AbortSignal): Promise<void> {
  const bytes = await speechDownloadBytes();
  signal.throwIfAborted();
  const ask = (what: "arrived" | "stop") => loggedFetch(`${CACHE_HOST}${SPEECH_MODEL}?${what}`).then((reply) => reply.text());
  const tell = (percent: number) => onProgress({ stage: "loading", percent: Math.min(percent, 100) });
  const look = () =>
    void ask("arrived")
      .then((arrived) => tell((Number(arrived) / bytes) * 100))
      .catch(swallowed("speech", "the next look tells how far it is"));
  const stop = () => {
    dropWorker();
    void ask("stop").catch(swallowed("speech", "the download ends by itself"));
  };
  const looking = bytes > 0 ? setInterval(look, LOOK_EVERY_MS) : undefined;
  signal.addEventListener("abort", stop);
  try {
    await prepareSpeech(bytes > 0 ? undefined : ({ percent }) => tell(percent), null);
  } finally {
    clearInterval(looking);
    signal.removeEventListener("abort", stop);
  }
}

let recordings = 0;
let engineWasLoaded = false;

/** Writes down a recording in whatever language it is, piece by piece, so it can say how far it is and stop. */
export async function transcribeRecording(
  recording: Blob,
  onProgress: (progress: RecordingProgress) => void,
  signal: AbortSignal,
): Promise<HeardRecording> {
  if (recordings++ === 0) engineWasLoaded = worker !== null;
  try {
    const samples = await decodeToMono(recording);
    const pieces = cutAtPauses(samples);
    await loadForRecording(onProgress, signal);
    const words: string[] = [];
    let language: string | null = null;
    for (const [index, piece] of pieces.entries()) {
      // Dictation may have put its own model in between two pieces.
      await prepareSpeech(({ percent }) => onProgress({ stage: "loading", percent }), null);
      signal.throwIfAborted();
      onProgress({ stage: "writing", percent: (index / pieces.length) * 100 });
      if (piece.length < MIN_SAMPLES || loudest(piece) < SILENT_PEAK) continue;
      const reply = await askWorker(piece, language);
      signal.throwIfAborted();
      if (!reply.text) continue;
      words.push(reply.text);
      language ??= reply.language ?? null;
    }
    return { words: words.join(" "), seconds: samples.length / SAMPLE_RATE };
  } finally {
    // The engine holds a lot of memory. Dictation keeps its own loaded; a recording is rarely followed by another.
    if (--recordings === 0 && !engineWasLoaded && pending.size === 0) dropWorker();
  }
}

/** What Whisper is made of on each device, as speechWorker.ts asks for it, and about how much that is to download. */
const WHISPER_FILES: Record<SpeechDevice, { names: string[]; bytes: number }> = {
  webgpu: { names: ["encoder_model", "decoder_model_merged_q4"], bytes: 209e6 },
  wasm: { names: ["encoder_model_quantized", "decoder_model_merged_quantized"], bytes: 80e6 },
};

/** The bytes writing down a recording would download first. 0 when the model is already here. */
export async function speechDownloadBytes(): Promise<number> {
  const { names, bytes } = WHISPER_FILES[await speechDevice()];
  // `?stored` asks the cache without downloading.
  const replies = await Promise.all(names.map((name) => loggedFetch(`${CACHE_HOST}${SPEECH_MODEL}/resolve/main/onnx/${name}.onnx?stored`)));
  return replies.every((reply) => reply.ok) ? 0 : bytes;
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
