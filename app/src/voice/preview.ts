import { pcmToFloat32 } from "./nativeVoice";
import { createNeuralVoice } from "./neuralVoice";
import { createOutputChain } from "./outputChain";
import { createStretcher } from "./stretch";
import type { VoiceEngine } from "./voiceEngine";
import { logRendererEvent, swallowed } from "../logger";

/** Speaks one sample sentence through the real neural engine and output chain, then lets go of the
 * audio and the worker. Returns a function that stops it early. */

export interface PreviewOptions {
  voice: string;
  language: string;
  rate: number;
  text: string;
  onDone?: () => void;
}

export interface PreviewDeps {
  createContext: () => AudioContext;
  createVoice: typeof createNeuralVoice;
}

const defaults: PreviewDeps = {
  createContext: () => new AudioContext({ sampleRate: 24000 }),
  createVoice: createNeuralVoice,
};

export function previewVoice(options: PreviewOptions, deps: PreviewDeps = defaults): () => void {
  let stopped = false;
  let engine: (VoiceEngine & { device: string }) | null = null;
  let context: AudioContext | null = null;
  let heard = false;

  const finish = () => {
    if (stopped) return;
    stopped = true;
    logRendererEvent("renderer.voice", "DEBUG", "preview finished", { heard });
    engine?.dispose();
    void context?.close().catch(swallowed("renderer.voice", "closing a handle that may be gone"));
    options.onDone?.();
  };

  context = deps.createContext();
  logRendererEvent("renderer.voice", "DEBUG", "preview started", { chars: options.text.length, voice: options.voice });
  deps
    .createVoice(context, {
      language: options.language,
      voice: options.voice,
      rate: options.rate,
      onSpeakingChange: (speaking) => {
        if (speaking) heard = true;
        else if (heard) finish();
      },
    })
    .then((voice) => {
      engine = voice;
      if (stopped) {
        voice.dispose();
        return;
      }
      voice.enqueue(options.text, "final");
    })
    .catch((error) => {
      logRendererEvent("renderer.voice", "WARN", "preview failed", { error });
      finish();
    });

  return finish;
}

export interface LocalPreviewOptions {
  voice: string;
  rate: number;
  text: string;
  onDone?: () => void;
  /** Why nothing was heard, possibly without words. */
  onError?: (message: string) => void;
}

/** The same for a voice of the local pack, which Rust speaks whole and hands back as one clip. */
export function previewLocalVoice(options: LocalPreviewOptions, createContext = defaults.createContext): () => void {
  let stopped = false;
  // Made now, while the click that asked for it still counts as permission to play.
  const context = createContext();

  const finish = () => {
    if (stopped) return;
    stopped = true;
    void context.close().catch(swallowed("renderer.voice", "closing a handle that may be gone"));
    options.onDone?.();
  };

  const play = async () => {
    const clip = await window.draggy?.voice.preview({ voice: options.voice, text: options.text });
    if (stopped) return;
    if (!clip?.success || !clip.pcm?.length || !clip.sampleRate) {
      options.onError?.(clip?.error ?? "");
      finish();
      return;
    }
    const stretcher = createStretcher(options.rate, clip.sampleRate);
    const spoken = stretcher.push(pcmToFloat32(clip.pcm));
    const rest = stretcher.flush();
    const buffer = context.createBuffer(1, spoken.length + rest.length, clip.sampleRate);
    buffer.getChannelData(0).set(spoken);
    buffer.getChannelData(0).set(rest, spoken.length);
    const source = context.createBufferSource();
    source.buffer = buffer;
    source.connect(createOutputChain(context).input);
    source.onended = finish;
    source.start();
  };

  play().catch((error: unknown) => {
    logRendererEvent("renderer.voice", "WARN", "local preview failed", { error });
    if (!stopped) options.onError?.(error instanceof Error ? error.message : String(error));
    finish();
  });
  return finish;
}
