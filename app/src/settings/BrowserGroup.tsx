import { useEffect, useState } from "react";
import { Badge, Button, ConfirmDialog, Group, Row, Toggle } from "./Controls";
import type { AppSettings } from "../types";
import {
  BROWSER_DRIVER_FAILURE_KEYS,
  browserDriverMegabytes,
  cancelBrowserDriver,
  installBrowserDriver,
  refreshBrowserDriver,
  removeBrowserDriver,
  useBrowserDriver,
} from "../app/browserDriver";
import { AgentBrowserFacts } from "../browser/AgentSetupCard";

type Translate = (key: string) => string;

/** Chrome for Testing for the agent's browser tools on macOS and Linux. Windows drives WebView2, so it has no row. */
export function AgentBrowserRow({ t }: { t: Translate }) {
  const { status, installing, progress, failure } = useBrowserDriver();
  const [asking, setAsking] = useState<"install" | "remove" | null>(null);
  useEffect(() => void refreshBrowserDriver(), []);
  if (status.state === "loading" || (status.state === "ready" && status.engine === "webview2")) return null;

  let description: string;
  let action: React.ReactNode = null;
  if (installing || status.state === "installing") {
    const percent = progress && progress.total > 0 ? Math.floor((progress.received / progress.total) * 100) : 0;
    description = t(progress?.phase === "extract" ? "agentBrowserUnpacking" : "agentBrowserDownloading").replace("{percent}", String(percent));
    action = <Button onClick={() => void cancelBrowserDriver()}>{t("cancel")}</Button>;
  } else if (status.state === "ready") {
    description = `Chrome for Testing ${status.version ?? ""}`.trim();
    action = (
      <div className="flex items-center gap-2">
        <Badge>{t("agentBrowserReady")}</Badge>
        <Button onClick={() => setAsking("remove")}>{t("remove")}</Button>
      </div>
    );
  } else if (status.state === "missing") {
    description = failure ? t(BROWSER_DRIVER_FAILURE_KEYS[failure]) : t("agentBrowserMissing").replace("{size}", browserDriverMegabytes(status.bytes));
    action = <Button onClick={() => setAsking("install")}>{t(failure ? "browserRetry" : "agentBrowserSetUp")}</Button>;
  } else if (status.reason === "sandbox") {
    description = t("agentBrowserNoSandbox");
    if (status.installed) action = <Button onClick={() => setAsking("remove")}>{t("remove")}</Button>;
  } else {
    description = t("agentBrowserUnavailable");
  }

  return (
    <>
      <Row label={t("agentBrowser")} description={description}>
        {action}
      </Row>
      {asking === "install" && status.state === "missing" && (
        <ConfirmDialog
          title={t("agentBrowserConfirmTitle")}
          body={t("browserSetupIntro")}
          confirmLabel={t("agentBrowserDownload")}
          cancelLabel={t("cancel")}
          tone="primary"
          onConfirm={() => {
            setAsking(null);
            void installBrowserDriver();
          }}
          onCancel={() => setAsking(null)}
        >
          <AgentBrowserFacts t={t} setup={status} />
        </ConfirmDialog>
      )}
      {asking === "remove" && (
        <ConfirmDialog
          title={t("agentBrowserRemoveTitle")}
          body={t("agentBrowserRemoveBody")}
          confirmLabel={t("remove")}
          cancelLabel={t("cancel")}
          onConfirm={() => {
            setAsking(null);
            void removeBrowserDriver();
          }}
          onCancel={() => setAsking(null)}
        />
      )}
    </>
  );
}

/** What the assistant may do in the browser pane, in Chat and in Code. */
export function BrowserGroup({ settings, onUpdate, t }: { settings: AppSettings; onUpdate: (patch: Partial<AppSettings>) => void; t: Translate }) {
  // Hidden where the agent browser cannot run, as the sandbox settings are on an Intel Mac.
  const { status: browserStatus } = useBrowserDriver();
  return (
    <Group title={t("browser")}>
      <AgentBrowserRow t={t} />
      {browserStatus.state !== "unavailable" && (
        <Row label={t("browserActions")} description={t("browserActionsHint")}>
          <Toggle label={t("browserActions")} checked={settings.browserActions !== false} onChange={(browserActions) => onUpdate({ browserActions })} />
        </Row>
      )}
    </Group>
  );
}
