import { useEffect, useRef, useState } from "react";
import { IconButton } from "../ui";
import { logSwallow } from "../logger";
import { createNeuralVoice, isNeuralVoiceAvailable } from "../voice/neuralVoice";
import { createSystemVoice, isSystemVoiceSupported } from "../voice/systemVoice";
import { speechFragments, synthesizeWav, toBase64 } from "../voice/readAloud";
import type { VoiceEngine } from "../voice/voiceEngine";
import type { AppSettings } from "../types";

export type SpeechSettings = Pick<AppSettings, "language" | "voiceEngine" | "voiceName" | "neuralVoice" | "voiceRate">;

/** The largest export the desktop side accepts, counted in base64 characters. */
const MAX_AUDIO_CHARS = 64 * 1024 * 1024;

/** One voice at a time: starting a second reading ends the first. */
let stopOthers: (() => void) | null = null;

function startReading(text: string, settings: SpeechSettings, onEnd: () => void): () => void {
  const { language, voiceRate: rate } = settings;
  const neural = settings.voiceEngine === "neural" && isNeuralVoiceAvailable(language);
  const context = neural ? new AudioContext() : null;
  let engine: VoiceEngine | null = null;
  let ended = false;
  let heard = false;

  const stop = () => {
    if (ended) return;
    ended = true;
    engine?.dispose();
    void context?.close().catch((error) => logSwallow("chat", error, "the audio context was already closed"));
    onEnd();
  };
  const onSpeakingChange = (speaking: boolean) => {
    if (speaking) heard = true;
    else if (heard) stop();
  };
  const say = (voice: VoiceEngine) => {
    if (ended) return voice.dispose();
    engine = voice;
    const fragments = speechFragments(text, language);
    if (fragments.length === 0) return stop();
    for (const fragment of fragments) voice.enqueue(fragment.text, fragment.boundary);
  };

  if (context) {
    createNeuralVoice(context, { language, voice: settings.neuralVoice, rate, onSpeakingChange })
      .then(say)
      .catch((error) => {
        logSwallow("chat", error, "reading aloud did not start");
        stop();
      });
  } else {
    say(createSystemVoice({ language, voice: settings.voiceName, rate, onSpeakingChange }));
  }
  return stop;
}

export function SpeechActions({ text, settings, t }: { text: string; settings: SpeechSettings; t: (key: string) => string }) {
  const [reading, setReading] = useState(false);
  const [progress, setProgress] = useState<number | null>(null);
  const [failed, setFailed] = useState(false);
  const stopReading = useRef<(() => void) | null>(null);
  const saving = useRef<AbortController | null>(null);

  useEffect(
    () => () => {
      stopReading.current?.();
      saving.current?.abort();
    },
    [],
  );

  const canSave = isNeuralVoiceAvailable(settings.language);
  const canRead = isSystemVoiceSupported() || (settings.voiceEngine === "neural" && canSave);

  const read = () => {
    if (reading) return stopReading.current?.();
    stopOthers?.();
    setReading(true);
    const stop = startReading(text, settings, () => setReading(false));
    stopReading.current = stop;
    stopOthers = stop;
  };

  const save = async () => {
    if (saving.current) return saving.current.abort();
    const controller = new AbortController();
    saving.current = controller;
    setFailed(false);
    setProgress(0);
    try {
      const fragments = speechFragments(text, settings.language);
      if (fragments.length === 0) return setFailed(true);
      const wav = await synthesizeWav(fragments, {
        voice: settings.neuralVoice,
        language: settings.language,
        rate: settings.voiceRate,
        signal: controller.signal,
        onProgress: setProgress,
      });
      const content = toBase64(wav);
      // Too long to hand over: said as a failure rather than sent to be refused.
      if (content.length > MAX_AUDIO_CHARS) return setFailed(true);
      await window.draggy?.exportChat({ defaultName: "draggy-audio.wav", content, ext: "wav" });
    } catch (error) {
      if (!controller.signal.aborted) {
        logSwallow("chat", error, "the audio was not saved");
        setFailed(true);
      }
    } finally {
      saving.current = null;
      setProgress(null);
    }
  };

  return (
    <>
      {canRead && (
        <IconButton name={reading ? "stop" : "waveform"} size="sm" label={t(reading ? "stopReading" : "readAloud")} onClick={read} />
      )}
      {canSave && (
        <IconButton
          name={progress === null ? "download-simple" : "stop"}
          size="sm"
          label={progress === null ? t("saveAudio") : t("cancelAudio")}
          onClick={() => void save()}
        />
      )}
      {(progress !== null || failed) && (
        <span role="status" className="text-[0.75rem] text-text-secondary tabular-nums">
          {progress !== null ? `${t("preparingAudio")} ${progress}%` : t("audioFailed")}
        </span>
      )}
    </>
  );
}
