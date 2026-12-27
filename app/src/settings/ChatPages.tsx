import { useEffect, useRef, useState } from "react";
import { Badge, Block, Button, ConfirmDialog, Group, Page, Row, Segmented, Select, Toggle } from "./Controls";
import { Icon } from "../ui/icons/Icon";
import { SegmentedControl } from "../ui/SegmentedControl";
import InstructionsEditor from "./InstructionsEditor";
import LibraryPanel from "./LibraryPanel";
import KnowledgeStackPanel from "./KnowledgeStackPanel";
import { selectableModels } from "../modelKinds";
import { useProviderGroups, withProviderModels } from "../providers/modelOptions";
import { effortOptions, newChatStartOptions, webOptions } from "./pages";
import { allowedEfforts } from "../ai/effort";
import { usesNativeVoice } from "../voice/nativeVoice";
import { LOCAL_PHONON_VOICES, NEURAL_VOICES, isNeuralVoiceAvailable, resolveLocalPhononVoice, resolveNeuralVoice } from "../voice/neuralVoice";
import { previewLocalVoice, previewVoice } from "../voice/preview";
import { useVoicePack, voicePackProgress, type VoicePack } from "../voice/useVoicePack";
import { isSystemVoiceSupported, listVoices } from "../voice/systemVoice";
import { DEFAULT_WORKSPACE_ID } from "../workspaces";
import { formatBytes } from "../formatBytes";
import { modelKey, modelOptions, resolveChoice, splitModelKey, voiceOptions, type CloudProvider } from "./cloudChoice";
import type { ModelManager } from "./useModelManager";
import type { AppSettings } from "../types";
import { logSwallow, swallowed } from "../logger";
import {
  BROWSER_DRIVER_FAILURE_KEYS,
  browserDriverMegabytes,
  cancelBrowserDriver,
  installBrowserDriver,
  refreshBrowserDriver,
  removeBrowserDriver,
  useBrowserDriver,
} from "../app/browserDriver";
import { AgentBrowserFacts } from "../browser/AgentSetupCard";

type Translate = (key: string) => string;

/** Sites the user chose "always allow" for, listed so they can be taken back. */
function TrustedSites({ t }: { t: Translate }) {
  const [sites, setSites] = useState<string[]>([]);
  useEffect(() => {
    window.draggy?.browserAgent
      ?.trustedSites()
      .then(setSites)
      .catch(swallowed("settings", "the main process already logged this call"));
  }, []);
  if (!sites.length) return null;
  return (
    <Row label={t("browserTrustedSites")} description={t("browserTrustedSitesHint")}>
      <div className="flex flex-col items-start gap-1">
        {sites.map((origin) => (
          <div key={origin} className="flex items-center gap-2 text-[0.75rem]">
            <span className="truncate">{origin}</span>
            <Button
              onClick={() => {
                // The row goes only once the site is really forgotten, so a failed revoke stays visible.
                window.draggy?.browserAgent
                  .revokeSite(origin)
                  .then(() => setSites((list) => list.filter((o) => o !== origin)))
                  .catch(swallowed("settings", "the main process already logged this call"));
              }}
            >
              {t("browserTrustedRemove")}
            </Button>
          </div>
        ))}
      </div>
    </Row>
  );
}

/** Chrome for Testing for the agent's browser tools on macOS and Linux. Windows drives WebView2, so it has no row. */
export function AgentBrowserRow({ t }: { t: Translate }) {
  const { status, installing, progress, failure } = useBrowserDriver();
  const [asking, setAsking] = useState<"install" | "remove" | null>(null);
  useEffect(() => void refreshBrowserDriver(), []);
  if (status.state === "loading" || (status.state === "ready" && status.engine === "webview2")) return null;

  let description: string;
  let action: React.ReactNode = null;
  if (installing || status.state === "installing") {
    const percent = progress && progress.total > 0 ? Math.floor((progress.received / progress.total) * 100) : 0;
    description = t(progress?.phase === "extract" ? "agentBrowserUnpacking" : "agentBrowserDownloading").replace("{percent}", String(percent));
    action = <Button onClick={() => void cancelBrowserDriver()}>{t("cancel")}</Button>;
  } else if (status.state === "ready") {
    description = `Chrome for Testing ${status.version ?? ""}`.trim();
    action = (
      <div className="flex items-center gap-2">
        <Badge>{t("agentBrowserReady")}</Badge>
        <Button onClick={() => setAsking("remove")}>{t("remove")}</Button>
      </div>
    );
  } else if (status.state === "missing") {
    description = failure ? t(BROWSER_DRIVER_FAILURE_KEYS[failure]) : t("agentBrowserMissing").replace("{size}", browserDriverMegabytes(status.bytes));
    action = <Button onClick={() => setAsking("install")}>{t(failure ? "browserRetry" : "agentBrowserSetUp")}</Button>;
  } else if (status.reason === "sandbox") {
    description = t("agentBrowserNoSandbox");
    if (status.installed) action = <Button onClick={() => setAsking("remove")}>{t("remove")}</Button>;
  } else {
    description = t("agentBrowserUnavailable");
  }

  return (
    <>
      <Row label={t("agentBrowser")} description={description}>
        {action}
      </Row>
      {asking === "install" && status.state === "missing" && (
        <ConfirmDialog
          title={t("agentBrowserConfirmTitle")}
          body={t("browserSetupIntro")}
          confirmLabel={t("agentBrowserDownload")}
          cancelLabel={t("cancel")}
          tone="primary"
          onConfirm={() => {
            setAsking(null);
            void installBrowserDriver();
          }}
          onCancel={() => setAsking(null)}
        >
          <AgentBrowserFacts t={t} setup={status} />
        </ConfirmDialog>
      )}
      {asking === "remove" && (
        <ConfirmDialog
          title={t("agentBrowserRemoveTitle")}
          body={t("agentBrowserRemoveBody")}
          confirmLabel={t("remove")}
          cancelLabel={t("cancel")}
          onConfirm={() => {
            setAsking(null);
            void removeBrowserDriver();
          }}
          onCancel={() => setAsking(null)}
        />
      )}
    </>
  );
}

interface ChatPageProps {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  manager: ModelManager;
  t: Translate;
}

/** The Chat pages. Everything here reads and writes Chat's own settings and Chat's own workspace,
 * so nothing on them reaches a project. */

export function ChatPreferencesPage({
  settings,
  onUpdate,
  manager,
  chatModel,
  onSelectChatModel,
  t,
}: ChatPageProps & { chatModel: string; onSelectChatModel: (name: string) => void }) {
  const providerGroups = useProviderGroups();
  // Hidden where the agent browser cannot run, as the sandbox settings are on an Intel Mac.
  const { status: browserStatus } = useBrowserDriver();
  return (
    <Page title={t("preferences")}>
      <Group>
        <Row label={t("model")}>
          <Select
            label={t("model")}
            value={chatModel}
            options={withProviderModels(
              selectableModels(manager.installed).map((entry) => ({
                id: entry.name,
                label: entry.name,
                model: entry.name,
                hint: entry.parameterSize,
              })),
              providerGroups,
              t("draggyEngine"),
            )}
            onChange={onSelectChatModel}
          />
        </Row>
        <Row label={t("effort")}>
          <Segmented
            label={t("effort")}
            value={settings.defaultEffort}
            options={effortOptions(t, allowedEfforts("chat", settings.allowMaxInChat))}
            onChange={(defaultEffort) => onUpdate({ defaultEffort, effort: defaultEffort })}
          />
        </Row>
        <Row label={t("allowMaxInChat")} description={t("allowMaxInChatHint")}>
          <Toggle label={t("allowMaxInChat")} checked={settings.allowMaxInChat} onChange={(allowMaxInChat) => onUpdate({ allowMaxInChat })} />
        </Row>
        <Row label={t("newChatStart")} description={t("newChatStartHint")}>
          <Segmented
            label={t("newChatStart")}
            value={settings.newChatStart}
            options={newChatStartOptions(t)}
            onChange={(newChatStart) => onUpdate({ newChatStart })}
          />
        </Row>
        <Row label={t("webAccess")}>
          <Segmented
            label={t("webAccess")}
            value={settings.webMode}
            options={webOptions(t)}
            onChange={(webMode) => onUpdate({ webMode })}
          />
        </Row>
        <AgentBrowserRow t={t} />
        {browserStatus.state !== "unavailable" && (
          <Row label={t("browserActions")} description={t("browserActionsHint")}>
            <Toggle label={t("browserActions")} checked={settings.browserActions !== false} onChange={(browserActions) => onUpdate({ browserActions })} />
          </Row>
        )}
        <TrustedSites t={t} />
      </Group>

      <Group title={t("customInstructions")}>
        <Block>
          <InstructionsEditor
            instructions={settings.customInstructions}
            onChange={(customInstructions) => onUpdate({ customInstructions })}
            t={t}
          />
        </Block>
      </Group>

    </Page>
  );
}

const VOICE_SPEEDS = [0.9, 1, 1.1, 1.25];

interface CloudState {
  providers: CloudProvider[];
  consent: Record<string, string[]>;
  refresh: () => void;
}

/** The providers a cloud voice can use and whether the user has agreed to each. Only loaded while the
 * cloud tier is chosen. */
function useCloudProviders(active: boolean): CloudState {
  const [state, setState] = useState<Omit<CloudState, "refresh">>({ providers: [], consent: {} });
  const [tick, setTick] = useState(0);
  useEffect(() => {
    if (!active) return;
    let live = true;
    window.draggy?.tts
      ?.providers()
      .then((answer) => live && setState(answer))
      .catch((error: unknown) => {
        logSwallow("settings", error, "voice providers failed to load: shows none");
        return live && setState({ providers: [], consent: {} });
      });
    return () => {
      live = false;
    };
  }, [active, tick]);
  return { ...state, refresh: () => setTick((value) => value + 1) };
}

function CloudVoiceRows({
  settings,
  onUpdate,
  state,
  t,
}: Pick<ChatPageProps, "settings" | "onUpdate" | "t"> & { state: CloudState }) {
  const choice = resolveChoice(state.providers, {
    provider: settings.cloudProvider,
    model: settings.cloudModel,
    voice: settings.cloudVoice,
  });
  // A saved choice that no longer resolves (a removed key, a legacy voice name) is rewritten to what is used.
  // Nothing is rewritten while no provider can speak, so a list still loading cannot wipe the saved choice.
  useEffect(() => {
    if (!choice.provider) return;
    if (
      choice.provider !== settings.cloudProvider ||
      choice.model !== settings.cloudModel ||
      choice.voice !== settings.cloudVoice
    ) {
      onUpdate({ cloudProvider: choice.provider, cloudModel: choice.model, cloudVoice: choice.voice });
    }
  }, [choice.provider, choice.model, choice.voice, settings.cloudProvider, settings.cloudModel, settings.cloudVoice, onUpdate]);

  if (!choice.provider) {
    return (
      <Row label={t("cloudVoiceModel")}>
        <span className="text-[0.75rem] text-text-tertiary">{t("cloudNoProviders")}</span>
      </Row>
    );
  }
  const allowed = state.consent[choice.provider]?.includes("text") ?? false;
  const setConsent = (grant: boolean) => {
    const call = grant
      ? window.draggy?.tts?.grantConsent(choice.provider)
      : window.draggy?.tts?.revokeConsent(choice.provider);
    void call?.then(state.refresh);
  };

  return (
    <>
      <Row label={t("cloudVoiceModel")}>
        <Select
          label={t("cloudVoiceModel")}
          value={modelKey(choice.provider, choice.model)}
          options={modelOptions(state.providers)}
          onChange={(key) => {
            const next = splitModelKey(key);
            onUpdate({ cloudProvider: next.provider, cloudModel: next.model, cloudVoice: "" });
          }}
        />
      </Row>
      <Row label={t("cloudVoiceName")}>
        <Select
          label={t("cloudVoiceName")}
          value={choice.voice}
          options={voiceOptions(state.providers, choice, t("automatic"))}
          onChange={(cloudVoice) => onUpdate({ cloudVoice })}
        />
      </Row>
      <Block>
        <p className="text-[0.75rem] leading-5 text-text-secondary">{t("cloudConsentText")}</p>
        <div className="mt-2 flex items-center gap-3">
          {allowed ? (
            <>
              <span className="text-[0.75rem] text-text-tertiary">{t("cloudConsentAllowed")}</span>
              <Button onClick={() => setConsent(false)}>{t("cloudConsentRevoke")}</Button>
            </>
          ) : (
            <Button onClick={() => setConsent(true)}>{t("cloudConsentGrant")}</Button>
          )}
        </div>
      </Block>
    </>
  );
}

/** The local voice pack: ready, on its way, or a button that fetches it. */
function VoicePackRow({ pack, language, t }: { pack: VoicePack; language: string; t: Translate }) {
  if (pack.downloading) {
    return (
      <Row label={t("voicePack")} description={voicePackProgress(pack, t)}>
        <Button onClick={pack.cancel}>{t("cancel")}</Button>
      </Row>
    );
  }
  if (!pack.status) {
    if (pack.error === null) return null;
    return (
      <Row label={t("voicePack")} description={pack.error || t("voicePackUnreadable")}>
        <Button onClick={pack.refresh}>{t("retry")}</Button>
      </Row>
    );
  }
  if (pack.status.installed) {
    return (
      <Row label={t("voicePack")} description={t("voicePackHint")}>
        <Badge>{t("voicePackReady").replace("{count}", String(pack.status.voices.length || LOCAL_PHONON_VOICES.length))}</Badge>
      </Row>
    );
  }
  const size = formatBytes(pack.status.totalBytes, language);
  return (
    <Row
      label={t("voicePack")}
      description={pack.error !== null ? pack.error || t("downloadFailed") : `${t("voicePackHint")} ${size}`.trim()}
    >
      <Button onClick={pack.download}>{t("download")}</Button>
    </Row>
  );
}

export function TalkPage({ settings, onUpdate, manager, t }: ChatPageProps) {
  const [systemVoices, setSystemVoices] = useState<SpeechSynthesisVoice[]>([]);
  const [preview, setPreview] = useState<"idle" | "loading" | "playing">("idle");
  const [previewError, setPreviewError] = useState<string | null>(null);
  const stopPreview = useRef<(() => void) | null>(null);

  useEffect(() => () => stopPreview.current?.(), []);

  const neuralPossible = isNeuralVoiceAvailable(settings.language);
  const cloud = settings.voiceEngine === "cloud";
  const neural = settings.voiceEngine === "neural" && neuralPossible;
  const native = usesNativeVoice({ language: settings.language, engine: settings.voiceEngine });
  const pack = useVoicePack(native);

  const togglePreview = () => {
    if (preview !== "idle") {
      stopPreview.current?.();
      return;
    }
    setPreview("loading");
    setPreviewError(null);
    const shared = {
      rate: settings.voiceRate || 1,
      text: t("voiceSample"),
      onPlaying: () => setPreview("playing"),
      onDone: () => {
        stopPreview.current = null;
        setPreview("idle");
      },
      onError: setPreviewError,
    };
    stopPreview.current = native
      ? previewLocalVoice({ ...shared, voice: resolveLocalPhononVoice(settings.neuralVoice) })
      : previewVoice({ ...shared, voice: resolveNeuralVoice(settings.neuralVoice), language: settings.language });
  };

  useEffect(() => {
    if (!isSystemVoiceSupported()) return;
    const refresh = () => setSystemVoices(listVoices(settings.language));
    refresh();
    speechSynthesis.addEventListener("voiceschanged", refresh);
    return () => speechSynthesis.removeEventListener("voiceschanged", refresh);
  }, [settings.language]);

  const cloudProviders = useCloudProviders(cloud);
  const rate = settings.voiceRate || 1;

  const voices = native
    ? LOCAL_PHONON_VOICES.map((voice) => ({ id: voice, label: voice }))
    : neural
    ? NEURAL_VOICES.map((voice) => ({
        id: voice.id,
        label: voice.name,
        hint: voice.gender,
      }))
    : systemVoices.map((voice) => ({ id: voice.name, label: voice.name, hint: voice.lang }));

  return (
    <Page title={t("talk")}>
      <Group>
        <Row label={t("talkModel")}>
          <Select
            label={t("talkModel")}
            value={settings.voiceModel}
            options={[
              { id: "", label: t("sameAsActiveModel") },
              ...selectableModels(manager.installed).map((entry) => ({
                id: entry.name,
                label: entry.name,
                model: entry.name,
              })),
            ]}
            onChange={(voiceModel) => onUpdate({ voiceModel })}
          />
        </Row>
      </Group>

      <Group title={t("voiceLabel")}>
        <Row label={t("voiceEngine")}>
          <SegmentedControl
            ariaLabel={t("voiceEngine")}
            value={cloud ? "cloud" : neural ? "neural" : "system"}
            options={[
              { value: "system", label: t("systemVoice") },
              {
                value: "neural",
                label: t("naturalVoice"),
                icon: <Icon name="sparkle" size={12} />,
                disabled: !neuralPossible,
                title: neuralPossible ? undefined : t("naturalVoiceUnavailable"),
              },
              ...(window.draggy?.tts ? [{ value: "cloud", label: t("voiceCloud"), icon: <Icon name="cloud" size={12} /> }] : []),
            ]}
            onChange={(voiceEngine) => onUpdate({ voiceEngine: voiceEngine as AppSettings["voiceEngine"] })}
          />
        </Row>
        {cloud && <CloudVoiceRows settings={settings} onUpdate={onUpdate} state={cloudProviders} t={t} />}
        {native && <VoicePackRow pack={pack} language={settings.language} t={t} />}
        {!cloud && (
        <Row label={t("voiceLabel")}>
          <Select
            label={t("voiceLabel")}
            value={
              native
                ? resolveLocalPhononVoice(settings.neuralVoice)
                : neural
                  ? resolveNeuralVoice(settings.neuralVoice)
                  : settings.voiceName
            }
            options={voices}
            placeholder={t("automatic")}
            onChange={(id) => onUpdate(neural ? { neuralVoice: id } : { voiceName: id })}
          />
        </Row>
        )}
        {neural && (
          <Row
            label={t("voicePreview")}
            description={
              <span role="status">
                {preview === "loading" && t("voicePreviewLoading")}
                {preview === "playing" && t("voicePreviewPlaying")}
                {preview === "idle" && previewError !== null && (previewError || t("voicePreviewFailed"))}
              </span>
            }
          >
            <Button onClick={togglePreview} disabled={native && !pack.status?.installed}>{preview === "idle" ? t("voicePreviewPlay") : t("voicePreviewStop")}</Button>
          </Row>
        )}
        {native ? (
          <Row label={t("voiceInputMode")} description={t("voiceInputModeHint")}>
            <Segmented
              label={t("voiceInputMode")}
              value={settings.voiceInputMode ?? "hands-free"}
              options={[
                { id: "hands-free", label: t("handsFree") },
                { id: "push-to-talk", label: t("pushToTalk") },
              ]}
              onChange={(voiceInputMode) => onUpdate({ voiceInputMode })}
            />
          </Row>
        ) : (
          // The local voices perform no breaths or laughs, so there is nothing to switch.
          <Row label={t("voiceSounds")}>
            <Toggle
              label={t("voiceSounds")}
              checked={settings.voiceSounds !== false}
              onChange={(voiceSounds) => onUpdate({ voiceSounds })}
            />
          </Row>
        )}
        <Row label={t("interfaceSounds")}>
          <Toggle
            label={t("interfaceSounds")}
            checked={settings.interfaceSounds === true}
            onChange={(interfaceSounds) => onUpdate({ interfaceSounds })}
          />
        </Row>
        <Row label={t("speed")}>
          <Segmented
            label={t("speed")}
            value={String(VOICE_SPEEDS.find((speed) => Math.abs(rate - speed) < 0.01) ?? 1)}
            options={VOICE_SPEEDS.map((speed) => ({ id: String(speed), label: `${speed}×` }))}
            onChange={(value) => onUpdate({ voiceRate: Number(value) })}
          />
        </Row>
      </Group>
    </Page>
  );
}

export function LibraryPage({
  settings,
  onUpdate,
  manager,
  onLibraryChange,
  t,
}: ChatPageProps & { onLibraryChange?: () => void }) {
  return (
    <Page title={t("library")}>
      <Group>
        <Row label={t("enableLibrary")} description={t("enableLibraryHint")}>
          <Toggle
            label={t("enableLibrary")}
            checked={settings.libraryEnabled}
            onChange={(libraryEnabled) => onUpdate({ libraryEnabled })}
          />
        </Row>
      </Group>

      <Group title={t("indexedFolders")}>
        <Block>
          <LibraryPanel
            workspaceId={DEFAULT_WORKSPACE_ID}
            manager={manager}
            embedModel={settings.embedModel}
            onChange={onLibraryChange}
            t={t}
          />
        </Block>
      </Group>

      <Group title={t("knowledgeStack")} description={t("knowledgeStackHint")}>
        <Block>
          <KnowledgeStackPanel
            manager={manager}
            embedModel={settings.embedModel}
            onChange={onLibraryChange}
            t={t}
          />
        </Block>
      </Group>
    </Page>
  );
}
