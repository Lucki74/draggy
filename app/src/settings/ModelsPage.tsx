import { useEffect, useState } from "react";
import { type CloudImageList, cloudImageProblem, decodeImageChoice, encodeImageChoice, imageModelOptions } from "../images/cloudImageOptions";
import { Button as UiButton } from "../ui/Button";
import { CapabilityIcons } from "../providers/CapabilityIcons";
import { ModelIcon } from "../providers/ModelIcon";
import { downloadErrorText } from "../downloadErrors";
import { formatBytes } from "../formatBytes";
import { Icon } from "../ui/icons/Icon";
import { fill } from "../onboarding/text";
import { Badge, Block, ConfirmDialog, Group, Page, Row, Select, Toggle } from "./Controls";
import ModelSearch from "./ModelSearch";
import CompactLimitField from "./CompactLimitField";
import AuxModelRow from "./AuxModelRow";
import SamplingPresets from "./SamplingPresets";
import DownloadsMenu from "./DownloadsMenu";
import { ImageModelRow } from "./ImageModelsSection";
import { UnfinishedDownloadRow } from "./UnfinishedDownloadRow";
import { imageFailure } from "../ai/engineErrors";
import UnusedImageFiles from "./UnusedImageFiles";
import { useImageEngine } from "../images/useImageEngine";
import { roleChoices, useProviderGroups, withProviderModels } from "../providers/modelOptions";
import { isEmbeddingModel, isImageModel, selectableModels } from "../modelKinds";
import { CONTEXT_BUCKETS, displayModelName, formatContextCeiling, installedModelDisplayNames, quantizationOf, type InstalledModel } from "../llama";
import { isActivePull, type ModelManager } from "./useModelManager";
import type { AppSettings } from "../types";
import { swallowed } from "../logger";

interface ModelsPageProps {
  manager: ModelManager;
  settings: AppSettings;
  /** The model Chat is running. */
  chatModel: string;
  onUpdate: (patch: Partial<AppSettings>) => void;
  /** Makes a model the one Chat runs. */
  onSelectChatModel?: (name: string) => void;
  t: (key: string) => string;
}

/** Sizes an image can be drawn at, square then wide then tall, each a multiple of 64. */
const IMAGE_RESOLUTIONS = [
  [512, 512, "1:1"],
  [768, 768, "1:1"],
  [1024, 1024, "1:1"],
  [1024, 576, "16:9"],
  [1344, 768, "16:9"],
  [1792, 1024, "16:9"],
  [576, 1024, "9:16"],
  [768, 1344, "9:16"],
  [1024, 1792, "9:16"],
] as const;

const imageModelLabel = (entry: { name: string; variant?: string }) => {
  const title = displayModelName(entry.name).replace(/^[a-z]/, (letter) => letter.toUpperCase());
  const quantization = entry.variant || quantizationOf(entry.name);
  return quantization ? `${title} ${quantization}` : title;
};

const ABILITY_LABELS: Record<string, string> = {
  tools: "capabilityTools",
  vision: "capabilityVision",
  thinking: "capabilityThinking",
  embedding: "capabilityEmbedding",
};

/** What is installed, what can be downloaded, and the two models that serve everything else: the
 * one that indexes documents, and when a conversation gets folded. */
export default function ModelsPage({ manager, settings, chatModel, onUpdate, onSelectChatModel, t }: ModelsPageProps) {
  const codeModel = settings.codeModel || chatModel;
  const displayNames = installedModelDisplayNames(manager.installed);
  const providerGroups = useProviderGroups();
  const roleOptions = (saved: string, local = selectableModels(manager.installed)) =>
    roleChoices(
      withProviderModels(
        local.map((entry) => ({ id: entry.name, label: entry.name, model: entry.name, hint: entry.parameterSize })),
        providerGroups,
        t("draggyEngine"),
      ),
      saved,
      t,
    );
  const imageEngine = useImageEngine();
  const imageModels = imageEngine.models.filter((entry) => entry.installed);
  // Null until the list has answered, so a saved model is not called gone while it loads.
  const [cloudListed, setCloudListed] = useState<CloudImageList | null>(null);
  const cloudImage = cloudListed?.providers ?? [];
  const imageProblem = cloudListed && cloudImageProblem(settings.imageModel, cloudListed);
  const imageNote =
    imageProblem === "gone"
      ? fill(t("imageModelGone"), { model: settings.imageModel.model })
      : imageProblem
        ? fill(t("imageModelNoKey"), { provider: imageProblem.keyless, model: settings.imageModel.model })
        : undefined;
  useEffect(() => {
    let live = true;
    void window.draggy?.images
      ?.cloudModels()
      .then((reply) => {
        if (live && reply) setCloudListed(reply);
      })
      .catch(swallowed("settings", "the main process already logged this call"));
    return () => {
      live = false;
    };
  }, []);
  // Automatic uses the first embedding model installed.
  const embedModel =
    settings.embedModel || manager.installed.find((entry) => isEmbeddingModel(entry.capabilities))?.name || "";

  const removeImageModel = async (id: string) => {
    await window.draggy?.sd?.deleteModel(id).catch(swallowed("settings", "the main process already logged this call"));
    if (settings.imageModel.source === "local" && settings.imageModel.model === id) onUpdate({ imageModel: { source: "local", model: "" } });
    imageEngine.refresh();
  };

  // A model in use can go too: each role it held falls back to what is left.
  const removeModel = async (name: string) => {
    if (!(await manager.remove(name))) return;
    if (settings.codeModel === name) onUpdate({ codeModel: "" });
    if (settings.embedModel === name) onUpdate({ embedModel: "" });
    if (name === chatModel) {
      const next = selectableModels(manager.installed).find((entry) => entry.name !== name);
      onSelectChatModel?.(next?.name ?? "");
    }
  };

  // Said before gigabytes are fetched for an engine that cannot start on this Mac.
  const needsMacos = imageEngine.needsMacos ? fill(t("imageNeedsMacos"), { version: String(imageEngine.needsMacos) }) : "";
  const setupProblem = imageEngine.setupFailure ? imageFailure(imageEngine.setupFailure) : "";
  const [imageRefused, setImageRefused] = useState(false);
  const pull = (reference: string, image: boolean) => {
    const refused = image && needsMacos !== "";
    setImageRefused(refused);
    if (refused) return;
    void manager.startPull(reference, { image }).then((installed) => installed && image && imageEngine.refresh());
  };

  const contextSizeOptions = [
    { id: "", label: t("automatic") },
    { id: "max", label: t("maxContext") },
    ...CONTEXT_BUCKETS.map((n) => ({ id: String(n), label: `${(n / 1024).toFixed(0)}k` })),
  ];

  return (
    <Page title={t("models")} description={t("modelsHint")}>
      <Group title={t("installed")}>
        {manager.installed.length === 0 && imageModels.length === 0 ? (
          <Row label={t("noModelsFound")} />
        ) : (
          manager.installed.map((entry) => {
            const usedBy = [
              entry.name === chatModel ? t("usedForChat") : null,
              entry.name === codeModel ? t("usedForCode") : null,
              entry.name === embedModel ? t("usedForEmbedding") : null,
            ].filter((label): label is string => Boolean(label));
            const loaded =
              manager.loaded.includes(entry.name) ||
              manager.loaded.some((n) => n.split(":")[0] === entry.name.split(":")[0]);

            return (
              <InstalledRow
                key={entry.name}
                entry={entry}
                displayName={displayNames.get(entry.name) || displayModelName(entry.name)}
                usedBy={usedBy}
                loaded={loaded}
                onUnload={() => manager.unload(entry.name)}
                onRemove={() => void removeModel(entry.name)}
                t={t}
              />
            );
          })
        )}

        {imageModels.map((entry) => (
          <ImageModelRow
            key={entry.id}
            entry={entry}
            active={entry.id === imageEngine.model}
            onRemove={() => void removeImageModel(entry.id)}
            t={t}
          />
        ))}
      </Group>

      {manager.unfinished.length > 0 && (
        <Group title={t("unfinishedDownloads")}>
          {manager.unfinished.map((entry) => {
            const { reference } = entry;
            return (
              <UnfinishedDownloadRow
                key={entry.filename}
                entry={entry}
                onContinue={reference ? () => pull(reference, false) : undefined}
                onRemove={() => void manager.removeUnfinished(entry)}
                t={t}
              />
            );
          })}
        </Group>
      )}

      <UnusedImageFiles models={imageEngine.models} pulls={manager.pulls.length} t={t} />

      <Group title={t("downloadModel")}>
        <Block>
          <ModelSearch
            vram={manager.vram}
            ram={manager.ram}
            unifiedMemory={manager.unifiedMemory}
            phaseFor={(reference) => manager.pulls.find((pull) => pull.name === reference && isActivePull(pull))?.phase}
            onPick={(reference, _bytes, capabilities) => pull(reference, isImageModel(capabilities))}
            trailing={
              <DownloadsMenu
                pulls={manager.pulls}
                onCancel={manager.cancelPull}
                onRetry={(name) => pull(name, Boolean(manager.pulls.find((entry) => entry.name === name)?.image))}
                t={t}
              />
            }
            t={t}
          />

          {imageRefused && <p role="alert" className="mt-3 text-[0.8125rem] text-danger">{needsMacos}</p>}
          {manager.error && <p role="alert" className="mt-3 text-[0.8125rem] text-danger">{downloadErrorText(manager.error, t)}</p>}
        </Block>
      </Group>

      <Group title={t("modelRoles")}>
        <Row label={t("planModel")} description={t("planModelHint")}>
          <Select label={t("planModel")} value={settings.planModel} options={roleOptions(settings.planModel)} onChange={(planModel) => onUpdate({ planModel })} />
        </Row>
        {/* resolveRole never swaps the loaded engine for a summary, so no local model is offered. */}
        <Row label={t("summaryModel")} description={t("summaryModelHint")}>
          <Select label={t("summaryModel")} value={settings.summaryModel} options={roleOptions(settings.summaryModel, [])} onChange={(summaryModel) => onUpdate({ summaryModel })} />
        </Row>
        <AuxModelRow value={settings.auxModel ?? ""} installed={manager.installed} chatModel={chatModel} onChange={(auxModel) => onUpdate({ auxModel })} t={t} />
      </Group>

      <Group title={t("capabilityImageGeneration")}>
        <Row label={t("imageModel")} description={[imageNote, needsMacos || setupProblem].filter(Boolean).join(" ") || undefined}>
          {imageModels.length === 0 && cloudImage.length === 0 && !imageNote ? (
            <p className="text-[0.8125rem] text-text-tertiary">{t("cloudImageEmpty")}</p>
          ) : (
            <Select
              label={t("imageModel")}
              value={encodeImageChoice(settings.imageModel)}
              options={[
                ...imageModelOptions({
                  localModels: imageModels.map((entry) => ({ id: entry.id, label: imageModelLabel(entry) })),
                  cloud: cloudImage,
                  automaticLabel: t("automatic"),
                  localLabel: t("draggyEngine"),
                }),
                ...(imageProblem ? [{ id: encodeImageChoice(settings.imageModel), label: settings.imageModel.model, disabled: true }] : []),
              ]}
              onChange={(value) => onUpdate({ imageModel: decodeImageChoice(value) })}
            />
          )}
        </Row>
        <Row label={t("imageResolution")}>
          <Select
            label={t("imageResolution")}
            value={settings.imageResolution}
            options={IMAGE_RESOLUTIONS.map(([width, height, ratio]) => ({ id: `${width}x${height}`, label: `${width} × ${height} (${ratio})` }))}
            onChange={(imageResolution) => onUpdate({ imageResolution })}
          />
        </Row>
      </Group>

      <Group title={t("contextGroup")}>
        <Row label={t("fixedContextSize")} description={t("fixedContextSizeHint")}>
          <Select
            label={t("fixedContextSize")}
            value={settings.fixedContextSize ? String(settings.fixedContextSize) : ""}
            options={contextSizeOptions}
            onChange={(value) =>
              onUpdate({
                fixedContextSize: value === "max" ? "max" : value ? Number(value) : null,
              })
            }
          />
        </Row>
        <Block>
          <div data-setting={t("compactLimitSetting")}>
            <p className="text-[0.875rem] text-text-primary">{t("compactLimitSetting")}</p>
            <p className="mb-3 mt-0.5 max-w-[80ch] text-[0.8125rem] leading-5 text-text-secondary">{t("compactLimitHint")}</p>
            <CompactLimitField
              key={String(settings.compactLimit)}
              limit={settings.compactLimit ?? null}
              onChange={(compactLimit) => onUpdate({ compactLimit })}
              t={t}
            />
          </div>
        </Block>
      </Group>

      <SamplingPresets presets={settings.samplingPresets ?? []} onUpdate={onUpdate} t={t} />

      <Group title={t("constrainedToolCalls")}>
        <Row label={t("constrainedToolCalls")} description={t("constrainedToolCallsHint")}>
          <Toggle
            checked={settings.constrainedToolCalls}
            onChange={(constrainedToolCalls) => onUpdate({ constrainedToolCalls })}
            label={t("constrainedToolCalls")}
          />
        </Row>
      </Group>
    </Page>
  );
}

/** One installed model: name and size up front, how it fits this computer, and the file behind it
 * once opened. */
function InstalledRow({
  entry,
  displayName,
  usedBy,
  loaded,
  onUnload,
  onRemove,
  t,
}: {
  entry: InstalledModel;
  displayName?: string;
  usedBy: string[];
  /** Chat or Code runs it, so it cannot be removed. */
  loaded: boolean;
  onUnload: () => Promise<void>;
  onRemove: () => void;
  t: (key: string) => string;
}) {
  const [open, setOpen] = useState(false);
  const [switching, setSwitching] = useState(false);
  const [confirmingRemove, setConfirmingRemove] = useState(false);
  const name = displayName || displayModelName(entry.name);
  const abilities = entry.capabilities.filter((ability) => ABILITY_LABELS[ability]);
  const detailsId = `model-details-${entry.name.replace(/[^\w-]/g, "-")}`;

  return (
    <div className="px-[var(--row-inset,1rem)] py-3">
      <div className="flex items-center gap-3">
        <button
          type="button"
          onClick={() => setOpen((current) => !current)}
          aria-expanded={open}
          aria-controls={detailsId}
          aria-label={fill(t("showModelDetails"), { model: name })}
          className="-mx-1 flex min-w-0 items-center gap-3 rounded-sm px-1 text-start outline-none focus-visible:ring-2 focus-visible:ring-focus"
        >
          <ModelIcon model={entry.name} name={name} size="w-5 h-5" />
          <span className="min-w-0">
            <span className="flex items-center gap-2 text-[0.875rem] leading-5 text-text-primary">
              <span className="truncate">{name}</span>
              <CapabilityIcons capabilities={entry.capabilities} t={t} />
              <Icon
                name="caret-down"
                size={12}
                className={`flex-shrink-0 text-text-tertiary transition-transform ${open ? "rotate-180" : ""}`}
              />
            </span>
            <span className="mt-0.5 flex flex-wrap items-center gap-x-2 gap-y-1 text-[0.75rem] leading-4 text-text-secondary">
              <span className="tabular-nums">{[formatBytes(entry.size), quantizationOf(entry.name)].filter(Boolean).join(" · ")}</span>
              {usedBy.map((label) => (
                <Badge key={label} strong>
                  {label}
                </Badge>
              ))}
            </span>
          </span>
        </button>

        {loaded && (
          <UiButton
            variant="secondary"
            size="dense"
            disabled={switching}
            icon={switching ? <Icon name="circle-notch" size={12} className="animate-spin" /> : undefined}
            onClick={() => {
              setSwitching(true);
              onUnload().finally(() => setSwitching(false));
            }}
            aria-label={`${t("unloadModelShort")} ${name}`}
          >
            {switching ? t("unloadingModel") : t("unloadModelShort")}
          </UiButton>
        )}
        <button
          type="button"
          onClick={() => setConfirmingRemove(true)}
          aria-label={`${t("remove")} ${name}`}
          title={t("remove")}
          className="rounded-sm p-2 text-text-tertiary outline-none transition-colors hover:bg-surface-raised hover:text-danger focus-visible:ring-2 focus-visible:ring-focus disabled:opacity-30 disabled:hover:bg-transparent disabled:hover:text-text-tertiary"
        >
          <Icon name="trash" size={16} />
        </button>
      </div>
      {confirmingRemove && (
        <ConfirmDialog
          title={fill(t("removeModelTitle"), { name })}
          body={t("removeModelBody")}
          confirmLabel={t("remove")}
          cancelLabel={t("cancel")}
          onCancel={() => setConfirmingRemove(false)}
          onConfirm={() => {
            setConfirmingRemove(false);
            onRemove();
          }}
        />
      )}

      {open && (
        <dl
          id={detailsId}
          className="mt-3 grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 rounded-sm bg-surface-raised px-3 py-2.5 text-[0.75rem] leading-4"
        >
          <dt className="text-text-secondary">{t("modelFile")}</dt>
          <dd className="min-w-0 break-all font-mono text-text-primary">{entry.name}</dd>
          {entry.format === "mlx" && (
            <>
              <dt className="text-text-secondary">{t("modelFormat")}</dt>
              <dd className="text-text-primary">MLX</dd>
            </>
          )}
          {entry.family && (
            <>
              <dt className="text-text-secondary">{t("modelFamily")}</dt>
              <dd className="text-text-primary">{entry.family}</dd>
            </>
          )}
          {Boolean(entry.contextLength) && (
            <>
              <dt className="text-text-secondary">{t("contextCeiling")}</dt>
              <dd className="text-text-primary">{formatContextCeiling(entry.contextLength!)}</dd>
            </>
          )}
          {abilities.length > 0 && (
            <>
              <dt className="text-text-secondary">{t("modelAbilities")}</dt>
              <dd className="text-text-primary">{abilities.map((ability) => t(ABILITY_LABELS[ability])).join(", ")}</dd>
            </>
          )}
        </dl>
      )}
    </div>
  );
}
