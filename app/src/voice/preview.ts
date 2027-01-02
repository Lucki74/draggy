import { pcmToFloat32 } from "./nativeVoice";
import { createNeuralVoice } from "./neuralVoice";
import { createOutputChain } from "./outputChain";
import { createStretcher } from "./stretch";
import type { VoiceEngine } from "./voiceEngine";
import { uiText } from "../i18n";
import { logRendererEvent, swallowed } from "../logger";

/** Speaks one sample sentence through the real neural engine and output chain, then lets go of the
 * audio and the worker. Returns a function that stops it early. */

/** How long the computer's sound output may take to start. */
const OUTPUT_WAIT_MS = 5000;

/** Loading the voice and speaking the sample takes seconds. Past this something is stuck. */
const CLIP_WAIT_MS = 30_000;

export interface LocalPreviewOptions {
  voice: string;
  rate: number;
  text: string;
  /** The voice is loaded and its sound begins. */
  onPlaying?: () => void;
  /** The preview is over, however it ended. */
  onDone?: () => void;
  /** Why nothing was heard, possibly without words. */
  onError?: (message: string) => void;
}

export interface PreviewOptions extends LocalPreviewOptions {
  language: string;
}

export interface PreviewDeps {
  createContext: () => AudioContext;
  createVoice: typeof createNeuralVoice;
}

const defaults: PreviewDeps = {
  createContext: () => new AudioContext({ sampleRate: 24000 }),
  createVoice: createNeuralVoice,
};

/** `work`, or an error with the text of `lateKey` when it takes longer than `ms`. */
function within<T>(work: Promise<T>, ms: number, lateKey: string): Promise<T> {
  let timer: ReturnType<typeof setTimeout>;
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(() => reject(new Error(uiText(lateKey))), ms);
  });
  return Promise.race([work, late]).finally(() => clearTimeout(timer));
}

/** Resolves once `context` really plays. When the sound device does not start, WebKit leaves a new context
 * suspended without a word, and a sound started in it never ends. Only resume() tells. */
async function startOutput(context: AudioContext): Promise<void> {
  if (context.state === "running") return;
  try {
    await within(context.resume(), OUTPUT_WAIT_MS, "voicePreviewNoOutput");
  } catch (error) {
    throw new Error(uiText("voicePreviewNoOutput"), { cause: error });
  }
}

const messageOf = (error: unknown) => (error instanceof Error ? error.message : String(error));

export function previewVoice(options: PreviewOptions, deps: PreviewDeps = defaults): () => void {
  let stopped = false;
  let engine: (VoiceEngine & { device: string }) | null = null;
  let heard = false;
  const context = deps.createContext();

  const finish = () => {
    if (stopped) return;
    stopped = true;
    logRendererEvent("renderer.voice", "DEBUG", "preview finished", { heard });
    engine?.dispose();
    void context.close().catch(swallowed("renderer.voice", "closing a handle that may be gone"));
    options.onDone?.();
  };

  logRendererEvent("renderer.voice", "DEBUG", "preview started", { chars: options.text.length, voice: options.voice });
  deps
    .createVoice(context, {
      language: options.language,
      voice: options.voice,
      rate: options.rate,
      onSpeakingChange: (speaking) => {
        if (speaking) {
          heard = true;
          options.onPlaying?.();
        } else if (heard) finish();
      },
    })
    .then(async (voice) => {
      engine = voice;
      if (stopped) {
        voice.dispose();
        return;
      }
      await startOutput(context);
      if (!stopped) voice.enqueue(options.text, "final");
    })
    .catch((error: unknown) => {
      if (stopped) return;
      logRendererEvent("renderer.voice", "WARN", "preview failed", { error });
      options.onError?.(messageOf(error));
      finish();
    });

  return finish;
}

/** The same for a voice of the local pack, which Rust speaks whole and hands back as one clip. */
export function previewLocalVoice(options: LocalPreviewOptions, createContext = defaults.createContext): () => void {
  let stopped = false;
  let unheard: ReturnType<typeof setTimeout> | undefined;
  // Made and started now, while the click that asked for it still counts as permission to play.
  const context = createContext();
  void context.resume().catch(swallowed("renderer.voice", "asked again once there is something to play"));

  const finish = () => {
    if (stopped) return;
    stopped = true;
    clearTimeout(unheard);
    void context.close().catch(swallowed("renderer.voice", "closing a handle that may be gone"));
    options.onDone?.();
  };

  const fail = (error: unknown) => {
    if (stopped) return;
    logRendererEvent("renderer.voice", "WARN", "local preview failed", { error, output: context.state });
    options.onError?.(messageOf(error));
    finish();
  };

  const askedAt = performance.now();
  const play = async () => {
    const asked = Promise.resolve(window.draggy?.voice.preview({ voice: options.voice, text: options.text }));
    const clip = await within(asked, CLIP_WAIT_MS, "voicePreviewSlow");
    if (stopped) return;
    // A clip of nothing but zeros would play to its end unheard.
    if (!clip?.success || !clip.pcm?.some((sample) => sample !== 0) || !clip.sampleRate) {
      fail(clip?.error ?? "");
      return;
    }
    await startOutput(context);
    if (stopped) return;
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
    // The system can stop the output halfway, and then the end never comes.
    unheard = setTimeout(() => fail(uiText("voicePreviewNoOutput")), buffer.duration * 1000 + OUTPUT_WAIT_MS);
    logRendererEvent("renderer.voice", "INFO", "local preview playing", {
      waitedMs: Math.round(performance.now() - askedAt),
      seconds: buffer.duration,
      output: context.state,
    });
    options.onPlaying?.();
  };

  play().catch(fail);
  return finish;
}
