import { useState } from "react";
import { fill } from "../onboarding/text";
import { formatBytes } from "../formatBytes";
import { Badge, ConfirmDialog } from "./Controls";
import type { ImageModelEntry } from "../types";
import { displayModelName, quantizationOf } from "../llama";
import { CapabilityIcons } from "../providers/CapabilityIcons";
import { ModelIcon } from "../providers/ModelIcon";
import { ListRow } from "./ListRow";

/** An installed image model. The engine that draws with it installs itself; see `useImageEngine`. */

const formatSize = (bytes: number) => formatBytes(bytes);

/** One image model in the installed list, in the same row shape as a chat model. */
export function ImageModelRow({
  entry,
  active,
  onRemove,
  t,
}: {
  entry: ImageModelEntry;
  /** It is the model that draws, as Chat and Code are for theirs. */
  active: boolean;
  onRemove: () => void;
  t: (key: string) => string;
}) {
  const [confirming, setConfirming] = useState(false);
  // Cased and trimmed like a chat model, with the quantization beside it rather than inside it.
  const title = displayModelName(entry.name).replace(/^[a-z]/, (letter) => letter.toUpperCase());
  const quantization = entry.variant || quantizationOf(entry.name);
  const name = `${title}${quantization ? ` ${quantization}` : ""}`;

  const files = entry.files.filter((file) => file.present).map((file) => file.filename);

  const confirm = confirming && (
    <ConfirmDialog
      title={fill(t("removeModelTitle"), { name })}
      body={t("removeModelBody")}
      confirmLabel={t("remove")}
      cancelLabel={t("cancel")}
      onCancel={() => setConfirming(false)}
      onConfirm={() => {
        setConfirming(false);
        onRemove();
      }}
    />
  );
  const details = (
    <dl className="grid grid-cols-[auto_1fr] gap-x-4 gap-y-1.5 rounded-sm bg-surface-raised px-3 py-2.5 text-[0.75rem] leading-4">
      <dt className="text-text-secondary">{t("modelFile")}</dt>
      <dd className="min-w-0 break-all font-mono text-text-primary">{files.join(", ") || entry.id}</dd>
      <dt className="text-text-secondary">{t("modelAbilities")}</dt>
      <dd className="text-text-primary">{t("capabilityImageGeneration")}</dd>
    </dl>
  );

  return (
    <>
      <ListRow
        title={title}
        name={name}
        leading={<ModelIcon model={entry.name} name={title} size="w-5 h-5" />}
        beside={<CapabilityIcons capabilities={["image-generation"]} t={t} />}
        details={details}
        actions={[{ id: "remove", label: t("remove"), danger: true, onSelect: () => setConfirming(true) }]}
        t={t}
      >
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          <span className="tabular-nums">{[formatSize(entry.size), quantization].filter(Boolean).join(" · ")}</span>
          {active && <Badge>{t("usedForImages")}</Badge>}
        </span>
      </ListRow>
      {confirm}
    </>
  );
}
