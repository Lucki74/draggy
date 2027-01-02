import { useCallback, useEffect, useState } from "react";
import { fill } from "../onboarding/text";
import { formatBytes } from "../formatBytes";
import { uiLocale } from "../i18n";
import { swallowed } from "../logger";
import type { UnusedImageFile } from "../types";
import { Button } from "../ui/Button";
import { Icon } from "../ui/icons/Icon";
import { ConfirmDialog, Group, Row } from "./Controls";

const listOf = (names: string[], type: "conjunction" | "disjunction") =>
  new Intl.ListFormat(uiLocale(), { type }).format(names);

/** Shared picture model files that no model needs any more, with one button for all. Shows nothing when there are none. */
export default function UnusedImageFiles({ models, pulls, t }: {
  /** Both only say when to look again: after a model came or went, and when a download starts or ends. */
  models: unknown;
  pulls: number;
  t: (key: string) => string;
}) {
  const [files, setFiles] = useState<UnusedImageFile[]>([]);
  const [failed, setFailed] = useState<string[]>([]);
  const [confirming, setConfirming] = useState(false);
  const [busy, setBusy] = useState(false);
  const [moved, setMoved] = useState("");

  const look = useCallback(
    () =>
      window.draggy?.sd
        ?.unusedParts()
        .catch(swallowed("settings", "the main process already logged this call"))
        .then((found) => setFiles(found ?? [])),
    [],
  );

  useEffect(() => void look(), [look, models, pulls]);

  const size = formatBytes(files.reduce((sum, file) => sum + file.size, 0));

  const removeAll = async () => {
    const names = files.map((file) => file.filename);
    setConfirming(false);
    setBusy(true);
    const stayed = await window.draggy?.sd
      ?.removeUnusedParts(names)
      .catch(swallowed("settings", "the main process already logged this call"));
    setFailed(stayed ?? names);
    if (stayed?.length === 0) setMoved(size);
    await look();
    setBusy(false);
  };

  if (files.length === 0) {
    // The button that had the focus is gone, so the focus goes to what became of it.
    return moved ? (
      <p tabIndex={-1} ref={(node) => node?.focus()} className="text-[0.8125rem] text-text-secondary outline-none">
        {fill(t("unusedFilesMoved"), { size: moved })}
      </p>
    ) : null;
  }

  return (
    <Group title={t("unusedFiles")} description={t("unusedFilesHint")}>
      {files.map((file) => (
        <Row
          key={file.filename}
          label={file.filename}
          description={fill(t("unusedFilesFor"), { size: formatBytes(file.size), models: listOf(file.models, "disjunction") })}
        />
      ))}
      <Row
        label={fill(t("unusedFilesTotal"), { size })}
        description={
          failed.length > 0 && (
            <span role="alert" className="text-danger">
              {fill(t("unusedFilesFailed"), { files: listOf(failed, "conjunction") })}
            </span>
          )
        }
      >
        <Button variant="secondary" size="dense" loading={busy} icon={<Icon name="trash" size={14} />} onClick={() => setConfirming(true)}>
          {t("unusedFilesMove")}
        </Button>
      </Row>
      {confirming && (
        <ConfirmDialog
          title={fill(t("unusedFilesMoveTitle"), { size })}
          body={t("unusedFilesMoveBody")}
          confirmLabel={t("unusedFilesMove")}
          cancelLabel={t("cancel")}
          tone="primary"
          onCancel={() => setConfirming(false)}
          onConfirm={() => void removeAll()}
        />
      )}
    </Group>
  );
}
