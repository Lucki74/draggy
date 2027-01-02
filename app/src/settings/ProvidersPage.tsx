import { useRef, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button as UiButton } from "../ui/Button";
import type { InstalledModel } from "../llama";
import { AddProvider } from "../providers/AddProvider";
import { AccountRow } from "../providers/ProviderAccountRow";
import { DiscoveredRow, EngineRow, ScanStatus } from "../providers/ProviderLocalRows";
import type { Pane } from "../providers/providerParts";
import { InstanceRow } from "../providers/ProviderRows";
import { serverOf } from "../providers/providerFacts";
import { useProviders } from "../providers/useProviders";
import type { SettingsRequest } from "./SettingsPage";
import { ListUnread } from "./ListUnread";
import { SetAsideNotice } from "./SetAsideNotice";

type Translate = (key: string) => string;

const ENGINE = "engine";
const ADD = "add";
const FOUND = "found:";
const ACCOUNT = "account:";

function ListGroup({ title, children }: { title: string; children: React.ReactNode }) {
  return (
    <div data-setting={title} className="flex flex-col gap-0.5">
      <h3 className="px-2 pt-1 pb-1.5 text-[0.6875rem] font-medium text-text-tertiary">{title}</h3>
      {children}
    </div>
  );
}

/** Two panes: every provider in a list on the left, grouped by where it runs, and the picked one's details on the right. */
export default function ProvidersPage({
  engineModels,
  request,
  t,
}: {
  engineModels: InstalledModel[];
  /** What settings were last opened for: a failed reply names the provider to show. */
  request?: Pick<SettingsRequest, "id" | "target">;
  t: Translate;
}) {
  const providers = useProviders();
  const asked = request?.target && "provider" in request.target ? request.target.provider : null;
  const [picked, setPicked] = useState(asked ?? ENGINE);
  const [seenRequest, setSeenRequest] = useState(request?.id);
  if (request?.id !== seenRequest) {
    setSeenRequest(request?.id);
    if (asked) setPicked(asked);
  }
  const [target, setTarget] = useState<HTMLElement | null>(null);
  const plans = useRef(new Map<string, () => void>());
  const register = (id: string, begin: (() => void) | null) => (begin ? plans.current.set(id, begin) : plans.current.delete(id));
  const { instances, catalog, servers, scanning, scanState } = providers;
  const entryOf = (type: string) => catalog.find((entry) => entry.id === type);

  const local = instances.filter((instance) => instance.kind === "local");
  const keyed = instances.filter((instance) => instance.kind === "cloud");
  const accounts = catalog.filter((entry) => entry.kind === "account");
  const addedHosts = new Set(instances.map((instance) => serverOf(instance.baseUrl)));
  const runningHosts = new Set(servers.map((server) => serverOf(server.baseUrl)));
  const found = servers.filter((server) => !addedHosts.has(serverOf(server.baseUrl)));

  // A pick that is gone falls back: a found server once added becomes its provider, anything else the engine.
  const keys = new Set([
    ENGINE,
    ADD,
    ...instances.map((instance) => instance.id),
    ...found.map((server) => FOUND + server.baseUrl),
    ...accounts.map((entry) => ACCOUNT + entry.id),
  ]);
  const promoted = picked.startsWith(FOUND) ? instances.find((instance) => serverOf(instance.baseUrl) === serverOf(picked.slice(FOUND.length)))?.id : undefined;
  // A plan is listed by its vendor, whether signed in or not.
  const plan = instances.find((instance) => instance.id === picked && instance.kind === "account");
  const selected = plan ? ACCOUNT + plan.type : keys.has(picked) ? picked : (promoted ?? ENGINE);
  const pane = (key: string): Pane => ({ selected: selected === key, select: () => setPicked(key), target });

  return (
    <div className="flex h-full min-h-0 flex-col gap-5">
      <header>
        <h2 className="text-[1.375rem] font-semibold leading-8 text-text-primary">{t("providers")}</h2>
        <p className="mt-1 text-[0.875rem] leading-5 text-text-secondary">{t("providersHint")}</p>
      </header>
      <SetAsideNotice list="providers" after={instances} t={t} />
      {providers.unread && <ListUnread problem={t("backendProvidersUnread")} onRetry={() => void providers.reload()} t={t} />}
      <div className="-mx-2 flex min-h-[32rem] flex-1 overflow-hidden">
        <nav aria-label={t("providers")} className="flex w-44 flex-shrink-0 flex-col border-e border-rule lg:w-[15.5rem]">
          <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-2">
            <ListGroup title={t("onThisComputer")}>
              <EngineRow models={engineModels} pane={pane(ENGINE)} t={t} />
              {local.map((instance) => (
                <InstanceRow
                  key={instance.id}
                  instance={instance}
                  entry={entryOf(instance.type)}
                  running={scanning ? undefined : runningHosts.has(serverOf(instance.baseUrl))}
                  providers={providers}
                  pane={pane(instance.id)}
                  t={t}
                />
              ))}
              {found.map((server) => (
                <DiscoveredRow key={server.baseUrl} server={server} providers={providers} pane={pane(FOUND + server.baseUrl)} t={t} />
              ))}
            </ListGroup>

            {accounts.length > 0 && (
              <ListGroup title={t("groupPlans")}>
                {accounts.map((entry) => (
                  <AccountRow
                    key={entry.id}
                    entry={entry}
                    instance={instances.find((instance) => instance.type === entry.id)}
                    providers={providers}
                    register={register}
                    pane={pane(ACCOUNT + entry.id)}
                    t={t}
                  />
                ))}
              </ListGroup>
            )}

            {keyed.length > 0 && (
              <ListGroup title={t("apiKeysGroup")}>
                {keyed.map((instance) => (
                  <InstanceRow key={instance.id} instance={instance} entry={entryOf(instance.type)} providers={providers} pane={pane(instance.id)} t={t} />
                ))}
              </ListGroup>
            )}
          </div>

          <div className="flex flex-col gap-1.5 border-t border-rule p-2">
            <div data-setting={t("addProvider")} className="flex items-center gap-1.5">
              <UiButton variant="secondary" size="dense" className="flex-1 max-lg:h-auto max-lg:min-h-7 max-lg:py-1" onClick={() => setPicked(ADD)} icon={<Icon name="plus" size={14} />}>
                {t("addProvider")}
              </UiButton>
              <UiButton
                variant="secondary"
                size="dense"
                className="w-7 shrink-0 !px-0"
                aria-label={t("scanServers")}
                title={t("scanServers")}
                disabled={scanning}
                onClick={() => void providers.scan()}
              >
                <Icon name={scanning ? "circle-notch" : "arrow-clockwise"} size={14} className={scanning ? "animate-spin" : undefined} />
              </UiButton>
            </div>
            <ScanStatus state={scanState} t={t} />
            {catalog.some((entry) => entry.available === false) && (
              <p className="px-1 text-[0.6875rem] font-medium leading-4 text-text-tertiary">{t("noKeystoreProviders")}</p>
            )}
          </div>
        </nav>

        <div className="min-w-0 flex-1 overflow-y-auto px-4 py-6 lg:px-7">
          {selected === ADD && (
            <section aria-label={t("addProvider")} className="-mx-4 -my-3">
              <AddProvider
                catalog={catalog}
                providers={providers}
                startOpen
                onClose={() => setPicked((now) => (now === ADD ? ENGINE : now))}
                onAdded={setPicked}
                onPlan={(id) => plans.current.get(id)?.()}
                t={t}
              />
            </section>
          )}
          <div ref={setTarget} />
        </div>
      </div>
    </div>
  );
}
