import { useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button, ConfirmDialog, Group, Row, Toggle } from "./Controls";
import { formatBytes } from "../formatBytes";
import { fill } from "../onboarding/text";
import type { AppSettings } from "../types";
import { swallowed } from "../logger";
import { backendError } from "../backendErrors";

type Translate = (key: string) => string;
type Status = Awaited<ReturnType<NonNullable<NonNullable<Window["draggy"]>["risk"]>["status"]>>;

/** Smart approvals: a local risk model lets low-risk sandboxed commands run without asking. The model downloads only
 * after a yes, and the group is hidden where no ONNX Runtime build exists, as on an Intel Mac. */
export default function SmartApprovalsGroup({
  settings,
  onUpdate,
  t,
}: {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  t: Translate;
}) {
  const [risk] = useState(() => (typeof window === "undefined" ? undefined : window.draggy?.risk));
  const [status, setStatus] = useState<Status | null>(null);
  const [confirming, setConfirming] = useState(false);
  const [percent, setPercent] = useState<number | null>(null);
  const [failure, setFailure] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    void risk
      ?.status()
      .then((next) => live && setStatus(next))
      .catch(swallowed("settings", "without a status the group stays hidden, as where the model cannot run"));
    return () => {
      live = false;
    };
  }, [risk]);

  if (!risk || !status?.supported) return null;
  const enabled = settings.smartApprovals === true && status.installed;

  const install = async () => {
    setFailure(null);
    setPercent(0);
    const stop = risk.onProgress(({ done, total }) => setPercent(Math.floor((done * 100) / Math.max(total, 1))));
    try {
      const result = await risk.install();
      if (result.success) onUpdate({ smartApprovals: true });
      else setFailure(backendError(result.error));
    } catch (error) {
      setFailure(backendError(error));
    } finally {
      stop();
      setPercent(null);
      setStatus(await risk.status().catch(swallowed("settings", "the last status stays shown", status)));
    }
  };

  const remove = async () => {
    onUpdate({ smartApprovals: false });
    const result = await risk.remove().catch(swallowed("settings", "the removal shows as failed", { success: false, error: "" }));
    if (!result.success) setFailure(backendError(result.error));
    setStatus(await risk.status().catch(swallowed("settings", "the last status stays shown", status)));
  };

  const description =
    percent !== null
      ? fill(t("smartApprovalsInstalling"), { percent: String(percent) })
      : failure !== null
        ? `${t("smartApprovalsFailed")} ${failure}`.trim()
        : t("smartApprovalsHint");

  return (
    <Group title={t("smartApprovals")}>
      <Row label={t("smartApprovals")} description={description}>
        <Toggle
          checked={enabled}
          disabled={percent !== null}
          onChange={(on) => {
            if (!on) onUpdate({ smartApprovals: false });
            else if (status.installed) onUpdate({ smartApprovals: true });
            else setConfirming(true);
          }}
          label={t("smartApprovals")}
        />
      </Row>
      {status.installed && percent === null && (
        <Row label={t("smartApprovalsRemove")} description={status.model}>
          <Button onClick={() => void remove()}>
            <Icon name="trash" size={16} />
            {t("smartApprovalsRemove")}
          </Button>
        </Row>
      )}
      {confirming && (
        <ConfirmDialog
          title={t("smartApprovalsDownloadTitle")}
          body={fill(t("smartApprovalsDownloadBody"), {
            model: status.model,
            size: formatBytes(status.size ?? 0, settings.language),
          })}
          confirmLabel={t("smartApprovalsDownload")}
          cancelLabel={t("cancel")}
          tone="primary"
          onCancel={() => setConfirming(false)}
          onConfirm={() => {
            setConfirming(false);
            void install();
          }}
        />
      )}
    </Group>
  );
}
