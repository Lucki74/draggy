import { useEffect, useRef, useState } from "react";
import { Button, FIELD, Group, Row } from "./Controls";
import type { GithubDeviceCode } from "../types";
import { swallowed } from "../logger";
import { openExternal } from "../platform/externalLinks";

type Translate = (key: string) => string;

interface Status {
  signedIn: boolean;
  login?: string | null;
  deviceFlow: boolean;
}

/** Signs the agent in to GitHub for its pull request, comment, CI and issue tools. The token stays in the keystore on
 * the Rust side; this group only ever sees the login it belongs to. */
export default function GithubGroup({ t }: { t: Translate }) {
  const [github] = useState(() => (typeof window === "undefined" ? undefined : window.draggy?.github));
  const [status, setStatus] = useState<Status | null>(null);
  const [token, setToken] = useState("");
  const [code, setCode] = useState<GithubDeviceCode | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const poll = useRef<ReturnType<typeof setTimeout> | null>(null);

  const refresh = () =>
    void github
      ?.status()
      .then(setStatus)
      .catch(swallowed("settings", "without a status the group stays hidden"));

  useEffect(() => {
    refresh();
    return () => {
      if (poll.current) clearTimeout(poll.current);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [github]);

  if (!github || !status) return null;

  const signedIn = (login?: string) => {
    setCode(null);
    setToken("");
    setError("");
    setStatus({ ...status, signedIn: true, login: login ?? null });
  };

  const paste = async () => {
    setBusy(true);
    const result: { success: boolean; error?: string; login?: string } = await github
      .setToken(token)
      .catch(() => ({ success: false, error: t("githubFailed") }));
    setBusy(false);
    if (result.success) signedIn(result.login);
    else setError(result.error ?? t("githubFailed"));
  };

  const waitFor = (device: GithubDeviceCode, every: number) => {
    poll.current = setTimeout(async () => {
      const result = await github.devicePoll(device.deviceCode).catch(() => ({ status: "failed" as const, error: undefined }));
      if (result.status === "done") signedIn(result.login);
      else if (result.status === "pending") waitFor(device, every);
      else if (result.status === "slowDown") waitFor(device, every + 5);
      else {
        setCode(null);
        setError(result.error ?? t("githubFailed"));
      }
    }, every * 1000);
  };

  const startDevice = async () => {
    setError("");
    const result = await github.deviceStart().catch(() => ({ success: false, error: t("githubFailed"), code: undefined }));
    if (!result.success || !result.code) {
      setError(result.error ?? t("githubFailed"));
      return;
    }
    setCode(result.code);
    openExternal(result.code.verificationUri);
    waitFor(result.code, Math.max(5, result.code.interval));
  };

  const signOut = () => {
    if (poll.current) clearTimeout(poll.current);
    void github
      .signOut()
      .then(refresh)
      .catch(swallowed("settings", "the status is read again on the next visit"));
  };

  return (
    <Group title={t("githubTitle")} description={t("githubHint")}>
      {status.signedIn ? (
        <Row label={t("githubSignedIn").replace("{login}", status.login ?? "GitHub")}>
          <Button onClick={signOut}>{t("githubSignOut")}</Button>
        </Row>
      ) : (
        <>
          {status.deviceFlow && (
            <Row
              label={t("githubDevice")}
              description={code ? t("githubDeviceCode").replace("{code}", code.userCode) : t("githubDeviceHint")}
            >
              <Button tone="primary" onClick={() => void startDevice()} disabled={Boolean(code)}>
                {t("githubSignIn")}
              </Button>
            </Row>
          )}
          <Row label={t("githubAccessToken")} description={t("githubTokenHint")}>
            <div className="flex gap-2">
              <input
                type="password"
                autoComplete="off"
                spellCheck={false}
                className={FIELD}
                value={token}
                aria-label={t("githubAccessToken")}
                onChange={(event) => setToken(event.target.value)}
              />
              <Button onClick={() => void paste()} disabled={busy || !token.trim()}>
                {t("githubSave")}
              </Button>
            </div>
          </Row>
        </>
      )}
      {error && <p className="px-4 pb-3 text-[0.8125rem] text-danger">{error}</p>}
    </Group>
  );
}
