import { useEffect, useState } from "react";
import { Button, Field, Select } from "./Controls";
import { ProgressLine } from "../ui/ProgressLine";
import { planEmbedModel } from "../embedModel";
import type { ModelManager } from "./useModelManager";
import type { KnowledgeEmbedder, KnowledgeStack, KnowledgeStore, LibraryProgress } from "../types";
import { swallowed } from "../logger";
import { backendError } from "../backendErrors";
import { useUnfinished } from "../reload/unfinished";

const INPUT =
  "h-8 w-full rounded-sm bg-surface-base px-3 text-[0.8125rem] text-text-primary shadow-[inset_0_0_0_1px_var(--rule-control)] placeholder:text-text-tertiary outline-none focus-visible:ring-2 focus-visible:ring-focus";

const DEFAULT_STACK: KnowledgeStack = { embedder: { kind: "local" }, store: { kind: "embedded" } };

interface KnowledgeStackPanelProps {
  manager: ModelManager;
  embedModel: string;
  onChange?: () => void;
  t: (key: string) => string;
}

function TextField({
  label,
  value,
  onChange,
  placeholder,
  secret,
}: {
  label: string;
  value: string;
  onChange: (value: string) => void;
  placeholder?: string;
  secret?: boolean;
}) {
  return (
    <Field label={label}>
      <input
        type={secret ? "password" : "text"}
        aria-label={label}
        placeholder={placeholder}
        value={value}
        autoComplete="off"
        spellCheck={false}
        onChange={(event) => onChange(event.target.value)}
        className={INPUT}
      />
    </Field>
  );
}

/** Which model embeds the library and where its vectors live. Saving a change re-embeds every folder. */
export default function KnowledgeStackPanel({ manager, embedModel, onChange, t }: KnowledgeStackPanelProps) {
  const api = window.draggy?.library;
  const [saved, setSaved] = useState<KnowledgeStack>(DEFAULT_STACK);
  const [draft, setDraft] = useState<KnowledgeStack>(DEFAULT_STACK);
  const [hasKeys, setHasKeys] = useState({ embedder: false, store: false });
  const [keys, setKeys] = useState({ embedder: "", store: "" });
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<LibraryProgress | null>(null);
  const [message, setMessage] = useState("");

  useEffect(() => {
    if (!api) return;
    let current = true;
    api
      .stack()
      .then((result) => {
        if (!current || !result?.success || !result.settings) return;
        setSaved(result.settings);
        setDraft(result.settings);
        setHasKeys({
          embedder: Boolean(result.keys?.embedder.hasKey),
          store: Boolean(result.keys?.store.hasKey),
        });
      })
      .catch(swallowed("settings", "the main process already logged this call"));
    const stop = api.onProgress(setProgress);
    return () => {
      current = false;
      stop?.();
    };
  }, [api]);

  const dirty = JSON.stringify(saved) !== JSON.stringify(draft) || Boolean(keys.embedder || keys.store);
  useUnfinished("text", dirty);

  if (!api) return null;

  const setEmbedder = (kind: string) =>
    setDraft((stack) => ({
      ...stack,
      embedder: kind === "cloud" ? { kind: "cloud", url: "https://api.openai.com/v1", model: "text-embedding-3-small" } : { kind: "local" },
    }));
  const setStore = (kind: string) =>
    setDraft((stack) => ({
      ...stack,
      store:
        kind === "qdrant"
          ? { kind: "qdrant", url: "http://localhost:6333", collection: "draggy" }
          : kind === "chroma"
            ? { kind: "chroma", url: "http://localhost:8000", collection: "draggy" }
            : { kind: "embedded" },
    }));
  const editEmbedder = (patch: Partial<Extract<KnowledgeEmbedder, { kind: "cloud" }>>) =>
    setDraft((stack) => (stack.embedder.kind === "cloud" ? { ...stack, embedder: { ...stack.embedder, ...patch } } : stack));
  const editStore = (patch: { url?: string; collection?: string }) =>
    setDraft((stack) => (stack.store.kind === "embedded" ? stack : { ...stack, store: { ...stack.store, ...patch } as KnowledgeStore }));

  const local = planEmbedModel({
    override: embedModel,
    installed: manager.installed.map((entry) => entry.name),
    vram: manager.vram,
  });

  const save = async () => {
    setBusy(true);
    setMessage("");
    const given = {
      ...(keys.embedder ? { embedder: keys.embedder } : {}),
      ...(keys.store ? { store: keys.store } : {}),
    };
    const result = await api.setStack(draft, given, local.model).catch((error: unknown) => {
      swallowed("settings", "the save shows as failed below")(error);
      return null;
    });
    setBusy(false);
    setProgress(null);
    if (!result?.success) {
      setMessage(backendError(result?.error) || t("indexingFailed"));
      return;
    }
    setSaved(draft);
    setHasKeys((had) => ({ embedder: had.embedder || Boolean(keys.embedder), store: had.store || Boolean(keys.store) }));
    setKeys({ embedder: "", store: "" });
    setMessage(result.rebuilt ? t("knowledgeRebuilt") : t("knowledgeSaved"));
    onChange?.();
  };

  const indexed = progress && progress.total > 0 ? progress.current / progress.total : undefined;

  return (
    <div className="space-y-3">
      <div className="grid gap-3 sm:grid-cols-2">
        <Field label={t("knowledgeEmbedder")}>
          <Select
            label={t("knowledgeEmbedder")}
            value={draft.embedder.kind}
            className="w-full"
            options={[
              { id: "local", label: local.tier?.label ?? local.model, hint: t("knowledgeEmbedderLocal") },
              { id: "cloud", label: t("knowledgeEmbedderCloud") },
            ]}
            onChange={setEmbedder}
          />
        </Field>
        <Field label={t("knowledgeStore")}>
          <Select
            label={t("knowledgeStore")}
            value={draft.store.kind}
            className="w-full"
            options={[
              { id: "embedded", label: "SQLite", hint: t("knowledgeStoreEmbedded") },
              { id: "qdrant", label: "Qdrant" },
              { id: "chroma", label: "Chroma" },
            ]}
            onChange={setStore}
          />
        </Field>
      </div>

      {draft.embedder.kind === "cloud" && (
        <div className="grid gap-3 sm:grid-cols-3">
          <TextField label={t("knowledgeUrl")} value={draft.embedder.url} onChange={(url) => editEmbedder({ url })} />
          <TextField label={t("knowledgeModel")} value={draft.embedder.model} onChange={(model) => editEmbedder({ model })} />
          <TextField
            label={t("knowledgeKey")}
            secret
            value={keys.embedder}
            placeholder={hasKeys.embedder ? t("knowledgeKeyKept") : ""}
            onChange={(embedder) => setKeys((given) => ({ ...given, embedder }))}
          />
        </div>
      )}

      {draft.store.kind !== "embedded" && (
        <div className="grid gap-3 sm:grid-cols-3">
          <TextField label={t("knowledgeUrl")} value={draft.store.url} onChange={(url) => editStore({ url })} />
          <TextField
            label={t("knowledgeCollection")}
            value={draft.store.collection}
            onChange={(collection) => editStore({ collection })}
          />
          <TextField
            label={t("knowledgeKey")}
            secret
            value={keys.store}
            placeholder={hasKeys.store ? t("knowledgeKeyKept") : ""}
            onChange={(store) => setKeys((given) => ({ ...given, store }))}
          />
        </div>
      )}

      <p className="text-[0.8125rem] text-text-secondary">{t("knowledgeRebuildHint")}</p>

      {busy && <ProgressLine progress={indexed} label={t("indexing")} />}

      <div className="flex items-center gap-3">
        <Button tone="primary" disabled={!dirty || busy} onClick={() => void save()}>
          {t("knowledgeSave")}
        </Button>
        {message && <span className="text-[0.8125rem] text-text-secondary">{message}</span>}
      </div>
    </div>
  );
}
