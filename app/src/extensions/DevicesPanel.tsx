import { useEffect, useState } from "react";
import { Block, Button, FIELD, Group, Row, Segmented, Select } from "../settings/Controls";
import { workspaceLabel } from "../workspaces";
import { swallowed } from "../logger";
import { qrSource } from "../remote/chats";
import type { AppSettings, RemoteStatus, Workspace } from "../types";

interface DevicesPanelProps {
  settings: AppSettings;
  onUpdate: (patch: Partial<AppSettings>) => void;
  workspaces: Workspace[];
  t: (key: string) => string;
}

/** Extensions > Devices: a phone or tablet paired over an end-to-end encrypted relay carries a Draggy
 * chat. Remote access stays off until a relay address is set and a device is paired. */
export default function DevicesPanel({ settings, onUpdate, workspaces, t }: DevicesPanelProps) {
  const api = window.draggy?.remote;
  const [status, setStatus] = useState<RemoteStatus | null>(null);
  const [relay, setRelay] = useState<string | null>(null);
  const [failure, setFailure] = useState("");
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    if (!api) return;
    let cancelled = false;
    api
      .status()
      .then((next) => {
        if (!cancelled) setStatus(next);
      })
      .catch(swallowed("extensions", "the main process already logged this call"));
    const off = api.onStatus(setStatus);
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
    return <p className="text-[0.8125rem] text-text-tertiary">{t("remoteUnavailable")}</p>;
  }

  const run = (call: Promise<RemoteStatus>) => {
    setFailure("");
    void call.then(setStatus).catch((error: unknown) => setFailure(error instanceof Error ? error.message : String(error)));
  };
  const relayValue = relay ?? status?.relay ?? "";
  const saveRelay = () => {
    run(api.configure(relayValue.trim()));
    setRelay(null);
  };

  const live = pairing !== null && pairing.expiresAt > now;
  const minutesLeft = pairing ? Math.max(0, Math.ceil((pairing.expiresAt - now) / 60000)) : 0;
  const state = !status?.relay
    ? t("remoteOff")
    : status.error
      ? status.error
      : status.connected
        ? t("remoteConnected")
        : t("remoteConnecting");
  const devices = status?.devices ?? [];

  return (
    <div className="space-y-6">
      <p className="text-[0.8125rem] leading-5 text-text-secondary">{t("remoteDescription")}</p>
      <Group title={t("remoteRelay")}>
        <Row label={t("remoteRelayAddress")} description={state}>
          <div className="flex items-center gap-2">
            <input
              aria-label={t("remoteRelayAddress")}
              type="url"
              autoComplete="off"
              spellCheck={false}
              value={relayValue}
              placeholder="wss://relay.example.org"
              onChange={(e) => setRelay(e.target.value)}
              className={`${FIELD} font-mono text-[0.75rem]`}
            />
            <Button onClick={saveRelay} disabled={relayValue.trim() === (status?.relay ?? "")}>
              {t("remoteSaveRelay")}
            </Button>
          </div>
        </Row>
        <Block>
          <p className="text-[0.8125rem] leading-5 text-text-tertiary">{t("remoteRelayHelp")}</p>
          {failure && <p className="mt-2 text-[0.8125rem] leading-5 text-danger">{failure}</p>}
        </Block>
      </Group>

      <Group title={t("remoteChats")}>
        <Row label={t("remoteProject")} description={t("remoteProjectHelp")}>
          <Select
            label={t("remoteProject")}
            value={settings.remoteWorkspaceId}
            options={workspaces.map((one) => ({ id: one.id, label: workspaceLabel(one, t) }))}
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

      <Group title={t("remotePaired")}>
        {devices.length === 0 ? (
          <Block>
            <p className="text-[0.8125rem] leading-5 text-text-tertiary">{t("remoteNoPaired")}</p>
          </Block>
        ) : (
          devices.map((device) => (
            <Row
              key={device.id}
              label={device.name}
              description={device.online ? t("remoteOnline") : t("remotePairedOn").replace("{date}", new Date(device.pairedAt).toLocaleDateString())}
            >
              <Button tone="danger" onClick={() => run(api.revoke(device.id))}>
                {t("remoteRevoke")}
              </Button>
            </Row>
          ))
        )}
        <Block>
          {live && pairing ? (
            <div className="space-y-2">
              <img src={qrSource(pairing.qrSvg)} alt={t("remoteQrAlt")} className="h-48 w-48 rounded-md bg-white p-2" />
              <p className="text-[0.8125rem] leading-5 text-text-secondary">{t("remotePairHelp").replace("{minutes}", String(minutesLeft))}</p>
              <Button onClick={() => run(api.pairCancel())}>{t("cancel")}</Button>
            </div>
          ) : (
            <div className="flex flex-wrap gap-2">
              <Button tone="primary" onClick={() => run(api.pairStart())} disabled={!status?.running}>
                {t("remotePair")}
              </Button>
              {devices.length > 0 && (
                <Button tone="danger" onClick={() => run(api.revokeAll())}>
                  {t("remoteRevokeAll")}
                </Button>
              )}
            </div>
          )}
        </Block>
      </Group>
    </div>
  );
}
