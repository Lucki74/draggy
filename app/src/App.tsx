import { useCallback, useEffect, useMemo, useState } from "react";
import StartupScreen from "./StartupScreen";
import Onboarding, { type SetupOutcome } from "./onboarding/Onboarding";
import { useFirstDownload } from "./onboarding/useFirstDownload";
import { MODE_KEY } from "./app/modes";
import { writeLocalStorage } from "./utils";
import AppShell from "./app/AppShell";
import { CommandTrustDialog } from "./chat/CommandTrustDialog";
import { useSettings } from "./app/settings";
import { SettingsSetAsideDialog } from "./settings/SetAsideNotice";
import { markOpenNoticeSeen, storageProblemText, type ChatStorageProblem } from "./app/useSessions";
import { Button, Dialog } from "./ui";
import { translations } from "./translations";
import { registerBuiltinTools } from "./tools/builtin";
import { registerFileTools } from "./tools/files";
import { registerPlanTools } from "./tools/plan";
import { registerSubagentTools } from "./tools/subagent";
import { registerResearchTools } from "./tools/research";
import { registerSkillTools } from "./tools/skills";
import { registerGitTools } from "./tools/git";
import { registerGithubTools } from "./tools/github";
import { registerMemoryTools } from "./tools/memory";
import { registerCommandTools } from "./tools/commands";
import { registerImageTools } from "./tools/image";
import { registerVideoTools } from "./tools/video";
import type { AppSettings } from "./types";
import { swallowed } from "./logger";
import { WindowFrame } from "./app/WindowControls";

registerBuiltinTools();
registerFileTools();
registerPlanTools();
registerSubagentTools();
registerResearchTools();
registerSkillTools();
registerGitTools();
registerGithubTools();
registerMemoryTools();
registerCommandTools();
registerImageTools();
registerVideoTools();

/** The composition root: which model is running, and therefore whether the user sees the startup
 * screen or the app. Everything else lives in `app/`. */
export default function App() {
  const isSplashMode = window.location.search.includes("splash=true");
  // Main loads the page this way only for a new install; finishing drops it, so a reload opens the app.
  const [onboarding, setOnboarding] = useState(() => window.location.search.includes("onboarding=true"));
  const [settings, setSettings, settingsLoaded, settingsProblem, dismissSettingsProblem, settingsUnread, openOnDefaults] = useSettings(isSplashMode, onboarding);

  // A rebuilt database that came back empty opens the setup, so what happened to the chats is said before it.
  const [setupNotice, setSetupNotice] = useState<ChatStorageProblem | null>(null);
  useEffect(() => {
    if (!onboarding) return;
    Promise.resolve(window.draggy?.db?.openNotice?.())
      .then((notice) => setSetupNotice(notice ?? null))
      .catch(swallowed("storage", "the app asks for the notice again once setup is done"));
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once, as the window opens on the setup
  }, []);

  // A cloud model opens the app as well: the Tauri app has no splash to hand it over.
  const [model, setModel] = useState<string | null>(isSplashMode ? null : settings.modelName);

  // The splash handed over to Settings, Providers: the app opens there, with no local model if need be.
  const [openSettingsOn, setOpenSettingsOn] = useState<"providers" | undefined>();

  // Settings that arrive from sqlite after the first paint (an empty localStorage) still name the model.
  const storedModel = isSplashMode ? "" : settings.modelName;
  if (!model && storedModel) setModel(storedModel);
  useEffect(() => {
    if (isSplashMode) return;
    return window.draggy?.onBootOpen?.((page) => {
      if (page === "providers") setOpenSettingsOn(page);
    });
  }, [isSplashMode]);

  useEffect(() => {
    if (isSplashMode) return;
    return window.draggy?.onBootModel((bootModel) => {
      setSettings((prev) =>
        prev.modelName === bootModel ? prev : { ...prev, modelName: bootModel },
      );
      setModel(bootModel);
    });
  }, [isSplashMode, setSettings]);

  const handleSplashReady = useCallback((selectedModel: string) => {
    window.draggy?.bootFinished(selectedModel);
  }, []);

  const handleUseProvider = useCallback(() => {
    window.draggy?.bootFinished("", "providers");
  }, []);

  const handleModelReady = useCallback(
    (selectedModel: string) => {
      setModel(selectedModel);
      setSettings((prev) =>
        prev.modelName === selectedModel
          ? prev
          : { ...prev, modelName: selectedModel },
      );
    },
    [setSettings],
  );

  const updateSettings = useCallback(
    (patch: Partial<AppSettings>) => setSettings((prev) => ({ ...prev, ...patch })),
    [setSettings],
  );

  // Held here rather than in the setup, so a download it started carries on once the app is open.
  const firstDownload = useFirstDownload(window.draggy);
  const [waitingFor, setWaitingFor] = useState<string | null>(null);
  const [landed, setLanded] = useState<string | null>(null);
  const [landingPath, setLandingPath] = useState<"local" | "both">("local");
  const [seedPrompt, setSeedPrompt] = useState<string | undefined>();
  const usable = firstDownload.model.phase === "done" && firstDownload.engine.phase === "done";

  // The model the app opened on has arrived: remembered, then recorded and warmed below.
  if (waitingFor && usable) {
    setLanded(waitingFor);
    setWaitingFor(null);
    setSettings((prev) => (prev.modelName === waitingFor ? prev : { ...prev, modelName: waitingFor }));
  }

  useEffect(() => {
    if (!landed) return;
    // Only now: a record written before the model was on disk would skip the setup after a quit.
    window.draggy?.onboarding?.complete(landingPath).catch(swallowed("app", "the main process already logged this call"));
  }, [landed, landingPath]);

  // The optional models join the app's own list once the model is in, never beside it. Voice files
  // and image models carry on in the setup's queue, which the app holds: the list would fetch an
  // image model a second time, into the chat folder.
  const takeOver = useMemo(
    () =>
      !onboarding && (firstDownload.model.phase === "done" || firstDownload.modelless)
        ? firstDownload.extras
            .filter((extra) => extra.kind === "model" && (extra.phase === "queued" || extra.phase === "downloading"))
            .map((extra) => extra.reference)
        : [],
    [onboarding, firstDownload.model.phase, firstDownload.modelless, firstDownload.extras],
  );

  const handleOnboardingFinish = useCallback(
    (selectedModel: string, outcome: SetupOutcome) => {
      window.history.replaceState(null, "", window.location.pathname);
      setOnboarding(false);
      // A suggested prompt is a chat one, so the app opens on Chat to show it.
      if (outcome.prompt) {
        writeLocalStorage(MODE_KEY, "chat");
        setSeedPrompt(outcome.prompt);
      }
      // Skip chooses nothing: the app opens with no model and the picker asks for one.
      if (outcome.path === "skipped" && !selectedModel) return;
      if (outcome.path === "skipped" || outcome.path === "provider") {
        handleModelReady(selectedModel);
        return;
      }
      setLandingPath(outcome.path === "both" ? "both" : "local");
      setModel(selectedModel);
      setWaitingFor(selectedModel);
    },
    [handleModelReady],
  );

  const text = (key: string) => translations[settings.language]?.[key] || translations.en[key] || key;

  if (onboarding) {
    const closeNotice = () => {
      markOpenNoticeSeen();
      setSetupNotice(null);
    };
    return (
      <WindowFrame language={settings.language}>
        {setupNotice ? (
          <Dialog
            open
            onClose={closeNotice}
            title={text("chatsSetAsideTitle")}
            closeLabel={text("closeDialog")}
            actions={<Button data-autofocus onClick={closeNotice}>{text("onbContinue")}</Button>}
          >
            <p className="text-[0.875rem] leading-5 wrap-anywhere text-text-secondary">{storageProblemText(setupNotice, text)}</p>
          </Dialog>
        ) : (
          <Onboarding
            settings={settings}
            onUpdateSettings={updateSettings}
            download={firstDownload}
            onFinish={handleOnboardingFinish}
          />
        )}
      </WindowFrame>
    );
  }

  if (isSplashMode) {
    return (
      <WindowFrame language={settings.language}>
        <div
          className="w-full h-full overflow-hidden flex"
          style={{ backgroundColor: "var(--bg-base)" }}
        >
          <StartupScreen
            modelName={settings.modelName}
            language={settings.language}
            onReady={handleSplashReady}
            onUseProvider={handleUseProvider}
          />
        </div>
      </WindowFrame>
    );
  }

  if (settingsUnread === "closed") {
    return (
      <WindowFrame language={settings.language}>
        <div role="alert" className="mx-auto flex h-full max-w-md flex-col items-start justify-center gap-4 px-6">
          <p className="text-[0.875rem] leading-5 text-text-secondary">{text("settingsNotRead")}</p>
          <Button variant="secondary" onClick={openOnDefaults}>{text("openOnDefaults")}</Button>
        </div>
      </WindowFrame>
    );
  }

  // Settings still on their way from sqlite hold the permission rules and hooks, so nothing opens before them.
  if (window.draggy && !settingsLoaded) {
    return (
      <div
        className="w-screen h-screen overflow-hidden flex items-center justify-center bg-[var(--bg-base)] text-[var(--text-main)]"
      />
    );
  }

  if (!model && !window.draggy) {
    return (
      <WindowFrame language={settings.language}>
        <div
          className="w-full h-full overflow-hidden flex"
          style={{ backgroundColor: "var(--bg-base)", color: "var(--text-main)" }}
        >
          <StartupScreen
            modelName={settings.modelName}
            language={settings.language}
            onReady={handleModelReady}
          />
        </div>
      </WindowFrame>
    );
  }

  return (
    <>
      <CommandTrustDialog t={text} />
      <SettingsSetAsideDialog t={text} />
      <AppShell
        model={model ?? ""}
        openSettingsOn={openSettingsOn}
        settings={settings}
        settingsUnread={settingsUnread !== null}
        onUpdateSettings={setSettings}
        settingsProblem={settingsProblem}
        onDismissSettingsProblem={dismissSettingsProblem}
        onSelectModel={handleModelReady}
        startDownloads={takeOver}
        arrivingModel={waitingFor ? firstDownload : undefined}
        engineInstall={!waitingFor && firstDownload.engine.phase === "running" ? firstDownload : undefined}
        seedPrompt={seedPrompt}
        onSeedUsed={() => setSeedPrompt(undefined)}
      />
    </>
  );
}
