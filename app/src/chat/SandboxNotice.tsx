import { useState } from "react";
import { ConfirmDialog } from "../settings/Controls";
import { installSandbox, useSandbox } from "../app/sandbox";

const megabytes = (bytes: number) => Math.ceil(bytes / 1_000_000);

const UNAVAILABLE = {
  arch: "sandboxUnavailableArch",
  noKvm: "sandboxUnavailableNoKvm",
  kvmDenied: "sandboxUnavailableKvmDenied",
  noLauncher: "sandboxUnavailableNoLauncher",
  noLibkrun: "sandboxUnavailableNoLibkrun",
} as const;

/** Linux, when no sandbox VM can run the model's commands: says why, and offers the download when that is all
 * that is missing. Until then every command asks first, except in YOLO, which asks for none. Also says why a
 * VM that is set up did not boot. */
export function SandboxNotice({ t, yolo = false }: { t: (key: string) => string; yolo?: boolean }) {
  const { status, installing, failure, bootFailure } = useSandbox();
  const [asking, setAsking] = useState(false);
  if (status.state === "ready" && bootFailure !== null) {
    return <div role="status" className="mb-2 px-1 text-[13px] text-danger">{`${t("sandboxBootFailed")} ${bootFailure}`}</div>;
  }
  if (status.state === "none" || status.state === "ready") return null;

  const reason =
    status.state === "missing"
      ? t("sandboxMissing").replace("{size}", String(megabytes(status.bytes)))
      : t(UNAVAILABLE[status.reason]);
  return (
    <div role="status" className="mb-2 px-1 text-[13px] text-text-secondary">
      {t(yolo ? "sandboxFallbackYolo" : "sandboxFallback")} {reason}
      {status.state === "missing" && (
        <>
          {" "}
          <button
            type="button"
            disabled={installing}
            onClick={() => setAsking(true)}
            className="text-text-primary underline underline-offset-2 decoration-rule-strong hover:decoration-current disabled:opacity-60"
          >
            {installing ? t("sandboxInstalling") : t("sandboxSetUp")}
          </button>
        </>
      )}
      {failure !== null && <span className="block text-danger">{`${t("sandboxSetupFailed")} ${failure}`}</span>}
      {asking && status.state === "missing" && (
        <ConfirmDialog
          title={t("sandboxConfirmTitle")}
          body={t("sandboxConfirmBody").replace("{size}", String(megabytes(status.bytes)))}
          confirmLabel={t("sandboxConfirmDownload")}
          cancelLabel={t("cancel")}
          tone="primary"
          onConfirm={() => {
            setAsking(false);
            void installSandbox();
          }}
          onCancel={() => setAsking(false)}
        />
      )}
    </div>
  );
}
