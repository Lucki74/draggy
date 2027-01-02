import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Button } from "../ui/Button";
import { Icon } from "../ui/icons/Icon";
import { useTranslator } from "../i18n";
import { languages } from "../translations";
import { engineInstallKey, isEngineInstallKey } from "../ai/engineErrors";
import { SETTINGS_KEY } from "../storage";
import { displayModelName } from "../llama";
import { MODE_KEY, type AppMode } from "../app/modes";
import { writeLocalStorage } from "../utils";
import { speechDevice, voiceParts, type SpeechDevice } from "../voice/voiceParts";
import { installedMatch, tierForEmbed } from "../embedModel";
import { adoptInstalled, fitsOnDisk, planFirstDownload, type FirstDownloadPlan } from "../boot/bootSequence";
import { getRecommendedImageModel } from "../images/imageRecommendations";
import type { AppSettings, BrowserDriverSetup, ModelLocationState, OnboardingPath, SandboxTierId, SystemSpecs } from "../types";
import { useProviders } from "../providers/useProviders";
import { canContinue, nextStep, previousStep, stepsFor, withoutOwnModel, type SetupPath, type StepId } from "./flow";
import { localeToLanguage } from "./locale";
import type { FirstDownload } from "./useFirstDownload";
import DownloadBar from "./DownloadBar";
import Welcome from "./steps/Welcome";
import Appearance from "./steps/Appearance";
import AiSource from "./steps/AiSource";
import LocalModel, { type ModelChoice } from "./steps/LocalModel";
import Provider from "./steps/Provider";
import Install, { type Part, type PartState } from "./steps/Install";
import Preferences, { type ExtraKind, type ExtraOffer } from "./steps/Preferences";
import { logSwallow, swallowed } from "../logger";
import Logo from "../Logo";
import type { IconName } from "../ui/icons/Icon";
import { ensureSandbox, refreshSandbox, sandboxTiers, tierInstead, useSandbox } from "../app/sandbox";
import { asSentence, sandboxFailureText } from "../settings/sandboxFailure";
import { sandboxTierName } from "../settings/sandboxTierText";
import { formatBytes } from "../formatBytes";
import { fill } from "./text";
import { browserDriverSetup, browserSandboxBlocked, refreshBrowserDriver, useBrowserDriver } from "../app/browserDriver";
import AgentSetupCard, { AgentBrowserUnavailableCard } from "../browser/AgentSetupCard";
import type { ExtraDownload } from "./useFirstDownload";
import { backendError } from "../backendErrors";

/** The sidebar's four sections, each over the steps it holds. */
const SECTIONS: { id: string; label: string; icon: IconName; steps: StepId[] }[] = [
  { id: "welcome", label: "onbNavWelcome", icon: "sparkle", steps: ["welcome", "appearance"] },
  { id: "brain", label: "onbNavBrain", icon: "brain", steps: ["source", "account", "local", "provider"] },
  { id: "extras", label: "onbNavExtras", icon: "puzzle-piece", steps: ["preferences", "browser"] },
  { id: "install", label: "onbNavInstall", icon: "download-simple", steps: ["ready"] },
];

const EXTRA_ICONS: Record<ExtraDownload["kind"], IconName> = { voice: "microphone", image: "image", model: "file-text" };

function phaseState(phase: string): PartState {
  return phase === "done" ? "ready" : phase === "error" ? "failed" : "working";
}

export interface SetupOutcome {
  path: OnboardingPath;
  /** A suggested first message, for the composer, not sent. */
  prompt?: string;
}

interface OnboardingProps {
  settings: AppSettings;
  onUpdateSettings: (patch: Partial<AppSettings>) => void;
  /** Held by the app, so a download started here carries on once the app has opened. */
  download: FirstDownload;
  /** The local path is recorded by the app once the model is on disk; Skip's is recorded here. */
  onFinish: (model: string, outcome: SetupOutcome) => void;
}

interface Surroundings {
  plan: FirstDownloadPlan;
  installed: string | null;
  installedFiles: string[];
  /** Files of the image models already installed, for spotting the image rung on disk. */
  imageFiles: string[];
  /** The macOS the image engine needs, when this Mac runs an older one. */
  imageNeedsMacos: number | null;
  modelsDir: string;
  /** Which recognizer weights Talk will load here, which sets the Voice download's size. */
  speechDevice: SpeechDevice;
  location: ModelLocationState | null;
}

/** The extra each kind downloads on this machine, as its own feature would size it on first use.
 * Voice is the recognizer and the Supertonic voice only: Talk answers with the chat model. */
function extraTiers(specs: SystemSpecs | null | undefined) {
  const vram = specs?.vram ?? 0;
  const image = getRecommendedImageModel(vram, { platform: specs?.platform, arch: specs?.arch, ram: specs?.ram, cpuModel: specs?.cpu });
  return {
    library: tierForEmbed(vram),
    image: { model: image.filename, reference: image.reference, label: image.label, downloadGB: image.sizeGB },
  };
}

const CODES = languages.map((language) => language.code);

/** Where models go. A user who never chose gets the recommended drive. */
async function defaultLocation(api: Window["draggy"]): Promise<ModelLocationState | null> {
  const bridge = api?.modelLocation;
  if (!bridge) return null;
  try {
    const state = await bridge.state();
    const best = state.candidates.find((drive) => drive.recommended);
    if (state.chosen || state.locked || !best || best.path === state.current) return state;
    const saved = await bridge.set(best.path);
    return saved.success ? await bridge.state() : state;
  } catch (error) {
    logSwallow("onboarding", error, "model location unknown: the default folder is kept");
    return null;
  }
}

/** The first-run setup, in the main window. Nothing downloads until the Local model step's Continue,
 * and Skip, on every screen, closes the setup with no model chosen. */
export default function Onboarding({ settings, onUpdateSettings, download, onFinish }: OnboardingProps) {
  const t = useTranslator(settings.language);
  const api = window.draggy;
  const [path, setPath] = useState<SetupPath>("local");
  const driver = useBrowserDriver();
  // Kept once seen, so a download that finishes on the step leaves the step, and the flow, as they were.
  const [browserSetup, setBrowserSetup] = useState<BrowserDriverSetup | null>(null);
  const setupNow = browserDriverSetup(driver.status);
  // The status can change to a blocked sandbox while the step shows; the step then says so.
  const blocked = browserSandboxBlocked(driver.status);
  if (setupNow && setupNow !== browserSetup) setBrowserSetup(setupNow);
  const steps = useMemo(() => stepsFor(path, browserSetup !== null), [path, browserSetup]);
  const providers = useProviders({ scanOnOpen: false });

  const [step, setStep] = useState<StepId>(steps[0]);
  const [surroundings, setSurroundings] = useState<Surroundings | null>(null);
  const [online, setOnline] = useState<boolean | null>(null);
  const [choice, setChoice] = useState<ModelChoice | null>(null);
  const [providerModel, setProviderModel] = useState<string | null>(null);
  const [mode, setMode] = useState<AppMode>(() => {
    try {
      return localStorage.getItem(MODE_KEY) === "code" ? "code" : "chat";
    } catch (error) {
      logSwallow("onboarding", error, "mode storage unreadable: starts in chat");
      return "chat";
    }
  });
  const [extrasChosen, setExtrasChosen] = useState<Record<ExtraKind, boolean>>({ voice: false, library: false, image: false });
  const sandbox = useSandbox();
  // Only where this computer can run one: an Intel Mac, an unsupported computer or a build with no bridge shows no switch.
  const sandboxOffered = Boolean(api?.sandbox) && sandbox.status.state !== "macos" && sandbox.status.state !== "unavailable";
  const [sandboxOn, setSandboxOn] = useState(true);
  // Core's choice until the user picks one: Standard once it is published, else the first published tier.
  const [pickedTier, setPickedTier] = useState<SandboxTierId | null>(null);
  const sandboxTier = pickedTier ?? sandbox.status.selectedTier ?? null;
  const [skipped, setSkipped] = useState<Set<string>>(() => new Set());
  // Read before the first save, so only a language never chosen is guessed from the system.
  const [firstVisit] = useState(() => {
    try {
      return localStorage.getItem(SETTINGS_KEY) === null;
    } catch (error) {
      logSwallow("onboarding", error, "settings storage unreadable: treated as a return visit");
      return false;
    }
  });
  const loadingRef = useRef<Promise<Surroundings> | null>(null);
  const stepRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    api?.onboarding?.start().catch(swallowed("onboarding", "the main process already logged this call"));
    void refreshSandbox();
    void refreshBrowserDriver();
    if (firstVisit && settings.language === "en") {
      const guessed = localeToLanguage(navigator.language, CODES);
      if (guessed !== "en") onUpdateSettings({ language: guessed });
    }
    // Once, on arrival: later language changes are the user's own.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const probeOnline = useCallback(() => {
    api
      ?.checkInternet?.()
      .then((result) => setOnline(Boolean(result)))
      .catch((error: unknown) => {
        logSwallow("onboarding", error, "internet probe failed: shown offline");
        setOnline(false);
      });
  }, [api]);

  /** Hardware, free space and any model already on disk: all local, asked once. */
  const loadSurroundings = useCallback(() => {
    if (!loadingRef.current) {
      loadingRef.current = (async () => {
        // Before the plan and the engine status, which both read the folder.
        const location = await defaultLocation(api);
        const [plan, installed, status, listing, images, device] = await Promise.all([
          planFirstDownload(api ?? {}),
          api ? adoptInstalled(api, settings.modelName) : Promise.resolve(null),
          api?.gguf?.status().catch(swallowed("onboarding", "the main process already logged this call", null)),
          api?.gguf?.listModels().catch(swallowed("onboarding", "installed models unknown: treated as none", [])),
          api?.sd?.status().catch(swallowed("onboarding", "the main process already logged this call", null)),
          speechDevice(),
        ]);
        const installedFiles = (listing ?? []).map((entry) => entry.filename);
        const imageFiles = (images?.models ?? [])
          .filter((entry) => entry.installed)
          .flatMap((entry) => entry.files.map((file) => file.filename));
        const loaded = { plan, installed, installedFiles, imageFiles, imageNeedsMacos: images?.needsMacos ?? null, modelsDir: status?.modelsDir ?? "", speechDevice: device, location };
        setSurroundings(loaded);
        setChoice(
          (current) =>
            current ??
            (installed
              ? { reference: installed, label: displayModelName(installed), fitsOnDisk: true, installed }
              : {
                  reference: plan.recommended.reference,
                  label: plan.recommended.label,
                  fitsOnDisk: plan.recommended.fitsOnDisk,
                  sizeBytes: plan.recommended.sizeBytes,
                }),
        );
        return loaded;
      })();
      // A failed look is asked again next time rather than cached.
      loadingRef.current.catch(() => {
        loadingRef.current = null;
      });
    }
    return loadingRef.current;
  }, [api, settings.modelName]);

  useEffect(() => {
    if (step !== "source" && step !== "local") return;
    loadSurroundings().catch(swallowed("onboarding", "the main process already logged this call"));
    if (online === null) probeOnline();
    // Loopback only, and only as the step opens (providers spec rule 4, decision 4).
    if (step === "source") void providers.scan();
    // The check runs when the step opens and on Retry, not on every render of it.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [step]);

  const [storeError, setStoreError] = useState<string | null>(null);
  /** Moves the folder, then redoes the disk arithmetic for the drive it is now on. */
  const storeOn = useCallback(
    async (path: string) => {
      const bridge = api?.modelLocation;
      if (!bridge) return;
      try {
        const saved = await bridge.set(path);
        setStoreError(saved.success || saved.error === "has-models" ? null : backendError(saved.error));
        const [location, plan] = await Promise.all([bridge.state(), planFirstDownload(api ?? {})]);
        setSurroundings((current) => {
          if (!current) return current;
          const updated = { ...current, location, plan, modelsDir: location.current };
          loadingRef.current = Promise.resolve(updated);
          return updated;
        });
        setChoice((current) =>
          current && !current.installed
            ? { ...current, fitsOnDisk: fitsOnDisk(plan.freeBytes, current.sizeBytes ?? 0) }
            : current,
        );
      } catch (error) {
        logSwallow("onboarding", error, "model folder unchanged");
        setStoreError(backendError(error));
      }
    },
    [api],
  );
  const browseStore = useCallback(async () => {
    try {
      const picked = await api?.modelLocation?.pick();
      if (picked?.success && picked.path) await storeOn(picked.path);
    } catch (error) {
      logSwallow("onboarding", error, "folder picker failed: model folder unchanged");
    }
  }, [api, storeOn]);

  // Settings remember a model by its file, which is only known once the download resolves.
  const finished = download.model.phase === "done" ? download.model.filename : undefined;
  useEffect(() => {
    if (finished && finished !== settings.modelName) onUpdateSettings({ modelName: finished });
  }, [finished, settings.modelName, onUpdateSettings]);

  const flowState = useMemo(
    () => ({
      path,
      online,
      choice,
      modelOnDisk: download.model.phase === "done",
      modelUnderWay: download.model.phase === "downloading" && Boolean(download.model.filename),
      engineReady: download.engine.phase === "done",
      engineUnderWay: download.engine.phase === "running",
      providerModel,
    }),
    [path, online, choice, download.model.phase, download.model.filename, download.engine.phase, providerModel],
  );
  const allowed = canContinue(step, flowState);
  const isFirst = step === steps[0];

  const voice = useMemo(
    () => surroundings && voiceParts(settings.language, surroundings.speechDevice, settings.neuralVoice),
    [surroundings, settings.language, settings.neuralVoice],
  );

  const offers = useMemo((): Record<ExtraKind, ExtraOffer | null> => {
    if (!surroundings || !voice) return { voice: null, library: null, image: null };
    const tiers = extraTiers(surroundings.plan.specs);
    const offer = (tier: { model: string; reference: string; label: string; downloadGB: number }): ExtraOffer => ({
      label: tier.label,
      sizeBytes: tier.downloadGB * 1e9,
      installed: Boolean(installedMatch(tier.model, surroundings.installedFiles)) || tier.reference === choice?.reference,
    });
    return {
      // Files already in the cache are served from it, so nothing tells this offer apart as installed.
      voice: { label: voice.label, sizeBytes: voice.parts.reduce((sum, part) => sum + part.bytes, 0), installed: false },
      library: offer(tiers.library),
      image: {
        ...offer(tiers.image),
        installed: surroundings.imageFiles.includes(tiers.image.model),
        unavailable: surroundings.imageNeedsMacos ? fill(t("imageNeedsMacos"), { version: String(surroundings.imageNeedsMacos) }) : undefined,
      },
    };
  }, [surroundings, voice, choice, t]);

  const chooseMode = useCallback((next: AppMode) => {
    setMode(next);
    writeLocalStorage(MODE_KEY, next);
  }, []);

  const next = useCallback(() => {
    if (!canContinue(step, flowState)) return;
    if (step === "local" && choice) download.chooseModel(choice.reference, choice.installed);
    // The engine still installs for the Library and voice; no model of Draggy's own is fetched.
    if ((step === "account" || step === "provider") && withoutOwnModel(path)) download.withoutModel();
    if (step === "preferences" && surroundings && voice) {
      for (const extra of download.extras) {
        if (extra.kind === "voice" && (!extrasChosen.voice || extra.reference !== voice.reference)) download.dropExtra(extra.reference);
      }
      if (extrasChosen.voice) download.queueExtra(voice.reference, voice.label, "voice", voice.parts);
      const tiers = extraTiers(surroundings.plan.specs);
      for (const kind of ["library", "image"] as const) {
        const tier = tiers[kind];
        if (extrasChosen[kind] && !offers[kind]?.installed) {
          download.queueExtra(tier.reference, tier.label, kind === "image" ? "image" : "model");
        }
        else download.dropExtra(tier.reference);
      }
      // The tier is saved first, so the download that follows is the one the user picked.
      if (sandboxOffered && sandboxOn) void ensureSandbox(false, sandboxTier ?? undefined);
    }
    setStep(nextStep(steps, step));
  }, [step, flowState, choice, download, path, steps, surroundings, voice, extrasChosen, offers, sandboxOffered, sandboxOn, sandboxTier]);

  const back = useCallback(() => setStep((current) => previousStep(steps, current)), [steps]);

  const finish = useCallback(
    async (path: OnboardingPath, model: string, prompt?: string) => {
      // A provider's model needs nothing on disk; the local and both paths are recorded once it lands.
      if (path === "skipped" || path === "provider") await api?.onboarding?.complete(path).catch(swallowed("onboarding", "the main process already logged this call"));
      onFinish(model, { path, prompt });
    },
    [api, onFinish],
  );

  // Skip chooses and downloads nothing: setup closes and the app opens with no model.
  const skip = useCallback(() => {
    download.cancelAll();
    void finish("skipped", "");
  }, [download, finish]);

  useEffect(() => {
    // On the heading: Enter from the choice before must not land on Sign in, which downloads and opens the browser.
    if (step === "account") {
      stepRef.current?.querySelector("h1")?.focus();
      return;
    }
    // Focus on Download would let Enter start a 200 MB download, so it stays on Continue.
    if (step === "browser") return;
    const timer = setTimeout(() => {
      const root = stepRef.current;
      const target =
        root?.querySelector<HTMLElement>('[role="radio"][aria-checked="true"]:not(:disabled)') ??
        root?.querySelector<HTMLElement>("button:not(:disabled), input, [tabindex]:not([tabindex='-1'])");
      target?.focus();
    }, 220);
    return () => clearTimeout(timer);
  }, [step]);

  const onKeyDown = (event: React.KeyboardEvent) => {
    const target = event.target as HTMLElement;
    if (event.key === "Enter") {
      // A radio or the page itself continues; any other control keeps its own Enter.
      const plain = target === event.currentTarget || target.getAttribute("role") === "radio";
      if (!plain || step === "ready") return;
      event.preventDefault();
      next();
    } else if (event.key === "Escape") {
      if (document.querySelector('[role="listbox"]') || isFirst) return;
      event.preventDefault();
      back();
    }
  };

  // Only a model of Draggy's own runs on the engine, so with another one chosen its failure holds nobody up.
  const engineFailed = download.engine.phase === "error";
  const engineLater = engineFailed && path !== "local";
  const engineReason = isEngineInstallKey(download.engine.error) ? download.engine.error : engineInstallKey(undefined);

  const parts: Part[] = [
    {
      id: "engine",
      label: t("onbPartEngine"),
      icon: "cpu" as const,
      state: engineLater ? "later" : phaseState(download.engine.phase),
      percent: download.engine.percent,
      error: engineFailed ? t(engineLater ? "onbEngineLater" : engineReason) : undefined,
      onRetry: download.retry,
    },
    ...(download.modelless
      ? []
      : [
          {
            id: "model",
            label: choice?.label ?? download.model.filename ?? t("model"),
            icon: "brain" as const,
            state: phaseState(download.model.phase),
            percent: download.model.percent,
            error: download.model.phase === "error" ? t("downloadFailed") : undefined,
            onRetry: download.retry,
          },
        ]),
    ...download.extras.map((extra): Part => ({
      id: extra.reference,
      label: extra.label,
      icon: EXTRA_ICONS[extra.kind],
      state: phaseState(extra.phase),
      percent: extra.percent,
      error: extra.phase === "error" ? t("downloadFailed") : undefined,
      onRetry: () => download.queueExtra(extra.reference, extra.label, extra.kind, extra.parts),
    })),
    ...(sandboxOffered && sandboxOn ? [sandboxPart()] : []),
  ].map((part) => (skipped.has(part.id) && part.state !== "ready" ? { ...part, state: "skipped" as const } : part));

  function sandboxPart(): Part {
    const status = sandbox.status.state;
    const base = { id: "sandbox", label: t("onbExtraSandbox"), icon: "shield-check" as const };
    if (status === "ready") return { ...base, state: "ready" };
    const busy = sandbox.installing || sandbox.checking || status === "loading";
    if (busy) {
      const { progress } = sandbox;
      if (!progress) return { ...base, state: "working" };
      // The unpack after the download reports nothing, so a full bar would look stuck for a minute.
      if (progress.received >= progress.total) return { ...base, state: "working", note: t("sandboxUnpacking") };
      return { ...base, state: "working", percent: (100 * progress.received) / progress.total };
    }
    const failure = sandboxFailureText(sandbox, t, settings.language);
    const smaller = tierInstead(sandbox);
    return {
      ...base,
      state: "failed",
      error: failure ? asSentence(failure) : t("onbSandboxFailed"),
      onRetry: () => void ensureSandbox(true),
      instead: smaller
        ? {
            label: fill(t("sandboxUseTier"), {
              tier: sandboxTierName(smaller.id, t),
              size: formatBytes(smaller.downloadBytes ?? 0, settings.language),
            }),
            onSelect: () => {
              setPickedTier(smaller.id);
              void ensureSandbox(false, smaller.id);
            },
          }
        : undefined,
    };
  }

  const open = () => {
    // With both, Draggy's own model could not answer without the engine, so the app opens on the provider's.
    if (withoutOwnModel(path) || engineLater) {
      if (providerModel) void finish("provider", providerModel);
    } else if (skipped.has("model") || !download.model.filename) void finish("skipped", "");
    else void finish(path, download.model.filename);
  };

  const currentIndex = steps.indexOf(step);
  return (
    <div
      className="flex h-full w-full overflow-hidden bg-surface-canvas text-text-primary outline-none"
      onKeyDown={onKeyDown}
      tabIndex={-1}
    >
      <aside className="hidden w-56 flex-shrink-0 flex-col gap-6 border-e border-rule bg-surface-base px-3 py-6 sm:flex">
        <div className="flex items-center gap-2 px-2">
          <Logo className="h-7 w-7 text-text-primary" />
          <span className="text-[0.9375rem] font-semibold">Draggy</span>
        </div>
        <nav aria-label={t("onbProgress")}>
          <ol className="space-y-0.5">
            {SECTIONS.map((section) => {
              const own = section.steps.filter((id) => steps.includes(id));
              const current = own.includes(step);
              const done = !current && own.every((id) => steps.indexOf(id) < currentIndex);
              return (
                <li
                  key={section.id}
                  aria-current={current ? "step" : undefined}
                  className={`flex items-center gap-2.5 rounded-sm px-2 py-2 text-[0.875rem] ${
                    current ? "bg-surface-raised text-text-primary" : done ? "text-text-secondary" : "text-text-tertiary"
                  }`}
                >
                  <Icon
                    name={done ? "check-circle" : section.icon}
                    filled={done}
                    size={18}
                    className={done ? "text-ok" : current ? "text-accent-ink" : ""}
                  />
                  {t(section.label)}
                </li>
              );
            })}
          </ol>
        </nav>
      </aside>

      <div className="flex min-w-0 flex-1 flex-col">
      <main className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden">
        <div key={step} ref={stepRef} className="fade-in mx-auto w-full max-w-[560px] px-6 py-8">
          {step === "welcome" && <Welcome t={t} />}
          {step === "appearance" && (
            <Appearance
              theme={settings.theme}
              accent={settings.accent}
              textSize={settings.textSize}
              language={settings.language}
              onTheme={(theme) => onUpdateSettings({ theme })}
              onAccent={(accent) => onUpdateSettings({ accent })}
              onTextSize={(textSize) => onUpdateSettings({ textSize })}
              onLanguage={(language) => onUpdateSettings({ language })}
              t={t}
            />
          )}
          {step === "source" && (
            <AiSource
              path={path}
              onPath={setPath}
              plan={surroundings?.plan ?? null}
              installed={surroundings?.installed ?? null}
              online={online}
              onRetryOnline={() => {
                setOnline(null);
                probeOnline();
              }}
              accounts={providers.catalog.filter((entry) => entry.kind === "account")}
              servers={providers.servers}
              language={settings.language}
              t={t}
            />
          )}
          {step === "local" && (
            <LocalModel
              plan={surroundings?.plan ?? null}
              installed={surroundings?.installed ?? null}
              online={online}
              onRetryOnline={() => {
                setOnline(null);
                probeOnline();
              }}
              choice={choice}
              onChoose={setChoice}
              store={
                surroundings?.location
                  ? {
                      state: surroundings.location,
                      busy: download.model.phase === "downloading" || download.model.phase === "done",
                      error: storeError,
                      onSelect: (path) => void storeOn(path),
                      onBrowse: () => void browseStore(),
                    }
                  : null
              }
              language={settings.language}
              t={t}
            />
          )}
          {step === "account" && <Provider accountsOnly providers={providers} model={providerModel} onModel={setProviderModel} t={t} />}
          {step === "provider" && <Provider providers={providers} model={providerModel} onModel={setProviderModel} t={t} />}
          {step === "preferences" && (
            <Preferences
              settings={settings}
              onUpdateSettings={onUpdateSettings}
              mode={mode}
              onMode={chooseMode}
              offers={offers}
              chosen={extrasChosen}
              onExtra={(kind, on) => setExtrasChosen((current) => ({ ...current, [kind]: on }))}
              sandbox={
                sandboxOffered
                  ? { on: sandboxOn, onChange: setSandboxOn, tier: sandboxTier, tiers: sandboxTiers(sandbox.status), onTier: setPickedTier }
                  : null
              }
              language={settings.language}
              t={t}
            />
          )}
          {step === "browser" && browserSetup && (
            <div className="flex justify-center">
              {blocked ? (
                <AgentBrowserUnavailableCard t={t} blocked={blocked} />
              ) : (
                <AgentSetupCard t={t} driver={driver} setup={browserSetup} onNotNow={next} />
              )}
            </div>
          )}
          {step === "ready" && (
            <Install parts={parts} onSkip={(id) => setSkipped((current) => new Set(current).add(id))} onOpen={open} t={t} />
          )}
        </div>
      </main>

      <footer className="flex-shrink-0">
        <div className="mx-auto flex w-full max-w-[560px] items-center gap-2 px-6 py-5">
          {!isFirst && (
            <Button variant="secondary" onClick={back} icon={<Icon name="arrow-left" size={14} />}>
              {t("onbBack")}
            </Button>
          )}
          <Button variant="ghost" onClick={skip} className="me-auto">
            {t("onbSkip")}
          </Button>
          {step !== "ready" && (
            // The next step's Continue sits in the same place, so the second click of a double click lands on it.
            <Button onClick={(event) => event.detail < 2 && next()} disabled={!allowed} className="min-w-28">
              {t("onbContinue")}
            </Button>
          )}
        </div>
        {step !== "ready" && <DownloadBar download={download} language={settings.language} t={t} />}
      </footer>
      </div>
    </div>
  );
}
