import { useEffect, useState } from "react";
import { Button, ConfirmDialog, FIELD, Group, Page, Row, Select, Stat, Toggle } from "./Controls";
import { BrowserGroup } from "./BrowserGroup";
import { KeyringGroup } from "./Keyring";
import { SetAsideNotice } from "./SetAsideNotice";
import { UpdatesGroup } from "./UpdatesGroup";
import { useConfirm } from "./useConfirm";
import { LanguageFlag } from "../ui/LanguageFlag";
import ExtensionsPanel from "../extensions/ExtensionsPanel";
import { SavedPromptsGroup } from "./SavedPromptsGroup";
import { languages } from "../translations";
import { researchDepthOptions, researchKeepOptions, searchProviderOptions } from "./pages";
import type { AppSettings, CliLinkStatus, Language, SearchProvider, StorageStats } from "../types";
import { swallowed } from "../logger";
import { backendError } from "../backendErrors";

type Translate = (key: string) => string;

interface SettingsProps {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  t: Translate;
}

/** The pages about the app as a whole: its language, where searches go, what it keeps. */

export function GeneralPage({ settings, onUpdate, t }: SettingsProps) {
  const [confirmSetup, setConfirmSetup] = useState(false);
  const [shells, setShells] = useState<string[]>([]);

  useEffect(() => {
    window.draggy?.shell
      ?.list()
      .then((result) => setShells(result?.shells ?? []))
      .catch(swallowed("settings", "the main process already logged this call"));
  }, []);

  return (
    <Page title={t("settingsGeneral")}>
      <SetAsideNotice list="settings" t={t} />
      <SetAsideNotice list="projects" t={t} />
      <Group>
        <Row label={t("language")}>
          <Select
            label={t("language")}
            value={settings.language}
            options={languages.map((one) => ({ id: one.code, label: one.name, leading: <LanguageFlag language={one.code} /> }))}
            onChange={(language) => onUpdate({ language: language as Language })}
          />
        </Row>
        <Row label={t("showMetrics")} description={t("showMetricsHint")}>
          <Toggle
            label={t("showMetrics")}
            checked={settings.showMetrics}
            onChange={(showMetrics) => onUpdate({ showMetrics, metricsChosen: true })}
          />
        </Row>
        <Row label={t("answerNotices")} description={t("answerNoticesHint")}>
          <Toggle
            label={t("answerNotices")}
            checked={settings.answerNotices !== false}
            onChange={(answerNotices) => onUpdate({ answerNotices })}
          />
        </Row>
        <Row label={t("keepAwake")} description={t("keepAwakeHint")}>
          <Toggle label={t("keepAwake")} checked={settings.keepAwake} onChange={(keepAwake) => onUpdate({ keepAwake })} />
        </Row>
        <Row label={t("nameChats")} description={t("nameChatsHint")}>
          <Toggle label={t("nameChats")} checked={settings.nameChats !== false} onChange={(nameChats) => onUpdate({ nameChats })} />
        </Row>
      </Group>

      {shells.length > 0 && (
        <Group>
          <Row label={t("defaultShell")} description={t("defaultShellHint")}>
            <Select
              label={t("defaultShell")}
              value={settings.defaultShell ?? ""}
              options={[
                { id: "", label: t("shellAutomatic") },
                ...shells.map((id) => ({ id, label: shellLabel(id) })),
              ]}
              onChange={(defaultShell) => onUpdate({ defaultShell })}
            />
          </Row>
        </Group>
      )}

      <CommandLineToolRow t={t} />

      <SavedPromptsGroup prompts={settings.savedPrompts} onChange={(savedPrompts) => onUpdate({ savedPrompts })} t={t} />

      <Group>
        <Row label={t("onbRunAgain")} description={<span className="text-xs text-text-tertiary">{t("onbRunAgainKeeps")}</span>}>
          <Button onClick={() => setConfirmSetup(true)}>{t("onbRunAgainButton")}</Button>
        </Row>
      </Group>

      <UpdatesGroup settings={settings} onUpdate={onUpdate} t={t} />

      {confirmSetup && (
        <ConfirmDialog
          title={t("onbRunAgain")}
          body={t("onbRunAgainBody")}
          confirmLabel={t("onbRunAgainConfirm")}
          cancelLabel={t("cancel")}
          tone="primary"
          onConfirm={() => {
            setConfirmSetup(false);
            void window.draggy?.onboarding?.reset();
          }}
          onCancel={() => setConfirmSetup(false)}
        />
      )}
    </Page>
  );
}

type CliChange = Awaited<ReturnType<NonNullable<Window["draggy"]>["cli"]["install"]>>;

function loadCliStatus(set: (status: CliLinkStatus | null) => void) {
  return window.draggy?.cli
    ?.status()
    .then(set)
    .catch(swallowed("settings", "the main process already logged this call"));
}

/** The `draggy` link, on macOS and in the Linux AppImage. Elsewhere the installer puts it on PATH and the row is gone. */
function CommandLineToolRow({ t }: { t: Translate }) {
  const [status, setStatus] = useState<CliLinkStatus | null>(null);
  const [failed, setFailed] = useState<CliChange | null>(null);
  const [busy, setBusy] = useState(false);

  const refresh = () => loadCliStatus(setStatus);
  useEffect(() => void loadCliStatus(setStatus), []);

  if (!status?.state) return null;

  const change = async (link: boolean) => {
    const api = window.draggy?.cli;
    if (!api) return;
    setBusy(true);
    const result = await (link ? api.install() : api.remove()).catch(
      swallowed("settings", "the main process already logged this call", null),
    );
    setFailed(result && !result.success && result.command ? result : null);
    await refresh();
    setBusy(false);
  };

  const folder = status.link.slice(0, status.link.lastIndexOf("/"));
  const fact =
    status.state === "taken"
      ? t("cliTaken").replace("{path}", status.link)
      : status.state === "moveApp"
        ? t("cliMoveApp")
        : status.state === "linked" && !status.onPath
          ? t("cliNotOnPath").replace("{path}", folder)
          : status.state === "linked"
            ? t("cliInstalled").replace("{path}", status.link)
            : t("cliToolHint");
  const byHand = failed && (
    <>
      {failed.error || t("cliByHand")}
      <code className="mt-1 block select-all break-all font-mono text-[0.75rem] text-text-primary">{failed.command}</code>
    </>
  );

  return (
    <Group>
      <Row label={t("cliTool")} description={byHand || fact}>
        <div className="flex items-center gap-2">
          {failed?.command && (
            <Button
              onClick={() =>
                void navigator.clipboard
                  ?.writeText(failed.command ?? "")
                  .catch(swallowed("settings", "the clipboard can be blocked; the command stays selectable"))
              }
            >
              {t("copy")}
            </Button>
          )}
          {status.state === "linked" ? (
            <Button onClick={() => void change(false)} disabled={busy}>
              {t("remove")}
            </Button>
          ) : (
            <Button onClick={() => void change(true)} disabled={busy || status.state !== "free"}>
              {t("cliInstall")}
            </Button>
          )}
        </div>
      </Row>
    </Group>
  );
}

/** A shell's name as a terminal tab shows it. */
function shellLabel(id: string): string {
  if (id === "pwsh") return "PowerShell 7";
  if (id === "powershell") return "Windows PowerShell";
  if (id === "cmd") return "CMD";
  return id[0].toUpperCase() + id.slice(1);
}

export function WebPage({ settings, onUpdate, t }: SettingsProps) {
  const provider = settings.searchProvider;

  return (
    <Page title={t("webPage")}>
      <Group>
        {settings.searxngRemoved && (
          <Row label={t("searxngRemoved")}>
            <Button onClick={() => onUpdate({ searxngRemoved: false })}>{t("dismiss")}</Button>
          </Row>
        )}
        <Row label={t("searchProvider")}>
          <Select
            label={t("searchProvider")}
            value={provider}
            options={searchProviderOptions(t)}
            onChange={(searchProvider) => onUpdate({ searchProvider: searchProvider as SearchProvider })}
          />
        </Row>
        <ServiceKeyRow id="openalex" label={t("openAlexKey")} hint={t("openAlexKeyHint")} t={t} />
        <ServiceKeyRow id="github" label={t("githubToken")} hint={t("githubTokenHint")} t={t} />
      </Group>

      <BrowserGroup settings={settings} onUpdate={onUpdate} t={t} />

      <Group title={t("researchRunTitle")} description={t("researchGroupHint")}>
        <Row label={t("researchModelStart")} description={t("researchModelStartHint")}>
          <Toggle
            checked={settings.researchModelStart}
            onChange={(researchModelStart) => onUpdate({ researchModelStart })}
            label={t("researchModelStart")}
          />
        </Row>
        <Row label={t("researchMaxDepth")} description={t("researchMaxDepthHint")}>
          <Select
            label={t("researchMaxDepth")}
            value={settings.researchMaxDepth}
            options={researchDepthOptions(t)}
            onChange={(researchMaxDepth) => onUpdate({ researchMaxDepth: researchMaxDepth as AppSettings["researchMaxDepth"] })}
          />
        </Row>
        <Row label={t("researchKeep")} description={t("researchKeepHint")}>
          <Select
            label={t("researchKeep")}
            value={settings.researchKeep}
            options={researchKeepOptions(t)}
            onChange={(researchKeep) => onUpdate({ researchKeep: researchKeep as AppSettings["researchKeep"] })}
          />
        </Row>
      </Group>
    </Page>
  );
}

export function ExtensionsPage({
  t,
  settings,
  onUpdate,
}: {
  t: Translate;
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
}) {
  return (
    <Page title={t("extensions")}>
      <ExtensionsPanel t={t} settings={settings} onUpdate={onUpdate} />
    </Page>
  );
}

interface DataPageProps {
  t: Translate;
  onClearChats: () => void;
  onClearSessions: () => void;
}

export function DataPage({ t, onClearChats, onClearSessions }: DataPageProps) {
  const [stats, setStats] = useState<StorageStats | null>(null);
  const [confirming, setConfirming] = useState<"chats" | "sessions" | null>(null);

  useEffect(() => {
    let current = true;
    window.draggy?.db
      .stats()
      .then((result) => {
        if (current) setStats(result?.stats ?? null);
      })
      .catch(swallowed("settings", "the main process already logged this call"));
    return () => {
      current = false;
    };
  }, [confirming]);

  return (
    <Page title={t("data")}>
      {stats && (
        <section data-setting={t("storedOnDisk")} className="space-y-2">
          <h3 className="text-[0.8125rem] font-medium leading-5 text-text-secondary">
            {t("storedOnDisk")}
          </h3>
          <div className="grid grid-cols-2 gap-x-6 gap-y-3 border-t border-rule pt-3 md:grid-cols-4">
            <Stat label={t("conversations")} value={String(stats.chats)} />
            <Stat label={t("messages")} value={String(stats.messages)} />
            <Stat label={t("attachments")} value={String(stats.attachments)} />
            <Stat
              label={t("attachmentSize")}
              value={`${(stats.attachmentBytes / 1024 ** 2).toFixed(1)} MB`}
            />
          </div>
        </section>
      )}

      <KeyringGroup t={t} />

      <Group title={t("eraseData")} danger>
        <Row label={t("clearChats")} description={t("clearChatsHint")}>
          <Button tone="danger" onClick={() => setConfirming("chats")}>
            {t("delete")}
          </Button>
        </Row>
        <Row label={t("clearSessions")} description={t("clearSessionsHint")}>
          <Button tone="danger" onClick={() => setConfirming("sessions")}>
            {t("delete")}
          </Button>
        </Row>
      </Group>

      {confirming && (
        <ConfirmDialog
          title={confirming === "chats" ? t("clearChats") : t("clearSessions")}
          body={confirming === "chats" ? t("confirmClearChats") : t("confirmClearSessions")}
          confirmLabel={t("delete")}
          cancelLabel={t("cancel")}
          onCancel={() => setConfirming(null)}
          onConfirm={() => {
            if (confirming === "chats") onClearChats();
            else onClearSessions();
            setConfirming(null);
          }}
        />
      )}
    </Page>
  );
}

/** Write-only, like a provider's key: nothing of the key comes back, only whether one is set. */
export function ServiceKeyRow({ id, label, hint, t }: { id: "openalex" | "github"; label: string; hint?: string; t: Translate }) {
  const [status, setStatus] = useState<{ hasKey: boolean; keystore: boolean } | null>(null);
  const [draft, setDraft] = useState("");
  const [problem, setProblem] = useState("");
  const { ask, dialog } = useConfirm(t);

  useEffect(() => {
    window.draggy?.serviceKeyStatus?.(id).then(setStatus).catch(swallowed("settings", "the main process already logged this call"));
  }, [id]);

  const save = async (value: string) => {
    const api = window.draggy;
    if (!api?.setServiceKey) return;
    const answer = await api.setServiceKey(id, value).catch(swallowed("settings", "the main process already logged this call", null));
    setProblem(answer?.error ? backendError(answer.error) : answer && !answer.kept ? t("searchKeyThisRun") : "");
    setDraft("");
    setStatus(await api.serviceKeyStatus(id).catch(swallowed("settings", "the main process already logged this call", null)));
  };

  return (
    <Row label={label} description={problem || (status && !status.keystore ? t("searchKeyThisRun") : hint)}>
      <div className="flex w-full items-center gap-2 sm:w-auto">
        <input
          type="password"
          value={draft}
          onChange={(event) => setDraft(event.target.value)}
          onBlur={() => draft.trim() && void save(draft)}
          onKeyDown={(event) => event.key === "Enter" && draft.trim() && void save(draft)}
          placeholder={status?.hasKey ? "••••••••" : ""}
          aria-label={label}
          className={FIELD}
          spellCheck={false}
          autoComplete="off"
        />
        {status?.hasKey && (
          <Button
            onClick={() =>
              ask({
                title: t("removeKeyTitle").replace("{name}", () => label),
                body: t("removeKeyBody"),
                confirmLabel: t("remove"),
                onConfirm: () => void save(""),
              })
            }
          >
            {t("remove")}
          </Button>
        )}
        {dialog}
      </div>
    </Row>
  );
}
