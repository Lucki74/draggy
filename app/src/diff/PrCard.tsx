import { useEffect, useState } from "react";
import { Icon } from "../ui/icons/Icon";
import { Button } from "../ui/Button";
import { ExternalLink } from "../ui/ExternalLink";
import { everyVisible } from "../clock";
import { logRendererError } from "../logger";
import type { GithubCheck, GithubPrCard } from "../types";
import { backendError } from "../backendErrors";

interface PrCardProps {
  workspaceId: string;
  /** The branch the project is on; the card looks again when it changes. */
  branch?: string | null;
  t: (key: string) => string;
  /** Sends a message in the chat, so the fix runs as an ordinary turn. */
  onSendMessage?: (prompt: string) => void;
}

/** How often the card looks again, since checks finish and pull requests open without the app hearing of it. */
const REFRESH_MS = 30_000;

const FAILED = new Set(["failure", "timed_out", "startup_failure", "action_required"]);

const failed = (check: GithubCheck) => FAILED.has(check.conclusion ?? "");

const iconOf = (check: GithubCheck) =>
  check.status !== "completed" ? "circle-notch" : failed(check) ? "x-circle" : "check-circle";

/** The open pull request of the project's branch, with its checks and a button that hands a failing log to the agent.
 * Hidden when GitHub is not signed in or the branch has no pull request. */
export function PrCard({ workspaceId, branch, t, onSendMessage }: PrCardProps) {
  const key = `${workspaceId}\n${branch ?? ""}`;
  const [found, setFound] = useState<{ key: string; pr: GithubPrCard | null } | null>(null);
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    const github = window.draggy?.github;
    if (!github) return;
    let live = true;
    let asking = false;
    const look = async () => {
      if (asking) return;
      asking = true;
      try {
        const reply = await github.pr(workspaceId);
        // GitHub out of reach for a moment says nothing new, so the card stays as it was.
        if (live && reply.success) setFound({ key, pr: reply.pr ?? null });
      } catch (error) {
        logRendererError("diff", "pull request card failed", error);
      } finally {
        asking = false;
      }
    };
    const onFocus = () => void look();
    onFocus();
    window.addEventListener("focus", onFocus);
    const stop = everyVisible(onFocus, REFRESH_MS);
    return () => {
      live = false;
      stop();
      window.removeEventListener("focus", onFocus);
    };
  }, [workspaceId, key]);

  // What was found for another branch or project is not this one's.
  const pr = found?.key === key ? found.pr : null;
  if (!pr) return null;

  const failing = pr.checks.filter(failed);
  const running = pr.checks.some((check) => check.status !== "completed");

  const fixCi = async () => {
    const github = window.draggy?.github;
    if (!github || !onSendMessage) return;
    setBusy(true);
    setProblem(null);
    try {
      const reply = await github.ciLog(workspaceId, pr.repo, pr.number);
      if (reply.success && reply.log) {
        onSendMessage(t("githubFixPrompt").replace("{number}", String(pr.number)).replace("{log}", reply.log));
      } else setProblem(backendError(reply.error) || t("githubFailed"));
    } catch (error) {
      logRendererError("diff", "CI log failed", error);
      setProblem(backendError(error));
    } finally {
      setBusy(false);
    }
  };

  const summary = failing.length
    ? t("githubChecksFailed").replace("{count}", String(failing.length))
    : running
      ? t("githubChecksRunning")
      : pr.unread
        ? t("githubChecksUnread")
        : pr.checks.length
          ? t("githubChecksPassed")
          : t("githubNoChecks");

  return (
    <div data-testid="github-pull" className="px-2 py-1.5 flex flex-col gap-1.5 border-b border-rule bg-surface-base flex-shrink-0 text-xs">
      <div className="flex items-center gap-1.5 min-w-0">
        <Icon name="git-branch" size={14} className="text-text-secondary flex-shrink-0" />
        <ExternalLink href={pr.url} className="truncate text-text-primary hover:underline" title={pr.title}>
          #{pr.number} {pr.title}
        </ExternalLink>
        {pr.draft && <span className="text-text-tertiary flex-shrink-0">{t("githubDraft")}</span>}
        <Icon name="arrow-square-out" size={12} className="text-text-tertiary flex-shrink-0" />
      </div>
      <div className="flex flex-wrap items-center gap-1.5 text-text-secondary">
        <span>{summary}</span>
        {failing.some((check) => check.actions) && onSendMessage && (
          <Button size="dense" variant="secondary" disabled={busy} onClick={() => void fixCi()}>
            {t("githubFixCi")}
          </Button>
        )}
      </div>
      {pr.checks.length > 0 && (
        <ul className="flex flex-col gap-0.5">
          {pr.checks.map((check) => (
            <li key={check.id} className="flex items-center gap-1.5 min-w-0">
              <Icon name={iconOf(check)} size={12} className={failed(check) ? "text-danger flex-shrink-0" : "text-text-tertiary flex-shrink-0"} />
              <ExternalLink href={check.url} className="truncate text-text-secondary hover:underline">
                {check.name}
              </ExternalLink>
            </li>
          ))}
        </ul>
      )}
      {problem && <div className="text-danger">{problem}</div>}
    </div>
  );
}
