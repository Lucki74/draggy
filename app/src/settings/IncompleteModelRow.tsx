import { useState } from "react";
import { formatBytes } from "../formatBytes";
import { displayModelName, type InstalledModel } from "../llama";
import { fill } from "../onboarding/text";
import { Button, ConfirmDialog, Row } from "./Controls";

/** A split model with some of its files missing: what it takes on the disk, and a way to remove it. */
export function IncompleteModelRow({ entry, onRemove, t }: { entry: InstalledModel; onRemove: () => void; t: (key: string) => string }) {
  const [confirming, setConfirming] = useState(false);
  const name = displayModelName(entry.name);
  return (
    <>
      <Row label={name} description={`${formatBytes(entry.size)} · ${t("modelPartsMissing")}`}>
        <Button tone="danger" onClick={() => setConfirming(true)}>
          {t("remove")}
        </Button>
      </Row>
      {confirming && (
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
      )}
    </>
  );
}
