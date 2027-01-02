import { useState } from "react";
import SandboxSetUpDialog from "../settings/SandboxSetUpDialog";
import { UNAVAILABLE, sandboxFailureText } from "../settings/sandboxFailure";
import { commandSandbox, refreshSandbox, setUpSandbox, useGitNotice, useSandbox } from "../app/sandbox";
import type { SandboxGitOff } from "../types";

const megabytes = (bytes: number) => Math.ceil(bytes / 1_000_000);
const LINK_BUTTON =
  "text-text-primary underline underline-offset-2 decoration-rule-strong hover:decoration-current disabled:opacity-60";

/** Puts `value` in for `{name}`. A function replacer, since a string one would expand `$&` from a guest's path. */
const fill = (text: string, name: string, value: string) => text.replace(`{${name}}`, () => value);

function gitOffText(t: (key: string) => string, off: SandboxGitOff): string {
  switch (off.reason) {
    case "unpinned":
      return fill(t("sandboxGitOffUnpinned"), "path", off.path);
    case "away":
      return fill(t("sandboxGitOffAway"), "path", off.path);
    case "unreadable":
      return fill(fill(t("sandboxGitOffUnreadable"), "file", off.file), "error", off.error);
  }
}

/** Names each git repository a sandbox command made or changed in the open project, and why Draggy's git is off.
 * Nothing is deleted: the user decides, since git run there by an editor or a terminal could run what it holds. */
export function SandboxGitNotice({ t }: { t: (key: string) => string }) {
  const notice = useGitNotice();
  if (!notice) return null;
  return (
    <div role="status" className="mb-2 px-1 text-[0.8125rem] text-danger">
      {notice.planted.map((path) => (
        <span key={`planted:${path}`} className="block">
          {fill(t("sandboxGitPlanted"), "path", path)}
        </span>
      ))}
      {notice.changed.map((path) => (
        <span key={`changed:${path}`} className="block">
          {fill(t("sandboxGitChanged"), "path", path)}
        </span>
      ))}
      {notice.more > 0 && <span className="block">{fill(t("sandboxGitMore"), "count", String(notice.more))}</span>}
      {notice.gitOff && <span className="block">{gitOffText(t, notice.gitOff)}</span>}
    </div>
  );
}

/** Says why no sandbox runs the model's commands and offers the setup where that is what is missing. Also says that a
 * setup runs or why it failed, and why a sandbox that is set up did not start or answer. */
export function SandboxNotice({
  t,
  yolo = false,
  onOpenSettings,
}: {
  t: (key: string) => string;
  yolo?: boolean;
  /** Opens the Sandbox page, which has the tools to pick and the rest of the controls. */
  onOpenSettings?: () => void;
}) {
  const sandbox = useSandbox();
  const { status, checking, bootFailure, bootGitAway } = sandbox;
  const failure = sandboxFailureText(sandbox, t);
  const [asking, setAsking] = useState(false);
  const commands = commandSandbox(status, yolo, sandbox);
  const settings = onOpenSettings && (
    <>
      {" "}
      <button type="button" onClick={onOpenSettings} className={LINK_BUTTON}>
        {t("sandboxOpenSettings")}
      </button>
    </>
  );
  if (commands === "vm" && bootFailure !== null) {
    return (
      <div role="status" className="mb-2 px-1 text-[0.8125rem] text-danger">
        {bootGitAway === null
          ? `${t("sandboxBootFailed")} ${bootFailure}`
          : fill(t("sandboxBootGitAway"), "path", bootGitAway)}
        {settings}
      </div>
    );
  }
  if (commands === "settingUp") {
    return <div role="status" className="mb-2 px-1 text-[0.8125rem] text-text-secondary">{t("sandboxSettingUp")}</div>;
  }
  if (commands === "failed" && failure !== null) {
    return (
      <div role="status" className="mb-2 px-1 text-[0.8125rem] text-text-secondary">
        <span className="text-danger">{`${t("sandboxSetupFailed")} ${failure}`}</span>
        {` ${t("sandboxSetupFailedAsks")} `}
        <button type="button" onClick={() => void setUpSandbox()} className={LINK_BUTTON}>
          {t("sandboxTryAgain")}
        </button>
        {settings}
      </div>
    );
  }
  if (status.state === "loading" || status.state === "macos" || status.state === "ready") return null;

  const host = commands === "host";
  // The launcher check is kept for the app's run, so after the user allows it only an explicit fresh check sees it.
  const retry = status.state === "failed" || (status.state === "unavailable" && status.reason === "launcherBlocked");
  const text =
    status.state === "failed"
      ? `${t(host ? "sandboxNoAnswerYolo" : "sandboxNoAnswer")} ${status.error}`
      : `${t(host ? "sandboxFallbackYolo" : "sandboxFallback")} ${
          status.state === "missing"
            ? t("sandboxMissing").replace("{size}", String(megabytes(status.bytes)))
            : t(UNAVAILABLE[status.reason])
        }`;
  return (
    <div role="status" className="mb-2 px-1 text-[0.8125rem] text-text-secondary">
      {text}
      {retry && (
        <>
          {" "}
          <button type="button" disabled={checking} onClick={() => void refreshSandbox(true)} className={LINK_BUTTON}>
            {checking ? t("sandboxChecking") : t("sandboxTryAgain")}
          </button>
        </>
      )}
      {(status.state === "missing" || status.state === "needsWsl") && (
        <>
          {" "}
          <button
            type="button"
            onClick={() => setAsking(true)}
            className={LINK_BUTTON}
          >
            {t(status.state === "needsWsl" ? "sandboxWslSetUp" : "sandboxSetUp")}
          </button>
        </>
      )}
      {failure !== null && <span className="block text-danger">{`${t("sandboxSetupFailed")} ${failure}`}</span>}
      {settings}
      {asking && <SandboxSetUpDialog onClose={() => setAsking(false)} t={t} />}
    </div>
  );
}
