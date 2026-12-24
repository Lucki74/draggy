import { useCallback, useEffect, useState } from "react";
import type { AppMode } from "../../app/modes";
import { Icon } from "../../ui";
import type { RemoteExtension } from "../protocol";
import { useRemoteTools } from "./remoteContext";
import { Segments } from "./Segments";

const SEARCH_FROM = 9;

/** The models the app can use, for one mode. Shown on the Models tab and from the composer. */
export function ModelList({ mode, onPicked }: { mode: AppMode; onPicked?: () => void }) {
  const { connection, state, models, modelsFailed, t, fail } = useRemoteTools();
  const [query, setQuery] = useState("");
  const current = state.composer[mode].model;
  if (!models) return <p className="r-none">{t(modelsFailed ? "remoteErrorFailed" : "loading")}</p>;
  const total = models.reduce((sum, group) => sum + group.models.length, 0);
  if (!total) return <p className="r-none">{t("noModelsFound")}</p>;

  const wanted = query.trim().toLowerCase();
  const shown = models
    .map((group) => ({ ...group, models: group.models.filter((model) => model.name.toLowerCase().includes(wanted)) }))
    .filter((group) => group.models.length);
  const pick = (model: string) => {
    connection.call("composer.set", { mode, model }).catch(fail);
    onPicked?.();
  };

  return (
    <>
      {total >= SEARCH_FROM && (
        <label className="r-search">
          <Icon name="magnifying-glass" size={18} />
          <input type="search" value={query} placeholder={t("search")} aria-label={t("search")} onChange={(event) => setQuery(event.target.value)} />
        </label>
      )}
      {!shown.length && <p className="r-none">{t("noSearchResults")}</p>}
      {shown.map((group) => (
        <section key={group.id} role="radiogroup" aria-label={group.label || t("remoteYourPc")}>
          <h2 className="r-group">
            <span>{group.label || t("remoteYourPc")}</span>
          </h2>
          {group.models.map((model) => (
            <button key={model.ref} type="button" role="radio" aria-checked={model.ref === current} className="r-row" onClick={() => pick(model.ref)}>
              <Icon name={model.cloud ? "cloud" : "cpu"} size={22} />
              <span className="r-t">
                <b>{model.name}</b>
                <small>{model.cloud ? t("cloudModelBadge") : t("remoteYourPc")}</small>
              </span>
              {model.ref === current && <Icon name="check" size={20} className="r-lit" />}
            </button>
          ))}
        </section>
      ))}
    </>
  );
}

export function ModelsPage({ mode, onMode }: { mode: AppMode; onMode: (mode: AppMode) => void }) {
  const { t } = useRemoteTools();
  return (
    <div className="r-page">
      <h1 className="r-big">{t("models")}</h1>
      <div className="r-sub">
        <Segments
          label={t("models")}
          value={mode}
          onChange={onMode}
          options={[
            { value: "chat", label: t("chatMode") },
            { value: "code", label: t("codeMode") },
          ]}
        />
      </div>
      <ModelList mode={mode} />
    </div>
  );
}

const KINDS = [
  { kind: "mcp", title: "importKindMcp", icon: "puzzle-piece" },
  { kind: "skill", title: "extensionSkills", icon: "sparkle" },
] as const;

export function ExtensionsPage() {
  const { connection, t, fail } = useRemoteTools();
  const [items, setItems] = useState<RemoteExtension[] | null>(null);
  const [failed, setFailed] = useState(false);
  const [changing, setChanging] = useState<string | null>(null);

  const load = useCallback(() => {
    if (connection.status !== "connected") return;
    connection
      .call("extensions.list", {})
      .then((listed) => {
        setItems(listed);
        setFailed(false);
      })
      .catch((error: unknown) => {
        fail(error);
        setFailed(true);
      });
  }, [connection, fail]);
  useEffect(() => {
    load();
    return connection.onStatus(load);
  }, [connection, load]);

  const turn = async (item: RemoteExtension) => {
    setChanging(item.id);
    try {
      setItems(await connection.call("extensions.set", { kind: item.kind, id: item.id, on: !item.on }));
    } catch (error) {
      fail(error);
    } finally {
      setChanging(null);
    }
  };

  return (
    <div className="r-page">
      <h1 className="r-big">{t("extensions")}</h1>
      {!items && <p className="r-none">{t(failed ? "remoteErrorFailed" : "loading")}</p>}
      {items && !items.length && <p className="r-none">{t("remoteNoExtensions")}</p>}
      {KINDS.map(({ kind, title, icon }) => {
        const own = (items ?? []).filter((item) => item.kind === kind);
        if (!own.length) return null;
        return (
          <section key={kind} aria-label={t(title)}>
            <h2 className="r-group">
              <span>{t(title)}</span>
            </h2>
            {own.map((item) => (
              <button
                key={item.id}
                type="button"
                role="switch"
                aria-checked={item.on}
                aria-busy={changing === item.id}
                disabled={changing !== null}
                className="r-row"
                onClick={() => void turn(item)}
              >
                <Icon name={icon} size={22} />
                <span className="r-t">
                  <b>{item.name}</b>
                  {(item.error || item.description) && <small data-bad={item.error ? "" : undefined}>{item.error || item.description}</small>}
                </span>
                <span className="r-sw" aria-hidden="true" />
              </button>
            ))}
          </section>
        );
      })}
    </div>
  );
}
