import { useEffect, useMemo, useRef, useState } from "react";
import { Group, Select } from "../../settings/Controls";
import { Button } from "../../ui/Button";
import { Icon } from "../../ui/icons/Icon";
import { AddProvider } from "../../providers/AddProvider";
import { AccountRow } from "../../providers/ProviderAccountRow";
import { DiscoveredRow, ScanStatus } from "../../providers/ProviderLocalRows";
import { InstanceRow } from "../../providers/ProviderRows";
import { VENDOR_NAMES } from "../../providers/vendors";
import { useProviderGroups } from "../../providers/modelOptions";
import type { Providers } from "../../providers/useProviders";
import { startModel } from "../flow";
import { fill } from "../text";
import StepHeader from "./StepHeader";

const hostOf = (baseUrl: string) => {
  try {
    return new URL(baseUrl).host;
  } catch {
    return baseUrl;
  }
};

/** The Providers page's own rows, in its order, plus the one model the app opens on. */
export default function Provider({
  providers,
  model,
  onModel,
  accountsOnly = false,
  t,
}: {
  providers: Providers;
  model: string | null;
  onModel: (model: string | null) => void;
  /** Only the accounts to sign in to, and only their models to start with. */
  accountsOnly?: boolean;
  t: (key: string) => string;
}) {
  const [justAdded, setJustAdded] = useState<string | null>(null);
  const plans = useRef(new Map<string, () => void>());
  const register = (id: string, begin: (() => void) | null) => (begin ? plans.current.set(id, begin) : plans.current.delete(id));
  const { instances, catalog, servers, scanning, scanState } = providers;
  const entryOf = (type: string) => catalog.find((entry) => entry.id === type);
  const local = instances.filter((instance) => instance.kind === "local");
  const keyed = instances.filter((instance) => instance.kind === "cloud");
  const accounts = catalog.filter((entry) => entry.kind === "account");
  const addedHosts = new Set(local.map((instance) => hostOf(instance.baseUrl)));
  const runningHosts = new Set(servers.map((server) => hostOf(server.baseUrl)));
  const found = servers.filter((server) => !addedHosts.has(hostOf(server.baseUrl)));

  const groups = useProviderGroups(true);
  const options = useMemo(
    () =>
      groups
        .filter((group) => !accountsOnly || group.kind === "account")
        .flatMap((group) => group.models.map((entry) => ({ id: entry.ref, label: entry.name || entry.id, group: group.label }))),
    [groups, accountsOnly],
  );
  const picked = useRef(false);
  useEffect(() => {
    const next = startModel(options.map((option) => option.id), model, picked.current);
    if (next !== model) onModel(next);
  }, [options, model, onModel]);
  const choose = (ref: string) => {
    picked.current = true;
    onModel(ref);
    // The picked model is ticked, so every later picker lists it too.
    const group = groups.find((entry) => entry.models.some((m) => m.ref === ref));
    const instance = providers.instances.find((entry) => entry.id === group?.instanceId);
    const id = group?.models.find((m) => m.ref === ref)?.id;
    if (instance && id && !instance.pinnedModels.includes(id)) {
      void providers.update(instance.id, { pinnedModels: [...instance.pinnedModels, id] });
    }
  };

  const accountGroup = accounts.length > 0 && (
    <Group boxed title={t("accountsGroup")}>
      {accounts.map((entry) => (
        <AccountRow
          key={entry.id}
          entry={entry}
          instance={instances.find((instance) => instance.type === entry.id)}
          providers={providers}
          register={register}
          note={entry.vendor ? fill(t("onbAccountData"), { vendor: VENDOR_NAMES[entry.vendor] }) : undefined}
          t={t}
        />
      ))}
    </Group>
  );
  const startPicker = (
    <div className="space-y-2">
      <p className="text-[0.8125rem] font-medium text-text-primary">{t("onbProviderStart")}</p>
      {options.length > 0 ? (
        <Select value={model ?? ""} options={options} onChange={choose} label={t("onbProviderStart")} />
      ) : (
        <p className="text-[0.8125rem] leading-5 text-text-secondary">{t(accountsOnly ? "onbAccountPick" : "onbProviderPick")}</p>
      )}
    </div>
  );

  if (accountsOnly) {
    return (
      <div className="space-y-6">
        <StepHeader title={t("onbAccountTitle")} body={t("onbAccountBody")} />
        {accountGroup}
        {accounts.some((entry) => entry.id === "claude") && (
          <p className="-mt-3 text-[0.8125rem] leading-5 text-text-tertiary">{t("onbAccountClaudePlan")}</p>
        )}
        {startPicker}
      </div>
    );
  }

  return (
    <div className="space-y-6">
      <StepHeader title={t("onbProviderTitle")} body={t("onbProviderBody")} />

      <Group boxed title={t("onThisComputer")}>
        {local.map((instance) => (
          <InstanceRow
            key={instance.id}
            instance={instance}
            entry={entryOf(instance.type)}
            running={scanning ? undefined : runningHosts.has(hostOf(instance.baseUrl))}
            providers={providers}
            initiallyOpen={instance.id === justAdded}
            t={t}
          />
        ))}
        {found.map((server) => (
          <DiscoveredRow key={server.baseUrl} server={server} providers={providers} t={t} />
        ))}
        <div className="flex flex-wrap items-center gap-3 px-4 py-3">
          <Button
            variant="secondary"
            size="dense"
            loading={scanning}
            icon={<Icon name="arrow-clockwise" size={14} />}
            onClick={() => void providers.scan()}
            disabled={scanning}
          >
            {t("scanServers")}
          </Button>
          <ScanStatus state={scanState} t={t} />
        </div>
      </Group>

      {accountGroup}

      <Group boxed description={catalog.some((entry) => entry.available === false) ? t("noKeystoreProviders") : undefined}>
        {keyed.map((instance) => (
          <InstanceRow
            key={instance.id}
            instance={instance}
            entry={entryOf(instance.type)}
            providers={providers}
            initiallyOpen={instance.id === justAdded}
            t={t}
          />
        ))}
        <AddProvider
          catalog={catalog}
          providers={providers}
          onAdded={setJustAdded}
          onPlan={(id) => plans.current.get(id)?.()}
          t={t}
        />
      </Group>
      <p className="-mt-3 flex items-start gap-2 text-[0.8125rem] leading-5 text-text-tertiary">
        <Icon name="lock-simple" size={14} className="mt-[3px] flex-shrink-0" />
        {t("onbKeyStored")}
      </p>

      {startPicker}
    </div>
  );
}
