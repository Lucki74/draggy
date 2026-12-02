import { useState } from "react";
import { Icon } from "../ui/icons/Icon";
import UnifiedDiff from "../chat/UnifiedDiff";
import { logRendererError } from "../logger";
import { CHANGE_COLOR, CHANGE_LETTER, changePath } from "./gitView";
import type { GitChange, GitStatus } from "../types";

interface GitStripProps {
  status: GitStatus;
  workspaceId: string;
  root: string;
  t: (key: string) => string;
  /** Opens a changed file, in the canvas. */
  onOpenFile: (path: string) => void;
}

/** The repository at the foot of the tree: branch, upstream distance, changed files with diffs.
 * Deliberately no commit button; that stays in the user's git. */
export default function GitStrip({ status, workspaceId, root, t, onOpenFile }: GitStripProps) {
  const [open, setOpen] = useState(false);
  const [diffFor, setDiffFor] = useState<string | null>(null);
  const [diff, setDiff] = useState<{ path: string; text: string } | null>(null);
  const [loading, setLoading] = useState(false);

  const files = status.files ?? [];
  const branch = status.detached ? t("gitDetached") : (status.branch ?? "HEAD");

  const toggleDiff = async (change: GitChange) => {
    if (diffFor === change.path) {
      setDiffFor(null);
      return;
    }

    setDiffFor(change.path);
    setLoading(true);

    try {
      const result = await window.draggy?.git?.diff(
        workspaceId,
        change.path,
        change.staged && !change.unstaged,
      );
      setDiff({
        path: change.path,
        text: result?.success ? result.diff || "" : result?.error || "",
      });
    } catch (error) {
      logRendererError("project", "diff load failed", error);
      throw error;
    } finally {
      setLoading(false);
    }
  };

  return (
    <div className="border-t border-rule text-[0.6875rem]">
      <button
        type="button"
        onClick={() => setOpen((value) => !value)}
        aria-expanded={open}
        className="w-full flex items-center gap-1.5 px-3 py-2 text-start hover:bg-[var(--hover-bg)] transition-colors"
      >
        <Icon name="git-branch" size={14} className="flex-shrink-0 text-[var(--text-muted)]" />
        <span className="min-w-0 truncate font-semibold" title={branch}>
          {branch}
        </span>

        {(status.ahead ?? 0) > 0 && (
          <span className="flex items-center text-[0.625rem] text-[var(--text-muted)]" title={t("gitAhead")}>
            <Icon name="arrow-up" size={12} />
            {status.ahead}
          </span>
        )}
        {(status.behind ?? 0) > 0 && (
          <span className="flex items-center text-[0.625rem] text-[var(--text-muted)]" title={t("gitBehind")}>
            <Icon name="arrow-down" size={12} />
            {status.behind}
          </span>
        )}

        <span className="ms-auto flex-shrink-0 text-[0.625rem] text-[var(--text-muted)]">
          {files.length === 0
            ? t("gitClean")
            : t("gitChangedFiles").replace("{count}", String(files.length))}
        </span>
        {files.length > 0 && (
          <Icon
            name="caret-right"
            size={12}
            className={`flex-shrink-0 text-[var(--text-muted)] transition-transform ${
              open ? "-rotate-90" : ""
            }`}
          />
        )}
      </button>

      {open && files.length > 0 && (
        <ul className="max-h-72 overflow-y-auto pb-1">
          {files.map((change) => (
            <li key={`${change.kind}:${change.path}`}>
              <div className="group flex items-center gap-1.5 px-3 py-1 hover:bg-[var(--hover-bg)]">
                <span
                  className="w-3 flex-shrink-0 text-center text-[0.625rem] font-semibold"
                  style={{ color: CHANGE_COLOR[change.kind] }}
                  title={t(`gitKind_${change.kind}`)}
                >
                  {CHANGE_LETTER[change.kind]}
                </span>

                <button
                  type="button"
                  onClick={() => change.kind !== "deleted" && onOpenFile(changePath(root, change.path))}
                  disabled={change.kind === "deleted"}
                  title={change.path}
                  className="min-w-0 flex-1 truncate text-start disabled:line-through disabled:opacity-60"
                >
                  {change.path}
                </button>

                {change.kind !== "untracked" && (
                  <button
                    type="button"
                    onClick={() => void toggleDiff(change)}
                    aria-expanded={diffFor === change.path}
                    className="flex-shrink-0 rounded px-1 text-[0.625rem] font-medium text-text-secondary opacity-0 group-hover:opacity-100 focus:opacity-100 hover:text-[var(--text-main)]"
                  >
                    {t("gitShowDiff")}
                  </button>
                )}
              </div>

              {diffFor === change.path && (
                <div className="px-2 pb-2">
                  {loading || diff?.path !== change.path ? (
                    <Icon name="circle-notch" size={16} className="mx-auto my-2 animate-spin text-[var(--text-muted)]" />
                  ) : diff.text ? (
                    <UnifiedDiff diff={diff.text} maxHeight={240} />
                  ) : (
                    <p className="px-1 text-[0.625rem] text-[var(--text-muted)]">{t("gitNoDiff")}</p>
                  )}
                </div>
              )}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
