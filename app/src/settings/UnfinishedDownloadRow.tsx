import { useState } from "react";
import { formatBytes } from "../formatBytes";
import { displayModelName, quantizationOf } from "../llama";
import { fill } from "../onboarding/text";
import type { UnfinishedDownload } from "../unfinishedDownloads";
import { Button, ConfirmDialog, Row } from "./Controls";

/** A download that stopped partway: what it takes on the disk, a way to go on with it and one to remove it. */
export function UnfinishedDownloadRow({
  entry,
  onContinue,
  onRemove,
  t,
}: {
  entry: UnfinishedDownload;
  /** Missing when nothing says where the model came from. */
  onContinue?: () => void;
  onRemove: () => void;
  t: (key: string) => string;
}) {
  const [confirming, setConfirming] = useState(false);
  const name = displayModelName(entry.filename);
  const size = entry.size > 0 && fill(t("unfinishedDownloadSize"), { size: formatBytes(entry.size) });
  const about = [size, quantizationOf(entry.filename), !onContinue && t("unfinishedNoSource")];
  return (
    <>
      <Row label={name} description={about.filter(Boolean).join(" · ")}>
        <div className="flex flex-wrap items-center gap-3">
          {onContinue && <Button onClick={onContinue}>{t("continueDownload")}</Button>}
          <Button tone="danger" onClick={() => setConfirming(true)}>
            {t("remove")}
          </Button>
        </div>
      </Row>
      {confirming && (
        <ConfirmDialog
          title={fill(t("removeUnfinishedTitle"), { name })}
          body={t("removeUnfinishedBody")}
          confirmLabel={t("remove")}
          cancelLabel={t("cancel")}
          onCancel={() => setConfirming(false)}
          onConfirm={() => {
            setConfirming(false);
            onRemove();
          }}
        />
      )}
    </>
  );
}
