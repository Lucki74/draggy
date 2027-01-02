import { useCallback, useEffect, useState } from "react";
import { Button as BarButton } from "../ui";
import { swallowed } from "../logger";
import { savedKeysOpened } from "../providers/useProviders";
import type { KeyringProblem, KeyringStatus } from "../types";
import { Button, Group, Row, Toggle } from "./Controls";

type Translate = (key: string) => string;

const NEEDS_THE_KEY: Record<KeyringProblem, string> = {
  locked: "keyringLocked",
  unreachable: "keyringUnreachable",
  missing: "keyringMissing",
  file: "keyringFileDamaged",
};

/** Where the key to the saved keys is. Null until main answers, and where no keyring is used. */
function useKeyring() {
  const [status, setStatus] = useState<KeyringStatus | null>(null);
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let current = true;
    const read = () =>
      window.draggy?.keyring
        ?.status()
        .then((answer) => current && setStatus(answer))
        .catch(swallowed("settings", "the main process already logged this call"));
    void read();
    // Removing a key can open them too, from another page.
    const stop = window.draggy?.keyring?.onOpened?.(() => {
      void read();
      savedKeysOpened();
    });
    return () => {
      current = false;
      stop?.();
    };
  }, []);

  const run = useCallback(
    async (ask: Promise<KeyringStatus | null> | undefined) => {
      setBusy(true);
      const answer = await ask?.catch(swallowed("settings", "the main process already logged this call", null));
      setBusy(false);
      if (!answer) return;
      setStatus(answer);
      if (status?.locked && !answer.locked) savedKeysOpened();
    },
    [status],
  );

  return {
    status,
    busy,
    unlock: () => void run(window.draggy?.keyring?.unlock()),
    use: (on: boolean) => void run(window.draggy?.keyring?.use(on)),
  };
}

/** Says why the saved keys cannot be used, with a way to unlock them. Takes a row of its own above the app. */
export function KeyringNotice({ t }: { t: Translate }) {
  const { status, busy, unlock } = useKeyring();
  const [closed, setClosed] = useState(false);

  if (!status?.locked || closed) return null;
  return (
    <div role="status" className="flex flex-shrink-0 items-center gap-3 border-b border-rule bg-surface-base px-4 py-2 text-[0.8125rem] leading-5 text-text-primary">
      <p className="min-w-0 flex-1">{t(NEEDS_THE_KEY[status.locked])}</p>
      <div className="flex flex-shrink-0 gap-2">
        <BarButton variant="ghost" size="dense" onClick={() => setClosed(true)}>
          {t("dismiss")}
        </BarButton>
        <BarButton variant="secondary" size="dense" disabled={busy} onClick={unlock}>
          {t(status.locked === "locked" ? "keyringUnlock" : "retry")}
        </BarButton>
      </div>
    </div>
  );
}

/** The switch between the system's keyring and a file. Shown only where Draggy uses a keyring. */
export function KeyringGroup({ t }: { t: Translate }) {
  const { status, busy, unlock, use } = useKeyring();

  if (!status) return null;
  const problem = status.locked
    ? t(NEEDS_THE_KEY[status.locked])
    : status.wanted && !status.inKeyring && status.notMoved
      ? t("keyringNotMoved")
      : null;
  return (
    <Group title={t("savedKeys")}>
      <Row
        label={t("keyringUse")}
        description={
          <>
            <p>{t("keyringUseHint")}</p>
            {problem && (
              <p role="status" className="mt-1 text-text-primary">
                {problem}
              </p>
            )}
          </>
        }
      >
        <div className="flex items-center gap-3">
          <Toggle checked={status.wanted} disabled={busy} onChange={use} />
          {status.locked && (
            <Button disabled={busy} onClick={unlock}>
              {t(status.locked === "locked" ? "keyringUnlock" : "retry")}
            </Button>
          )}
        </div>
      </Row>
    </Group>
  );
}
