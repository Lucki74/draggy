import { useEffect, useState } from "react";
import { useShowWhenSought } from "./reveal";
import { onSecond } from "../clock";
import { Block, Button, FIELD, Group, Page, Row, Toggle } from "./Controls";
import { useConfirm } from "./useConfirm";
import { swallowed } from "../logger";
import type { RemoteStatus } from "../types";
import { backendError } from "../backendErrors";

interface RemoteAccessPageProps {
  t: (key: string) => string;
}

const NOTE = "text-[0.8125rem] leading-5 text-text-tertiary";

/** The QR code as an image. The SVG comes from the app's own encoder, and an <img> never runs it. */
function qrSource(svg: string): string {
  return `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
}

function countdown(ms: number): string {
  const seconds = Math.min(600, Math.ceil(ms / 1000));
  return `${Math.floor(seconds / 60)}:${String(seconds % 60).padStart(2, "0")}`;
}

/** Settings > Remote access: a phone or laptop paired over an end-to-end encrypted relay drives this
 * Draggy. The app dials no relay until the user starts pairing or has a paired device. */
export default function RemoteAccessPage({ t }: RemoteAccessPageProps) {
  const api = window.draggy?.remote;
  const [status, setStatus] = useState<RemoteStatus | null>(null);
  const [relay, setRelay] = useState<string | null>(null);
  const [advanced, setAdvanced] = useState(false);
  useShowWhenSought([t("remoteCustomRelay")], () => setAdvanced(true));
  const [copied, setCopied] = useState("");
  const [failure, setFailure] = useState("");
  const [now, setNow] = useState(() => Date.now());
  const { ask, dialog } = useConfirm(t);

  useEffect(() => {
    if (!api) return;
    let cancelled = false;
    const accept = (next: RemoteStatus) => {
      setNow(Date.now());
      setStatus(next);
    };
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
  useEffect(() => (pairing ? onSecond(setNow) : undefined), [pairing]);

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
      .catch((error: unknown) => setFailure(backendError(error)));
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
      ? backendError(status.error)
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
          {failure && <p role="alert" className="mt-2 text-[0.8125rem] leading-5 text-danger">{failure}</p>}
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
                <Button
                  tone="danger"
                  onClick={() =>
                    ask({
                      title: t("remoteRevokeTitle").replace("{name}", () => device.name),
                      body: t("remoteRevokeBody"),
                      confirmLabel: t("remoteRevoke"),
                      onConfirm: () => run(api.revoke(device.id)),
                    })
                  }
                >
                  {t("remoteRevoke")}
                </Button>
              </Row>
            ))}
            <Block>
              <Button
                tone="danger"
                onClick={() =>
                  ask({
                    title: t("remoteRevokeAllTitle"),
                    body: t("remoteRevokeAllBody"),
                    confirmLabel: t("remoteRevokeAll"),
                    onConfirm: () => run(api.revokeAll()),
                  })
                }
              >
                {t("remoteRevokeAll")}
              </Button>
            </Block>
          </>
        )}
      </Group>

      {dialog}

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
