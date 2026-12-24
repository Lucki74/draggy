import { NO_SANDBOX, installSandbox, installWsl, ownSandbox, useSandbox } from "../app/sandbox";
import { ConfirmDialog } from "./Controls";

const megabytes = (bytes: number) => String(Math.ceil(bytes / 1_000_000));

/** Asks before the sandbox's download, or before WSL's setup where WSL is missing, then starts it. */
export default function SandboxSetUpDialog({ onClose, t }: { onClose: () => void; t: (key: string) => string }) {
  const status = ownSandbox(useSandbox().status);
  if (status.state !== "missing" && status.state !== "needsWsl") return null;
  const wsl = status.state === "needsWsl";
  const body = wsl ? "sandboxWslConfirmBody" : NO_SANDBOX ? "sandboxConfirmBodyMac" : "sandboxConfirmBody";
  return (
    <ConfirmDialog
      title={t(wsl ? "sandboxWslConfirmTitle" : "sandboxConfirmTitle")}
      body={t(body).replace("{size}", megabytes(status.bytes))}
      confirmLabel={t(wsl ? "sandboxWslSetUp" : "sandboxConfirmDownload")}
      cancelLabel={t("cancel")}
      tone="primary"
      onCancel={onClose}
      onConfirm={() => {
        onClose();
        void (wsl ? installWsl() : installSandbox());
      }}
    />
  );
}
