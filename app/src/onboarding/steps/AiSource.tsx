import { Icon } from "../../ui/icons/Icon";
import Logo from "../../Logo";
import type { FirstDownloadPlan } from "../../boot/bootSequence";
import type { DiscoveredServer, ProviderCatalogEntry } from "../../types";
import { NAMEABLE } from "../../providers/providerFacts";
import { VENDOR_NAMES } from "../../providers/vendors";
import { smallModelsOnly, withoutOwnModel, type SetupPath } from "../flow";
import { either, fill } from "../text";
import { formatBytes } from "../../formatBytes";
import { Choice, OfflineNotice } from "./Choice";
import StepHeader from "./StepHeader";

export default function AiSource({
  path,
  onPath,
  plan,
  installed,
  online,
  onRetryOnline,
  accounts,
  servers,
  language,
  t,
}: {
  path: SetupPath;
  onPath: (path: SetupPath) => void;
  plan: FirstDownloadPlan | null;
  installed: string | null;
  online: boolean | null;
  onRetryOnline: () => void;
  /** The accounts Draggy can sign in with; with none, that choice is left out. */
  accounts: ProviderCatalogEntry[];
  servers: DiscoveredServer[];
  language: string;
  t: (key: string) => string;
}) {
  const weak = plan ? smallModelsOnly(plan.recommended.reference) : false;
  const vendors = accounts.flatMap((entry) => (entry.vendor ? [VENDOR_NAMES[entry.vendor]] : []));
  const needsNetwork = !installed && online === false;

  const hint = "mt-1.5 block text-[0.75rem] leading-4 text-text-tertiary";
  return (
    <div className="space-y-8">
      <StepHeader title={t("onbSourceTitle")} />
      <div role="radiogroup" aria-label={t("onbSourceTitle")} className="space-y-3">
        {accounts.length > 0 && (
          <Choice
            large
            selected={path === "account"}
            onSelect={() => onPath("account")}
            title={fill(t("onbSourceAccount"), { names: either(accounts.map((entry) => entry.name), language) })}
            icon={<Icon name="sign-in" size={20} />}
          >
            {t("onbSourceAccountBody")}
            {accounts.some((entry) => entry.id === "claude") && <span className={hint}>{t("onbAccountClaudePlan")}</span>}
            {vendors.length > 0 && <span className={hint}>{fill(t("onbSourceAccountData"), { vendors: either(vendors, language) })}</span>}
          </Choice>
        )}
        <Choice
          large
          selected={path === "local"}
          onSelect={() => onPath("local")}
          title={t("onbSourceLocal")}
          marker={t("onbRecommended")}
          icon={<Logo className="w-5 h-5" />}
        >
          {t("onbSourceLocalBody")}
          {plan && !installed && (
            <span className={hint}>{fill(t("onbSourceDownload"), { size: formatBytes(plan.recommended.sizeBytes, language) })}</span>
          )}
          {weak && <span className={hint}>{t("onbSourceWeak")}</span>}
        </Choice>
        <Choice
          large
          selected={path === "provider"}
          onSelect={() => onPath("provider")}
          title={t("onbSourceProvider")}
          icon={<Icon name="cloud" size={20} />}
        >
          {t("onbSourceProviderBody")}
          {servers.length > 0 ? (
            servers.map((server) => (
              <span key={server.baseUrl} className={`${hint} flex items-center gap-1.5 text-text-secondary`}>
                <Icon name="hard-drives" size={12} />
                {NAMEABLE.has(server.type) ? fill(t("onbSourceFoundPort"), { port: String(server.port) }) : fill(t("onbSourceFound"), { name: server.name })}
              </span>
            ))
          ) : (
            <span className={hint}>{t("onbSourceProviderData")}</span>
          )}
        </Choice>
        <Choice selected={path === "both"} onSelect={() => onPath("both")} title={t("onbSourceBoth")}>
          {t("onbSourceBothBody")}
        </Choice>
      </div>

      {needsNetwork && !withoutOwnModel(path) && <OfflineNotice onRetry={onRetryOnline} t={t} />}
    </div>
  );
}
