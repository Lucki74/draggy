import { useState } from "react";
import { Block, Group, Row, Segmented, Select, Toggle } from "../../settings/Controls";
import PermissionChoice from "../../settings/PermissionChoice";
import { effortOptions, searchProviderOptions } from "../../settings/pages";
import { allowedEfforts } from "../../ai/effort";
import type { AppMode } from "../../app/modes";
import type { AppSettings, SearchProvider } from "../../types";
import { Icon } from "../../ui/icons/Icon";
import { Checkbox } from "../../ui/Checkbox";
import { fill } from "../text";
import { formatBytes } from "../../formatBytes";
import SandboxTierRow from "../../settings/SandboxTierRow";
import type { SandboxTierId, SandboxTierInfo } from "../../types";
import StepHeader from "./StepHeader";

/** One optional download, sized to this computer, or already on it. */
export interface ExtraOffer {
  label: string;
  sizeBytes: number;
  installed: boolean;
}

export type ExtraKind = "voice" | "library" | "image";

/** The sandbox switch and the tier the setup downloads, which is saved only once the user goes on. */
export interface SandboxChoice {
  on: boolean;
  onChange: (on: boolean) => void;
  tier: SandboxTierId | null;
  tiers: SandboxTierInfo[];
  onTier: (tier: SandboxTierId) => void;
}

export default function Preferences({
  settings,
  onUpdateSettings,
  mode,
  onMode,
  offers,
  chosen,
  onExtra,
  sandbox,
  language,
  t,
}: {
  settings: AppSettings;
  onUpdateSettings: (patch: Partial<AppSettings>) => void;
  mode: AppMode;
  onMode: (mode: AppMode) => void;
  offers: Record<ExtraKind, ExtraOffer | null>;
  chosen: Record<ExtraKind, boolean>;
  onExtra: (kind: ExtraKind, on: boolean) => void;
  /** The command sandbox's switch and its tier, absent where this computer has none. */
  sandbox?: SandboxChoice | null;
  language: string;
  t: (key: string) => string;
}) {
  const [more, setMore] = useState(false);
  const gb = (bytes: number) => formatBytes(bytes, language);

  const extraRow = (kind: ExtraKind, labelKey: string, hintKey: string) => {
    const offer = offers[kind];
    if (!offer) return null;
    const label = t(labelKey);
    return (
      <Row
        key={kind}
        label={label}
        description={offer.installed ? t("onbExtraInstalled") : fill(t(hintKey), { model: offer.label, size: gb(offer.sizeBytes) })}
      >
        <Checkbox
          checked={offer.installed || chosen[kind]}
          disabled={offer.installed}
          onChange={(on) => onExtra(kind, on)}
          label={label}
        />
      </Row>
    );
  };

  return (
    <div className="space-y-8">
      <StepHeader title={t("onbPrefsTitle")} />

      <Group>
        <Row label={t("onbStartIn")}>
          <Segmented
            label={t("onbStartIn")}
            value={mode}
            options={[
              { id: "chat", label: t("chatMode") },
              { id: "code", label: t("codeMode") },
            ]}
            onChange={onMode}
          />
        </Row>
        {mode === "code" && (
          <>
            <Row label={t("onbPermissionTitle")} />
            <Block>
              <PermissionChoice
                value={settings.codePermissionMode}
                onChange={(codePermissionMode) => onUpdateSettings({ codePermissionMode })}
                label={t("onbPermissionTitle")}
                t={t}
              />
            </Block>
          </>
        )}
        <Row label={t("searchProvider")}>
          <Select
            label={t("searchProvider")}
            value={settings.searchProvider}
            options={searchProviderOptions(t)}
            onChange={(searchProvider) => onUpdateSettings({ searchProvider: searchProvider as SearchProvider })}
          />
        </Row>
        <Row label={t("onbPrices")} description={t("onbPricesHint")}>
          <Toggle
            label={t("onbPrices")}
            checked={settings.priceRefresh !== false}
            onChange={(priceRefresh) => onUpdateSettings({ priceRefresh })}
          />
        </Row>
      </Group>

      <Group title={t("onbExtrasTitle")}>
        {extraRow("voice", "onbExtraVoice", "onbExtraVoiceHint")}
        {extraRow("library", "onbExtraLibrary", "onbExtraLibraryHint")}
        {extraRow("image", "onbExtraImage", "onbExtraImageHint")}
        {sandbox && (
          <Row label={t("onbExtraSandbox")} description={t("onbExtraSandboxHint")}>
            <Toggle label={t("onbExtraSandbox")} checked={sandbox.on} onChange={sandbox.onChange} />
          </Row>
        )}
        {sandbox?.on && sandbox.tier && sandbox.tiers.length > 0 && (
          <SandboxTierRow tiers={sandbox.tiers} value={sandbox.tier} onChange={sandbox.onTier} language={language} t={t} />
        )}
      </Group>

      <div className="space-y-3">
        <button
          type="button"
          onClick={() => setMore((open) => !open)}
          aria-expanded={more}
          className="-mx-1 inline-flex items-center gap-1 rounded-xs px-1 text-[0.8125rem] text-text-secondary outline-none hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus"
        >
          {t("onbMore")}
          <Icon name="caret-right" size={14} className={`transition-transform ${more ? "rotate-90" : ""}`} />
        </button>
        {more && (
          <Group>
            <Row label={t("showMetrics")} description={t("showMetricsHint")}>
              <Toggle
                label={t("showMetrics")}
                checked={settings.showMetrics}
                onChange={(showMetrics) => onUpdateSettings({ showMetrics, metricsChosen: true })}
              />
            </Row>
            <Row label={t("thinking")}>
              <Segmented
                label={t("thinking")}
                value={settings.defaultEffort}
                options={effortOptions(t, allowedEfforts("chat", settings.allowMaxInChat))}
                onChange={(defaultEffort) => onUpdateSettings({ defaultEffort, effort: defaultEffort })}
              />
            </Row>
          </Group>
        )}
      </div>
    </div>
  );
}
