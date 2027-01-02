import { createPortal } from "react-dom";
import { installRiskModel, useRiskModel } from "../app/riskModel";
import { formatBytes } from "../formatBytes";
import { fill } from "../onboarding/text";
import { Button, Dialog } from "../ui";

interface SmartDownloadProps {
  open: boolean;
  onClose: () => void;
  /** Switches to Smart, after the yes to the download. */
  onPick: () => void;
  t: (key: string) => string;
}

/** The question before Smart's risk model downloads. Cancel leaves the mode as it was. */
export default function SmartDownload({ open, onClose, onPick, t }: SmartDownloadProps) {
  const { status } = useRiskModel();
  // On the page itself, so the sidebar does not lie over it.
  return createPortal(
    <Dialog
      open={open}
      onClose={onClose}
      title={t("smartDownloadTitle")}
      description={fill(t("smartDownloadBody"), { model: status?.model ?? "", size: formatBytes(status?.size ?? 0) })}
      closeLabel={t("closeDialog")}
      width={400}
      actions={
        <>
          <Button variant="secondary" onClick={onClose} data-autofocus>
            {t("cancel")}
          </Button>
          <Button
            onClick={() => {
              onClose();
              onPick();
              void installRiskModel();
            }}
          >
            {t("smartDownload")}
          </Button>
        </>
      }
    />,
    document.body,
  );
}
