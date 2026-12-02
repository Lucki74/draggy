import { useCallback, useEffect, useId, useState } from "react";
import { Tabs } from "../ui/Tabs";
import McpPanel from "../settings/McpPanel";
import RemoteServers from "./RemoteServers";
import SkillsTab from "./SkillsTab";
import ImportTab from "./ImportTab";
import TelegramPanel from "./TelegramPanel";
import { Group, Row, Select } from "../settings/Controls";
import type { AppSettings, McpServerConfig, Workspace } from "../types";
import { swallowed } from "../logger";

interface ExtensionsPanelProps {
  t: (key: string) => string;
  /** With these, the Telegram tab shows too. */
  settings?: AppSettings;
  onUpdate?: (patch: Partial<AppSettings>) => void;
  workspaces?: Workspace[];
}

type Tab = "servers" | "remote" | "skills" | "import" | "telegram";

/** One screen for extending Draggy: catalogue servers, remote servers, and skills. They are global,
 * so Chat and every project get the same ones. */
export default function ExtensionsPanel({ t, settings, onUpdate, workspaces }: ExtensionsPanelProps) {
  const [tab, setTab] = useState<Tab>("servers");
  const [config, setConfig] = useState<Record<string, McpServerConfig>>({});
  const [enabled, setEnabled] = useState<string[]>([]);
  const [revision, setRevision] = useState(0);
  const panelId = useId();

  const api = window.draggy?.mcp;

  useEffect(() => {
    if (!api) return;

    let cancelled = false;

    Promise.all([api.config(), api.enabled()])
      .then(([saved, on]) => {
        if (cancelled) return;
        setConfig(saved?.config ?? {});
        setEnabled(on?.ids ?? []);
      })
      .catch(swallowed("extensions", "the main process already logged this call"));

    return () => {
      cancelled = true;
    };
  }, [api, revision]);

  const refresh = useCallback(() => setRevision((count) => count + 1), []);

  const TABS: { id: Tab; label: string }[] = [
    { id: "servers", label: t("extensionServers") },
    { id: "remote", label: t("extensionRemote") },
    { id: "skills", label: t("extensionSkills") },
    { id: "import", label: t("importTab") },
  ];
  const withTelegram = Boolean(settings && onUpdate && workspaces && window.draggy?.telegram);
  if (withTelegram) TABS.push({ id: "telegram", label: t("telegram") });

  return (
    <div className="space-y-4">
      <Tabs
        tabs={TABS}
        value={tab}
        onChange={setTab}
        label={t("extensions")}
        panelId={panelId}
      />

      <div
        id={panelId}
        role="tabpanel"
        aria-label={TABS.find((one) => one.id === tab)?.label}
      >
        {tab === "servers" && <McpPanel t={t} />}

        {tab === "servers" && settings && onUpdate && (
          <div className="mt-6">
            <Group>
              <Row label={t("toolSearchThreshold")} description={t("toolSearchThresholdHint")}>
                <Select
                  label={t("toolSearchThreshold")}
                  value={String(settings.toolSearchThreshold ?? 0)}
                  options={["0", "10", "20", "40", "80"].map((value) => ({ id: value, label: value === "0" ? t("toolSearchOff") : value }))}
                  onChange={(value) => onUpdate({ toolSearchThreshold: Number(value) })}
                />
              </Row>
            </Group>
          </div>
        )}

        {tab === "remote" && (
          <RemoteServers
            config={config}
            enabled={enabled}
            t={t}
            onChanged={refresh}
          />
        )}

        {tab === "skills" && <SkillsTab t={t} onImport={() => setTab("import")} />}

        {tab === "import" && <ImportTab t={t} settings={settings} onUpdate={onUpdate} />}

        {tab === "telegram" && settings && onUpdate && workspaces && (
          <TelegramPanel settings={settings} onUpdate={onUpdate} workspaces={workspaces} t={t} />
        )}
      </div>
    </div>
  );
}
