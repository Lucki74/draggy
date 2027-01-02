import { useEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Button, Dialog, IconButton } from "../ui";
import { formatBytes } from "../formatBytes";
import { logSwallow } from "../logger";
import { createNeuralVoice, isNaturalVoiceStored, isNeuralVoiceAvailable } from "../voice/neuralVoice";
import { SUPERTONIC_BYTES } from "../voice/supertonic";
import { createSystemVoice, isSystemVoiceSupported } from "../voice/systemVoice";
import { AudioTooLong, speechFragments, synthesizeWav, toBase64 } from "../voice/readAloud";
import type { VoiceEngine } from "../voice/voiceEngine";
import type { AppSettings } from "../types";

export type SpeechSettings = Pick<AppSettings, "language" | "voiceEngine" | "voiceName" | "neuralVoice" | "voiceRate">;

/** The desktop side accepts 64 MiB of base64, which is this much audio. */
const MAX_AUDIO_BYTES = 48 * 1024 * 1024;

/** One voice at a time: starting a second reading ends the first. */
let stopOthers: (() => void) | null = null;

interface Reading {
  onLoading: (percent: number | null) => void;
  onFail: () => void;
  onEnd: () => void;
}

function startReading(text: string, settings: SpeechSettings, { onLoading, onFail, onEnd }: Reading): () => void {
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
    onLoading(null);
    engine = voice;
    const fragments = speechFragments(text, language);
    if (fragments.length === 0) return stop();
    for (const fragment of fragments) voice.enqueue(fragment.text, fragment.boundary);
  };

  if (context) {
    // WebKit can leave a new context suspended.
    void context.resume().catch((error) => logSwallow("chat", error, "the audio output did not start"));
    createNeuralVoice(context, {
      language,
      voice: settings.neuralVoice,
      rate,
      onSpeakingChange,
      onProgress: ({ percent }) => {
        if (!ended) onLoading(Math.round(percent));
      },
    })
      .then(say)
      .catch((error) => {
        logSwallow("chat", error, "reading aloud did not start");
        if (!ended) onFail();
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
  const [loading, setLoading] = useState<number | null>(null);
  const [failure, setFailure] = useState<"readFailed" | "audioFailed" | "audioTooLong" | null>(null);
  const stopReading = useRef<(() => void) | null>(null);
  const saving = useRef<AbortController | null>(null);

  /** What runs once the user agrees to the voice download. */
  const [agreed, setAgreed] = useState<(() => void) | null>(null);
  const gone = useRef(false);

  useEffect(() => {
    gone.current = false;
  }, []);

  useEffect(
    () => () => {
      gone.current = true;
      stopReading.current?.();
      saving.current?.abort();
    },
    [],
  );

  const canSave = isNeuralVoiceAvailable(settings.language);
  const canRead = isSystemVoiceSupported() || (settings.voiceEngine === "neural" && canSave);

  const read = () => {
    if (reading) return stopReading.current?.();
    if (settings.voiceEngine === "neural" && canSave) void withNaturalVoice(startNow);
    else startNow();
  };

  const startNow = () => {
    stopOthers?.();
    setReading(true);
    setFailure(null);
    const stop = startReading(text, settings, {
      onLoading: setLoading,
      onFail: () => setFailure("readFailed"),
      onEnd: () => {
        setReading(false);
        setLoading(null);
      },
    });
    stopReading.current = stop;
    stopOthers = stop;
  };

  /** The natural voice is never downloaded without a yes. */
  const withNaturalVoice = async (action: () => void) => {
    const stored = await isNaturalVoiceStored();
    if (gone.current) return;
    if (stored) action();
    else setAgreed(() => action);
  };

  const toggleSave = () => {
    if (saving.current) saving.current.abort();
    else void withNaturalVoice(() => void save());
  };

  const save = async () => {
    if (saving.current) return;
    const controller = new AbortController();
    saving.current = controller;
    setFailure(null);
    setProgress(0);
    try {
      const fragments = speechFragments(text, settings.language);
      if (fragments.length === 0) return setFailure("audioFailed");
      const wav = await synthesizeWav(fragments, {
        voice: settings.neuralVoice,
        language: settings.language,
        rate: settings.voiceRate,
        signal: controller.signal,
        maxBytes: MAX_AUDIO_BYTES,
        onLoading: setLoading,
        onProgress: (percent) => {
          setLoading(null);
          setProgress(percent);
        },
      });
      await window.draggy?.exportChat({ defaultName: "draggy-audio.wav", content: toBase64(wav), ext: "wav" });
    } catch (error) {
      if (!controller.signal.aborted) {
        logSwallow("chat", error, "the audio was not saved");
        setFailure(error instanceof AudioTooLong ? "audioTooLong" : "audioFailed");
      }
    } finally {
      saving.current = null;
      setProgress(null);
      setLoading(null);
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
          onClick={toggleSave}
        />
      )}
      {(loading !== null || progress !== null || failure) && (
        <span role="status" className="text-[0.75rem] text-text-secondary tabular-nums">
          {loading !== null
            ? `${t("loadingVoice")} ${loading}%`
            : progress !== null
              ? `${t("preparingAudio")} ${progress}%`
              : failure && t(failure)}
        </span>
      )}
      {agreed &&
        createPortal(
          <Dialog
            open
            onClose={() => setAgreed(null)}
            title={t("naturalVoiceAskTitle")}
            description={t("naturalVoiceAskBody").replace("{size}", formatBytes(SUPERTONIC_BYTES, settings.language))}
            closeLabel={t("closeDialog")}
            actions={
              <>
                <Button variant="secondary" onClick={() => setAgreed(null)}>
                  {t("cancel")}
                </Button>
                <Button
                  onClick={() => {
                    setAgreed(null);
                    agreed();
                  }}
                >
                  {t("download")}
                </Button>
              </>
            }
          />,
          document.body,
        )}
    </>
  );
}
