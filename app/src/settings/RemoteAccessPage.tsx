import { useEffect, useState } from "react";
import { useShowWhenSought } from "./reveal";
import { Block, Button, FIELD, Group, Page, Row, Segmented, Select, Toggle } from "./Controls";
import { workspaceLabel } from "../workspaces";
import { swallowed } from "../logger";
import { qrSource } from "../remote/chats";
import type { AppSettings, RemoteStatus, Workspace } from "../types";

interface RemoteAccessPageProps {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  workspaces: Workspace[];
  t: (key: string) => string;
}

const NOTE = "text-[0.8125rem] leading-5 text-text-tertiary";

function countdown(ms: number): string {
  const seconds = Math.min(600, Math.ceil(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** Settings > Remote access: a phone or tablet paired over an end-to-end encrypted relay carries a Draggy
 * chat. The app dials no relay until the user starts pairing or has a paired device. */
export default function RemoteAccessPage({ settings, onUpdate, workspaces, t }: RemoteAccessPageProps) {
  const api = window.draggy?.remote;
  const [status, setStatus] = useState<RemoteStatus | null>(null);
  const [relay, setRelay] = useState<string | null>(null);
  const [advanced, setAdvanced] = useState(false);
  useShowWhenSought([t("remoteCustomRelay")], () => setAdvanced(true));
  const [copied, setCopied] = useState("");
  const [failure, setFailure] = useState("");
  const [now, setNow] = useState(() => Date.now());
  const accept = (next: RemoteStatus) => {
    setNow(Date.now());
    setStatus(next);
  };

  useEffect(() => {
    if (!api) return;
    let cancelled = false;
    api
      .status()
      .then((next) => {
        if (!cancelled) accept(next);
      })
      .catch(swallowed("settings", "the main process already logged this call"));
    const off = api.onStatus(accept);
    return () => {
      cancelled = true;
      off();
    };
  }, [api]);

  const pairing = status?.pairing ?? null;
  useEffect(() => {
    if (!pairing) return;
    const timer = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(timer);
  }, [pairing]);

  if (!api) {
    return (
      <Page title={t("remoteAccess")}>
        <p className={NOTE}>{t("remoteUnavailable")}</p>
      </Page>
    );
  }

  const run = (call: Promise<RemoteStatus>) => {
    setFailure("");
    void call
      .then((next) => {
        setNow(Date.now());
        setStatus(next);
      })
      .catch((error: unknown) => setFailure(error instanceof Error ? error.message : String(error)));
  };
  const saveRelay = () => {
    if (relay === null) return;
    if (relay.trim() !== (status?.relay ?? "")) run(api.configure({ relay: relay.trim() }));
    setRelay(null);
  };
  const copy = (url: string) => {
    void navigator.clipboard.writeText(url).then(
      () => setCopied(url),
      swallowed("settings", "clipboard may be blocked"),
    );
  };

  const enabled = status?.enabled ?? false;
  const devices = status?.devices ?? [];
  const state = !enabled
    ? t("remoteOff")
    : status?.error
      ? status.error
      : status?.connected
        ? t("remoteConnected")
        : status?.running
          ? t("remoteConnecting")
          : t("remoteIdle");
  const left = pairing ? pairing.expiresAt - now : 0;

  return (
    <Page title={t("remoteAccess")}>
      <Group>
        <Row label={t("remoteEnable")} description={state}>
          <Toggle checked={enabled} onChange={(next) => run(api.configure({ enabled: next }))} />
        </Row>
        <Block>
          {!pairing ? (
            <Button tone="primary" onClick={() => run(api.pairStart())} disabled={!enabled}>
              {t("remotePair")}
            </Button>
          ) : (
            <div className="space-y-3">
              {left <= 0 ? (
                <>
                  <p className={NOTE}>{t("remoteExpired")}</p>
                  <Button tone="primary" onClick={() => run(api.pairStart())}>
                    {t("remoteNewCode")}
                  </Button>
                </>
              ) : !status?.connected ? (
                !status?.error && <p className={NOTE}>{state}</p>
              ) : (
                <>
                  <img src={qrSource(pairing.qrSvg)} alt={t("remoteQrAlt")} className="h-48 w-48 rounded-md bg-white p-2" />
                  <p className="text-[0.8125rem] leading-5 text-text-secondary">{t("remoteScanOrOpen")}</p>
                  <div className="flex items-center gap-2">
                    <input
                      aria-label={t("remoteLink")}
                      readOnly
                      value={pairing.url}
                      onFocus={(e) => e.target.select()}
                      className={`${FIELD} min-w-0 flex-1 font-mono text-[0.75rem]`}
                    />
                    <Button onClick={() => copy(pairing.url)}>
                      {t(copied === pairing.url ? "remoteCopied" : "copyLink")}
                    </Button>
                  </div>
                  <p className={NOTE}>{t("remoteExpiresIn").replace("{time}", countdown(left))}</p>
                </>
              )}
              <Button onClick={() => run(api.pairCancel())}>{t("cancel")}</Button>
            </div>
          )}
          {failure && <p className="mt-2 text-[0.8125rem] leading-5 text-danger">{failure}</p>}
        </Block>
      </Group>

      <Group title={t("remotePaired")}>
        {devices.length === 0 ? (
          <Block>
            <p className={NOTE}>{t("remoteNoPaired")}</p>
          </Block>
        ) : (
          <>
            {devices.map((device) => (
              <Row
                key={device.id}
                label={device.name}
                description={device.online ? t("remoteOnline") : t("remotePairedOn").replace("{date}", new Date(device.pairedAt).toLocaleDateString())}
              >
                <div className="flex flex-wrap items-center gap-2">
                  <Select
                    label={`${t("remoteProject")} ${device.name}`}
                    value={device.workspaceId ?? ""}
                    options={[
                      { id: "", label: t("remoteProjectHelp") },
                      ...workspaces.filter((one) => one.kind === "project" && Boolean(one.rootPath)).map((one) => ({ id: one.id, label: workspaceLabel(one, t) })),
                    ]}
                    onChange={(workspaceId) => {
                      void api
                        .assignWorkspace(device.id, workspaceId || undefined)
                        .then(accept)
                        .catch((error: unknown) =>
                          setFailure(error instanceof Error ? error.message : String(error)),
                        );
                    }}
                  />
                  <Button tone="danger" onClick={() => run(api.revoke(device.id))}>
                    {t("remoteRevoke")}
                  </Button>
                </div>
              </Row>
            ))}
            <Block>
              <Button tone="danger" onClick={() => run(api.revokeAll())}>
                {t("remoteRevokeAll")}
              </Button>
            </Block>
          </>
        )}
      </Group>

      <Group title={t("remoteChats")}>
        <Row label={t("remoteProject")} description={t("remoteProjectHelp")}>
          <Select
            label={t("remoteProject")}
            value={settings.remoteWorkspaceId}
            options={workspaces.filter((one) => one.kind === "project" && Boolean(one.rootPath)).map((one) => ({ id: one.id, label: workspaceLabel(one, t) }))}
            onChange={(remoteWorkspaceId) => onUpdate({ remoteWorkspaceId })}
          />
        </Row>
        <Row label={t("remoteMode")}>
          <Segmented
            value={settings.remoteMode}
            options={[
              { id: "chat", label: t("chatMode") },
              { id: "code", label: t("codeMode") },
            ]}
            onChange={(remoteMode) => onUpdate({ remoteMode })}
            label={t("remoteMode")}
          />
        </Row>
      </Group>

      <Button onClick={() => setAdvanced((open) => !open)} expanded={advanced}>
        {t("remoteAdvanced")}
      </Button>
      {advanced && (
        <Group>
          <Row label={t("remoteCustomRelay")}>
            <input
              aria-label={t("remoteCustomRelay")}
              type="url"
              autoComplete="off"
              spellCheck={false}
              value={relay ?? status?.relay ?? ""}
              placeholder={status?.defaultRelay}
              onChange={(e) => setRelay(e.target.value)}
              onBlur={saveRelay}
              onKeyDown={(e) => e.key === "Enter" && saveRelay()}
              className={`${FIELD} font-mono text-[0.75rem]`}
            />
          </Row>
        </Group>
      )}
    </Page>
  );
}
