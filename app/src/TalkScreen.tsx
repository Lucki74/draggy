import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { translations } from "./translations";
import { logSwallow } from "./logger";
import { listInstalledModels } from "./llama";
import { selectableModels } from "./modelKinds";
import { formatBytes } from "./formatBytes";
import Logo from "./Logo";
import { Button } from "./ui/Button";
import { Dialog } from "./ui/Dialog";
import { Icon } from "./ui/icons/Icon";
import { Embers } from "./ui/signature/Embers";
import { EMBER_BUDGET } from "./ui/signature/emberBudget";
import { Fuse } from "./ui/signature/Fuse";
import { HearthGlow } from "./ui/signature/HearthGlow";
import ErrorHelpButton from "./chat/ErrorHelpButton";
import TalkCaptions from "./voice/TalkCaptions";
import TalkControls from "./voice/TalkControls";
import VoicePackSetup from "./voice/VoicePackSetup";
import VoicePicker from "./voice/VoicePicker";
import { useVoicePack } from "./voice/useVoicePack";
import { hearthHeat, isMicBlocked } from "./voice/talkHeat";
import { useUnfinished } from "./reload/unfinished";
import { emptyConversationView, openConversation, planFor } from "./voice/conversation";
import { usesNativeVoice } from "./voice/nativeVoice";
import { NEURAL_VOICES, isNaturalVoiceStored, isNeuralVoiceAvailable, resolveLocalPhononVoice, resolveNeuralVoice } from "./voice/neuralVoice";
import { SUPERTONIC_BYTES } from "./voice/supertonic";
import { cloudVoiceEnded, LOCAL_VOICE } from "./voice/endedVoice";
import { isSystemVoiceSupported } from "./voice/systemVoice";
import { createEarconPlayer, type Earcon, type EarconPlayer } from "./voice/earcons";
import type { InstalledModel } from "./llama";
import type { Activity, Conversation, ConversationView, StartupStep, Utterance } from "./voice/conversation";
import type { AppSettings } from "./types";

/** Where this system lets an app use the microphone. */
function micBlockedKey(): string {
  const agent = typeof navigator === "undefined" ? "" : navigator.userAgent;
  if (/Windows/i.test(agent)) return "micBlockedWindows";
  return /Macintosh|Mac OS X/i.test(agent) ? "micBlockedMac" : "micBlockedLinux";
}

/** Talk: a spoken view of the current chat. It starts on arrival, files every finished turn into
 * the chat, and ending it goes back to that chat's transcript. */

interface TalkScreenProps {
  settings: AppSettings;
  /** The chat persona's instructions. */
  instructions?: string;
  /** The chat so far, read once when the conversation opens. */
  seed: { role: "user" | "assistant"; text: string }[];
  onTurn: (turn: Utterance) => void;
  /** Back to the chat, from End, Cancel or Show chat. */
  onLeave: () => void;
  /** Keeps a voice or an input mode picked while talking. */
  onUpdateSettings?: (patch: Partial<AppSettings>) => void;
}

type Failure = { kind: "mic" } | { kind: "error"; message: string } | null;


export default function TalkScreen({ settings: saved, instructions, seed, onTurn, onLeave, onUpdateSettings }: TalkScreenProps) {
  // A voice that has ended is not asked again: the conversation starts with the app's own and says why. One that is
  // already running when the day comes keeps its settings.
  const [voiceEnded] = useState(() => cloudVoiceEnded(saved));
  const moving = voiceEnded && cloudVoiceEnded(saved);
  const settings = useMemo(() => (moving ? { ...saved, ...LOCAL_VOICE } : saved), [saved, moving]);
  useEffect(() => {
    if (moving) onUpdateSettings?.(LOCAL_VOICE);
  }, [moving, onUpdateSettings]);

  const t = useCallback(
    (key: string) => translations[settings.language]?.[key] || translations["en"][key] || key,
    [settings.language],
  );

  const [view, setView] = useState<ConversationView>(() => ({ ...emptyConversationView(), stage: "starting" }));
  const [step, setStep] = useState<StartupStep>({ label: "", percent: 0, measured: false });
  useUnfinished("talk", view.stage === "live");
  const [failure, setFailure] = useState<Failure>(null);
  const [voiceError, setVoiceError] = useState("");
  const [history, setHistory] = useState(false);
  const [installed, setInstalled] = useState<InstalledModel[] | null>(null);

  const talkRef = useRef<Conversation | null>(null);
  /** Preparation can take a minute and the user may leave mid-way. The token says whether the
   * session that opens is still the one anyone asked for. */
  const attemptRef = useRef(0);
  const cancelRef = useRef<AbortController | null>(null);
  const seedRef = useRef(seed);
  const onTurnRef = useRef(onTurn);
  const viewRef = useRef(view);
  useEffect(() => {
    onTurnRef.current = onTurn;
    viewRef.current = view;
  });

  const live = view.stage === "live";
  const neuralPossible = isNeuralVoiceAvailable(settings.language);
  const useNeural = settings.voiceEngine !== "system" && neuralPossible;
  const rate = settings.voiceRate || 1;

  // ------------------------------------------------------------ housekeeping

  useEffect(() => {
    listInstalledModels()
      .then((models) => setInstalled(selectableModels(models)))
      .catch((error: unknown) => {
        logSwallow("talk", error, "installed models unreadable: none shown");
        setInstalled([]);
      });
  }, []);

  useEffect(
    () => () => {
      attemptRef.current++;
      cancelRef.current?.abort();
      talkRef.current?.stop();
    },
    [],
  );

  // ------------------------------------------------------------------ the plan

  const names = useMemo(() => (installed ?? []).map((entry) => entry.name), [installed]);

  const engine =
    settings.voiceEngine === "cloud" && settings.cloudProvider
      ? ("cloud" as const)
      : settings.voiceEngine === "system"
        ? ("system" as const)
        : ("neural" as const);
  const native = usesNativeVoice({ language: settings.language, engine });

  const config = useMemo(
    () => ({
      language: settings.language,
      preferredModel: settings.voiceModel,
      chatModel: settings.modelName,
      installed: names,
      engine,
      cloud: settings.cloudProvider
        ? { provider: settings.cloudProvider, voice: settings.cloudVoice, model: settings.cloudModel || undefined }
        : undefined,
      systemVoice: settings.voiceName,
      neuralVoice: native ? resolveLocalPhononVoice(settings.neuralVoice) : resolveNeuralVoice(settings.neuralVoice),
      inputMode: settings.voiceInputMode,
      rate,
      searchEnabled: settings.webMode !== "off",
      instructions,
      sounds: settings.voiceSounds !== false,
    }),
    [names, rate, settings, engine, native, instructions],
  );

  const plan = useMemo(() => planFor(config), [config]);

  // ------------------------------------------------------------ the voice pack

  const pack = useVoicePack(native);
  const needsPack = native && pack.status !== null && !pack.status.installed;
  const packUnread = native && pack.status === null && pack.error !== null;
  const packReady = !native || pack.status?.installed === true;

  // Leaving stops the download, as leaving stops everything else Talk was preparing.
  const stopDownload = useRef<(() => void) | null>(null);
  useEffect(() => {
    stopDownload.current = needsPack && pack.requestedHere ? pack.cancel : null;
  });
  useEffect(() => () => stopDownload.current?.(), []);

  // ------------------------------------------------------------------ actions

  const [askNatural, setAskNatural] = useState(false);

  const startWith = useCallback(async (allowNaturalDownload: boolean) => {
    const attempt = ++attemptRef.current;
    const cancel = new AbortController();
    cancelRef.current = cancel;

    setFailure(null);
    setView({ ...emptyConversationView(), stage: "starting", model: plan });

    try {
      const conversation = await openConversation(
        { ...config, allowNaturalDownload, signal: cancel.signal, history: seedRef.current },
        {
          // One that was left still closes behind the screen, and no longer says what it shows.
          onView: (next) => {
            if (attemptRef.current === attempt) setView(next);
          },
          onStep: setStep,
          onTurn: (turn) => onTurnRef.current(turn),
          onMicLost: () => {
            if (attemptRef.current !== attempt) return;
            attemptRef.current++;
            cancel.abort();
            talkRef.current?.stop();
            talkRef.current = null;
            setFailure({ kind: "error", message: t("micLost") });
            setView({ ...emptyConversationView(), stage: "failed" });
          },
          strings: {
            preparing: t("preparingVoice"),
            noModel: t("noModelSelected"),
            warmingUp: t("warmingUpModel"),
            loadingSpeechModel: t("loadingSpeechModel"),
            loadingNeuralVoice: t("loadingNeuralVoice"),
            lookingItUp: t("lookingItUp"),
            noVoiceOutput: t("voiceOutputUnavailable"),
          },
        },
      );

      // Somebody left, or started again, while this one was being prepared.
      if (attemptRef.current !== attempt) {
        conversation.stop();
        return;
      }
      talkRef.current = conversation;
    } catch (error) {
      const name = (error as { name?: unknown } | null)?.name;
      if (name === "AbortError" || attemptRef.current !== attempt) return;
      setFailure(
        isMicBlocked(error)
          ? { kind: "mic" }
          : { kind: "error", message: String((error as { message?: unknown } | null)?.message ?? error) },
      );
      setView({ ...emptyConversationView(), stage: "failed" });
    }
  }, [config, plan, t]);

  const start = useCallback(async () => {
    if (!native && engine === "neural" && isNeuralVoiceAvailable(settings.language)) {
      const stored = await isNaturalVoiceStored();
      if (!stored) {
        setAskNatural(true);
        return;
      }
    }
    await startWith(true);
  }, [native, engine, settings.language, startWith]);

  // Chimes are off unless the user turned them on; the context exists only while one may sound.
  const chimes = useRef<{ context: AudioContext; player: EarconPlayer } | null>(null);
  const chime = useCallback(
    (name: Earcon) => {
      if (!settings.interfaceSounds) return;
      if (!chimes.current) {
        const context = new AudioContext();
        chimes.current = { context, player: createEarconPlayer(context) };
      }
      chimes.current.player.play(name);
    },
    [settings.interfaceSounds],
  );
  useEffect(
    () => () => {
      const held = chimes.current;
      chimes.current = null;
      // The leaving chime is still sounding.
      setTimeout(() => {
        held?.player.dispose();
        void held?.context.close();
      }, 1000);
    },
    [],
  );

  const end = useCallback(() => {
    attemptRef.current++;
    cancelRef.current?.abort();
    talkRef.current?.stop();
    talkRef.current = null;
    chime("ended");
    onLeave();
  }, [onLeave, chime]);

  // On a Mac the app runs on behind a closed window, and nobody should be heard there.
  useEffect(() => window.draggy?.onWindowClosed?.(end), [end]);

  const toggleMute = useCallback(() => {
    chime(viewRef.current.muted ? "unmute" : "mute");
    talkRef.current?.setMuted(!viewRef.current.muted);
  }, [chime]);

  const pickVoice = useCallback(
    (voice: string) => {
      setVoiceError("");
      talkRef.current
        ?.setVoice(voice)
        .then(() => onUpdateSettings?.({ neuralVoice: voice }))
        .catch((error: unknown) => {
          logSwallow("talk", error, "the voice in use keeps speaking");
          setVoiceError(error instanceof Error ? error.message : String(error));
        });
    },
    [onUpdateSettings],
  );

  const togglePushToTalk = useCallback(() => {
    const voiceInputMode = viewRef.current.inputMode === "push-to-talk" ? "hands-free" : "push-to-talk";
    talkRef.current?.setInputMode(voiceInputMode);
    onUpdateSettings?.({ voiceInputMode });
  }, [onUpdateSettings]);

  const hold = useCallback((held: boolean) => talkRef.current?.setPushToTalk(held), []);

  const wasLive = useRef(false);
  useEffect(() => {
    if (view.stage === "live" && !wasLive.current) chime("ready");
    if (view.stage === "failed") chime("error");
    wasLive.current = view.stage === "live";
  }, [view.stage, chime]);

  // Talk starts on arrival, once it is known what is installed, so the chat model is found on disk, and
  // once the voice pack is there, which on a first visit is when its download ends.
  const ready = installed !== null && packReady;
  const startedRef = useRef(false);
  useEffect(() => {
    if (!ready || startedRef.current) return;
    startedRef.current = true;
    void start();
  }, [ready, start]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.ctrlKey || event.metaKey || event.altKey) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest?.("input, textarea, [contenteditable='true']")) return;

      if (event.key === "Escape") {
        event.preventDefault();
        end();
      } else if (event.key === " " && !target?.closest?.("button") && viewRef.current.stage === "live") {
        event.preventDefault();
        toggleMute();
      }
    };
    document.addEventListener("keydown", onKeyDown);
    return () => document.removeEventListener("keydown", onKeyDown);
  }, [end, toggleMute]);

  const pushToTalk = live && view.inputMode === "push-to-talk";
  useEffect(() => {
    if (!pushToTalk) return;
    // Space talks even after a click left the focus on a button, which Enter still presses.
    const isTalkKey = (event: KeyboardEvent) =>
      event.key === " " &&
      !event.ctrlKey && !event.metaKey && !event.altKey &&
      !(event.target as HTMLElement | null)?.closest?.("input, textarea, [contenteditable='true'], [role='menu']");
    const onDown = (event: KeyboardEvent) => {
      if (!isTalkKey(event)) return;
      event.preventDefault();
      event.stopPropagation();
      if (!event.repeat) hold(true);
    };
    const onUp = (event: KeyboardEvent) => {
      if (event.key !== " ") return;
      if (isTalkKey(event)) event.preventDefault();
      hold(false);
    };
    // The key's release goes to whichever window has the focus by then.
    const onBlur = () => hold(false);
    document.addEventListener("keydown", onDown, true);
    document.addEventListener("keyup", onUp, true);
    window.addEventListener("blur", onBlur);
    return () => {
      document.removeEventListener("keydown", onDown, true);
      document.removeEventListener("keyup", onUp, true);
      window.removeEventListener("blur", onBlur);
    };
  }, [pushToTalk, hold]);

  // -------------------------------------------------------------------- ember

  const heat = useCallback(() => {
    const current = viewRef.current;
    return hearthHeat(
      {
        live: current.stage === "live",
        // Between holds the microphone is not listened to, so the hearth must not follow it.
        muted: current.muted || (current.inputMode === "push-to-talk" && !current.pushToTalkHeld),
        activity: current.activity,
      },
      talkRef.current?.level() ?? 0,
      performance.now(),
    );
  }, []);
  const generating = live && view.activity !== "listening" && view.activity !== "hearing";

  // --------------------------------------------------------------------- text

  const statusLabel: Record<Activity, string> = {
    listening: t("voiceListening"),
    hearing: t("voiceHearing"),
    thinking: t("voiceThinking"),
    searching: t("voiceSearchingWeb"),
    speaking: t("voiceSpeaking"),
  };

  const preparing = view.stage === "starting" && !needsPack && !packUnread;

  const status =
    failure?.kind === "mic"
      ? t("micBlocked")
      : packUnread
        ? ""
      : view.stage === "starting"
        ? step.label || t("preparingVoice")
        : live
          ? view.muted
            ? t("micMuted")
            : pushToTalk && view.activity === "listening"
              ? t("pushToTalkIdle")
              : statusLabel[view.activity]
          : "";

  const voiceLabel = view.voice === "cloud"
    ? settings.cloudProvider
    : view.nativeVoice
    ? (view.activeVoice ?? "")
    : useNeural
    ? (NEURAL_VOICES.find((voice) => voice.id === resolveNeuralVoice(settings.neuralVoice))?.name ?? t("naturalVoice"))
    : settings.voiceName || t("systemVoice");
  const modelLabel = live ? view.model : plan;
  const unsupported = !isSystemVoiceSupported() && !neuralPossible;
  const errorText = packUnread
    ? pack.error || t("voicePackUnreadable")
    : failure?.kind === "error" ? failure.message : live ? view.error || voiceError : "";
  const cut = live ? view.lastInterrupted : null;
  const cutText = !cut
    ? ""
    : cut.spoken
      ? t("voiceCutAt").replace("{seconds}", cut.atS.toLocaleString(settings.language, { minimumFractionDigits: 1, maximumFractionDigits: 1 }))
      : t("voiceCutUnheard");

  // --------------------------------------------------------------------- view

  return (
    <div className="relative flex h-full flex-1 flex-col overflow-hidden bg-surface-canvas">
      <Embers
        heat={heat}
        budget={generating ? EMBER_BUDGET.generating : EMBER_BUDGET.idle}
        className="absolute inset-0 h-full w-full"
      />

      <main className="relative flex min-h-0 flex-1 flex-col items-center justify-center gap-6 px-6">
        <Logo className="h-24 w-24 text-text-primary" />

        {needsPack ? (
          <VoicePackSetup pack={pack} language={settings.language} t={t} onBack={end} />
        ) : (
          <p role="status" className="min-h-5 text-[0.875rem] leading-5 text-text-secondary">
            <span key={status} className="float-in inline-block">
              {status}
            </span>
          </p>
        )}

        {preparing && (
          <div className="w-full max-w-xs">
            <Fuse progress={step.measured ? step.percent / 100 : undefined} label={status} />
          </div>
        )}

        {live && <TalkCaptions turns={view.turns} draft={view.draft} history={history} t={t} />}

        {cutText && (
          <p className="float-in flex items-center gap-1.5 text-[0.75rem] leading-4 text-text-tertiary">
            <Icon name="pause" size={12} aria-hidden />
            <span>{cutText}</span>
          </p>
        )}

        {failure?.kind === "mic" && (
          <p className="max-w-md text-center text-[0.875rem] leading-6 text-text-secondary">
            {t(micBlockedKey())}
          </p>
        )}

        {errorText && (
          <p className="flex max-w-md items-start gap-2 text-[0.8125rem] leading-5 text-danger">
            <Icon name="warning-circle" size={16} className="mt-0.5 flex-shrink-0" />
            <span>{errorText}</span>
          </p>
        )}
        <ErrorHelpButton text={errorText} t={t} />

        {unsupported && !live && <p className="text-[0.8125rem] text-danger">{t("voiceOutputUnavailable")}</p>}

        {(view.stage === "failed" || packUnread) && (
          <Button variant="secondary" onClick={() => (packUnread ? pack.refresh() : void start())}>
            {t("retry")}
          </Button>
        )}
      </main>

      <footer className="relative flex flex-shrink-0 flex-col items-center gap-3 pb-8 pt-4">
        {live && view.nativeVoice && (view.availableVoices?.length ?? 0) > 0 && (
          <VoicePicker voices={view.availableVoices!} active={view.activeVoice ?? ""} label={t("voiceLabel")} onPick={pickVoice} />
        )}

        {needsPack ? null : preparing ? (
          // Preparing can mean a download of several gigabytes, so leaving is one click.
          <Button variant="secondary" onClick={end}>
            {t("cancel")}
          </Button>
        ) : (
          <TalkControls
            live={live}
            muted={view.muted}
            history={history}
            canSkip={live && view.activity === "speaking"}
            t={t}
            onMute={toggleMute}
            onEnd={end}
            onHistory={() => setHistory((value) => !value)}
            onSkip={() => talkRef.current?.skip()}
            onShowChat={end}
            pushToTalk={
              view.nativeVoice
                ? { active: pushToTalk, held: view.pushToTalkHeld === true, onToggle: togglePushToTalk, onHold: hold }
                : undefined
            }
          />
        )}

        {voiceEnded && (
          <p role="status" className="text-center text-[0.75rem] text-text-tertiary">
            {t("cloudVoiceEnded")}
          </p>
        )}

        {live && view.fallback && (
          <p role="status" className="text-center text-[0.75rem] text-text-tertiary">
            {t("voiceFellBack")} ({view.fallback})
          </p>
        )}

        {live && view.hearsItself && !pushToTalk && (
          <p role="status" className="text-center text-[0.75rem] text-text-tertiary">
            {t("voiceHearsItself")}
          </p>
        )}

        {/* Diagnostics: which model answers, which voice, and whether the neural detector and GPU
            synthesis loaded. */}
        {live && (
          <p className="flex flex-wrap items-center justify-center gap-x-2 text-[0.75rem] text-text-tertiary">
            <span>{modelLabel || t("noModelSelected")}</span>
            <span aria-hidden>·</span>
            <span>{voiceLabel}</span>
            {view.detector === "energy" && (
              <>
                <span aria-hidden>·</span>
                <span title={t("basicDetectorHint")}>{t("basicDetector")}</span>
              </>
            )}
            {view.voice === "cloud" && (
              <>
                <span aria-hidden>·</span>
                <span title={`${view.cloudChars} ${t("cloudChars")}`}>{t("cloudMarker")}</span>
              </>
            )}
            {view.device && (
              <>
                <span aria-hidden>·</span>
                <span>{view.device === "webgpu" ? "WebGPU" : "WASM"}</span>
              </>
            )}
            {view.replyMs !== null && (
              <>
                <span aria-hidden>·</span>
                <span
                  className="tabular-nums"
                  title={
                    view.stages
                      ? `${t("replyLatencyHint")}
${t("stageTranscribe")} ${view.stages.transcribeMs} ms · ${t("stageToken")} ${view.stages.firstTokenMs} ms · ${t("stageFragment")} ${view.stages.firstFragmentMs} ms · ${t("stageAudio")} ${view.stages.firstAudioMs} ms`
                      : t("replyLatencyHint")
                  }
                >
                  {view.replyMs} ms
                </span>
              </>
            )}
          </p>
        )}
      </footer>

      <HearthGlow lit={live && !view.muted} />
      {askNatural &&
        createPortal(
          <Dialog
            open
            onClose={() => {
              setAskNatural(false);
              void startWith(false);
            }}
            title={t("naturalVoiceAskTitle")}
            description={t("naturalVoiceAskBody").replace("{size}", formatBytes(SUPERTONIC_BYTES, settings.language))}
            closeLabel={t("closeDialog")}
            actions={
              <>
                <Button
                  variant="secondary"
                  onClick={() => {
                    setAskNatural(false);
                    void startWith(false);
                  }}
                >
                  {t("cancel")}
                </Button>
                <Button
                  onClick={() => {
                    setAskNatural(false);
                    void startWith(true);
                  }}
                >
                  {t("download")}
                </Button>
              </>
            }
          />,
          document.body,
        )}
    </div>
  );
}
