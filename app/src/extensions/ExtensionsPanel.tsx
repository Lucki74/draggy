import { useCallback, useEffect, useId, useState } from "react";
import { Tabs } from "../ui/Tabs";
import McpPanel from "../settings/McpPanel";
import RemoteServers from "./RemoteServers";
import { ListUnread } from "../settings/ListUnread";
import { SetAsideNotice } from "../settings/SetAsideNotice";
import SkillsTab from "./SkillsTab";
import ImportTab from "./ImportTab";
import { Group, Row, Select } from "../settings/Controls";
import { useShowWhenSought } from "../settings/reveal";
import type { AppSettings, McpServerConfig } from "../types";
import { swallowed } from "../logger";
import { backendError } from "../backendErrors";

interface ExtensionsPanelProps {
  t: (key: string) => string;
  settings?: AppSettings;
  onUpdate?: (patch: Partial<AppSettings>) => void;
}

type Tab = "servers" | "remote" | "skills" | "import";

/** One screen for extending Draggy: catalogue servers, remote servers, and skills. They are global,
 * so Chat and every project get the same ones. */
export default function ExtensionsPanel({ t, settings, onUpdate }: ExtensionsPanelProps) {
  const [tab, setTab] = useState<Tab>("servers");
  const [config, setConfig] = useState<Record<string, McpServerConfig>>({});
  const [enabled, setEnabled] = useState<string[]>([]);
  /** Why the saved servers could not be read. Empty when they were. */
  const [unread, setUnread] = useState("");
  const [revision, setRevision] = useState(0);
  const panelId = useId();

  const api = window.draggy?.mcp;

  useEffect(() => {
    if (!api) return;

    let cancelled = false;

    Promise.all([api.config(), api.enabled()])
      .then(([saved, on]) => {
        if (cancelled) return;
        const failed = [saved, on].find((answer) => answer?.success === false);
        setUnread(failed ? backendError(failed.error) : "");
        if (failed) return;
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
  useShowWhenSought(
    TABS.map((one) => one.label),
    (name) => setTab(TABS.find((one) => one.label === name)?.id ?? "servers"),
  );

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
        {(tab === "servers" || tab === "remote") && <SetAsideNotice list="mcp" after={config} t={t} />}

        {tab === "servers" && (
          <div data-setting={t("extensionServers")}>
            <McpPanel t={t} />
          </div>
        )}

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
          <div data-setting={t("extensionRemote")}>
            {unread ? (
              <ListUnread problem={unread} onRetry={refresh} t={t} />
            ) : (
              <RemoteServers config={config} enabled={enabled} t={t} onChanged={refresh} />
            )}
          </div>
        )}

        {tab === "skills" && (
          <div data-setting={t("extensionSkills")}>
            <SkillsTab t={t} onImport={() => setTab("import")} />
          </div>
        )}

        {tab === "import" && (
          <div data-setting={t("importTab")}>
            <ImportTab t={t} settings={settings} onUpdate={onUpdate} />
          </div>
        )}
      </div>
    </div>
  );
}
