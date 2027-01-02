import { createSentenceChunker, type Fragment } from "./chunker";
import { prepareFragment } from "./joins";
import { levelGain, type LevelState } from "./loudness";
import { neuralWorkerInit, resolveNeuralVoice } from "./neuralVoice";
import { snippetWord } from "./normalize";
import { isHtmlContent } from "../chat/htmlPreview";
import { workerFailure } from "../i18n";

/** A reply or document turned into speech: the fragments to say, and a WAV file of them. */

/** Speech holds nothing above 11 kHz worth a file twice the size. */
const FILE_RATE = 22050;

function plainText(html: string): string {
  const broken = html.replace(/<\/(p|div|li|tr|h[1-6])>|<br\s*\/?>/gi, "$&\n");
  const body = new DOMParser().parseFromString(broken, "text/html").body;
  body.querySelectorAll("style, script").forEach((node) => node.remove());
  return body.textContent ?? "";
}

export function speechFragments(text: string, language: string): Fragment[] {
  // Fences go first: cut into fragments, half a code block would be read out.
  const prose = (isHtmlContent(text) ? plainText(text) : text).replace(/```[\s\S]*?(?:```|$)/g, ` ${snippetWord(language)}.\n`);
  const chunker = createSentenceChunker(language);
  const fragments = chunker.pushFragments(prose);
  const last = chunker.flushFragment();
  return last ? [...fragments, last] : fragments;
}

/** Mono 16-bit PCM in a WAV container. */
export function encodeWav(parts: Float32Array[], rate: number): Uint8Array {
  const count = parts.reduce((sum, part) => sum + part.length, 0);
  const view = new DataView(new ArrayBuffer(44 + count * 2));
  const tag = (at: number, name: string) => {
    for (let i = 0; i < name.length; i++) view.setUint8(at + i, name.charCodeAt(i));
  };
  tag(0, "RIFF");
  view.setUint32(4, 36 + count * 2, true);
  tag(8, "WAVE");
  tag(12, "fmt ");
  view.setUint32(16, 16, true);
  view.setUint16(20, 1, true);
  view.setUint16(22, 1, true);
  view.setUint32(24, rate, true);
  view.setUint32(28, rate * 2, true);
  view.setUint16(32, 2, true);
  view.setUint16(34, 16, true);
  tag(36, "data");
  view.setUint32(40, count * 2, true);
  let at = 44;
  for (const part of parts) {
    for (const sample of part) {
      view.setInt16(at, Math.max(-1, Math.min(1, sample)) * 0x7fff, true);
      at += 2;
    }
  }
  return new Uint8Array(view.buffer);
}

export function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

function halve(samples: Float32Array): Float32Array {
  const out = new Float32Array(samples.length >> 1);
  for (let i = 0; i < out.length; i++) out[i] = (samples[2 * i] + samples[2 * i + 1]) / 2;
  return out;
}

export interface SynthesisOptions {
  voice: string;
  language: string;
  rate: number;
  signal: AbortSignal;
  /** Share of the voice model loaded, 0 to 100. The first use downloads it. */
  onLoading?: (percent: number) => void;
  /** Share of the fragments spoken, 0 to 100. */
  onProgress?: (percent: number) => void;
  /** The largest file worth finishing; going over ends the work with `AudioTooLong`. */
  maxBytes?: number;
}

export class AudioTooLong extends Error {}

interface WorkerReply {
  type: string;
  percent?: number;
  samples?: ArrayBuffer;
  sampleRate?: number;
  message?: string;
}

const neuralWorker = () => new Worker(new URL("./supertonicWorker.ts", import.meta.url), { type: "module" });

/** Speaks the fragments with the natural voice into a WAV file instead of the speakers. */
export function synthesizeWav(
  fragments: Fragment[],
  options: SynthesisOptions,
  createWorker: () => Worker = neuralWorker,
): Promise<Uint8Array> {
  const worker = createWorker();
  const parts: Float32Array[] = [];
  const level: LevelState = { previousDb: null };
  let fileRate = FILE_RATE;
  let index = 0;
  let bytes = 44;

  return new Promise<Uint8Array>((resolve, reject) => {
    const abort = () => reject(new DOMException("aborted", "AbortError"));
    if (options.signal.aborted) return abort();
    options.signal.addEventListener("abort", abort);

    const next = () => {
      if (index >= fragments.length) return resolve(encodeWav(parts, fileRate));
      const { text, boundary } = fragments[index];
      worker.postMessage({
        type: "generate",
        id: index + 1,
        text,
        boundary,
        voice: resolveNeuralVoice(options.voice),
        speed: options.rate,
        lang: options.language,
      });
    };

    worker.onerror = (event) => reject(new Error(event.message));
    worker.onmessage = (event) => {
      const reply = event.data as WorkerReply;
      if (reply.type === "progress") options.onLoading?.(Math.round(reply.percent ?? 0));
      else if (reply.type === "ready") {
        options.onProgress?.(0);
        next();
      }
      else if (reply.type === "error") reject(workerFailure(reply));
      else if (reply.type === "audio" && reply.samples && reply.sampleRate) {
        const { text, boundary } = fragments[index];
        const sampleRate = reply.sampleRate;
        const { samples, pause } = prepareFragment(new Float32Array(reply.samples), sampleRate, boundary, text, options.rate);
        if (samples.length) {
          const gain = levelGain(samples, sampleRate, level);
          for (let i = 0; i < samples.length; i++) samples[i] *= gain;
          const half = sampleRate >= FILE_RATE * 2;
          fileRate = half ? sampleRate / 2 : sampleRate;
          const said = half ? halve(samples) : samples;
          const silence = new Float32Array(Math.round(pause * fileRate));
          parts.push(said, silence);
          bytes += (said.length + silence.length) * 2;
          if (bytes > (options.maxBytes ?? Infinity)) return reject(new AudioTooLong());
        }
        index++;
        options.onProgress?.(Math.round((index / fragments.length) * 100));
        next();
      }
    };
    worker.postMessage(neuralWorkerInit());
  }).finally(() => worker.terminate());
}
