import { useCallback, useEffect, useEffectEvent, useMemo, useRef, useState, type ReactNode } from "react";
import { Icon } from "../ui/icons/Icon";
import { Menu, type MenuEntry } from "../ui/Menu";
import { createViewWatcher, ViewWatcherContext } from "../chat/viewWatcher";
import { CHANGE_COLOR, CHANGE_LETTER, changePath } from "../project/gitView";
import { FileChanges } from "./FileChanges";
import { InBlocks } from "./InBlocks";
import { SplitDiffView } from "./SplitDiffView";
import { UnifiedDiffView } from "./UnifiedDiffView";
import { GitGraph } from "./GitGraph";
import { TaskBar } from "./TaskBar";
import { PrCard } from "./PrCard";
import type { GitBranch, GitCommit, GitFileChange, GitStatus, TaskWorktree } from "../types";
import { logRendererError, logRendererEvent, logSwallow } from "../logger";
import { backendError } from "../backendErrors";

/** Where a project on another computer is asked. It knows neither its history nor changes without whitespace. */
export type GitSource = Pick<NonNullable<Window["draggy"]>["git"], "changes" | "status" | "branches" | "checkout">;

export interface DiffPaneProps {
  workspaceId: string;
  rootPath?: string | null;
  initialFile?: string | null;
  gitStatus?: GitStatus | null;
  t: (key: string) => string;
  onOpenFile?: (path: string) => void;
  onClose?: () => void;
  width?: number;
  /** Set when the project is a task worktree, to merge it back or drop it. */
  task?: TaskWorktree | null;
  onTaskDone?: () => void;
  onOpenParent?: () => void;
  onSendMessage?: (prompt: string) => void;
  /** Set on a paired device, whose project is on the computer. */
  source?: GitSource;
  /** Under the files, such as a commit button. */
  footer?: ReactNode;
}

/** How many file rows are built at once, and how tall a closed one is. */
const FILES = { whole: 300, rowHeight: 33 };

/** Split needs room for two columns of code. */
const SPLIT_MIN_WIDTH = 700;

const extensionOf = (path: string) => {
  const name = path.split("/").pop() ?? path;
  const dot = name.lastIndexOf(".");
  return dot > 0 ? name.slice(dot + 1).slice(0, 4).toUpperCase() : "";
};

function FileRow({
  change,
  open,
  split,
  onToggle,
  onOpen,
  load,
  lettered,
  t,
}: {
  change: GitFileChange;
  open: boolean;
  split: boolean;
  onToggle: () => void;
  onOpen?: () => void;
  load: (change: GitFileChange) => Promise<string | null>;
  /** Says how a file changed while its lines are not counted. */
  lettered: boolean;
  t: (key: string) => string;
}) {
  const { path } = change;
  const deleted = change.kind === "deleted";
  const slash = path.lastIndexOf("/");
  const name = path.slice(slash + 1);
  const folder = slash > 0 ? path.slice(0, slash) : "";

  return (
    <div data-testid="review-file" className="border-b border-rule">
      <div className="group flex items-center gap-2 px-3 h-8 text-xs hover:bg-surface-raised/60">
        <button type="button" aria-expanded={open} onClick={onToggle} className="flex-1 min-w-0 flex items-center gap-2 text-start">
          <span className="w-8 flex-shrink-0 text-center font-mono text-[0.5625rem] font-semibold text-text-tertiary">{extensionOf(path)}</span>
          <span className={`flex-shrink-0 max-w-[60%] truncate text-text-primary ${deleted ? "line-through" : ""}`} title={change.from ? `${change.from} → ${path}` : path}>
            {name}
          </span>
          <span className="flex-1 min-w-0 truncate text-text-tertiary" dir="rtl">
            {folder}
          </span>
          <span className="flex-shrink-0 flex gap-1 font-mono text-[0.6875rem] tabular-nums">
            {lettered && change.added === undefined && <span style={{ color: CHANGE_COLOR[change.kind] }}>{CHANGE_LETTER[change.kind]}</span>}
            {change.added !== undefined && <span className="text-ok">+{change.added}</span>}
            {change.removed !== undefined && <span className="text-danger">-{change.removed}</span>}
          </span>
          <Icon name={open ? "caret-down" : "caret-right"} size={12} className="flex-shrink-0 text-text-tertiary" />
        </button>
        {onOpen && !deleted && (
          <button
            type="button"
            onClick={onOpen}
            title={t("openFile")}
            aria-label={t("openFile")}
            className="grid size-6 place-items-center rounded-xs text-text-tertiary hover:text-text-primary opacity-0 group-hover:opacity-100 focus:opacity-100"
          >
            <Icon name="arrow-square-out" size={13} />
          </button>
        )}
      </div>
      {open && (
        <div className="border-t border-rule bg-surface-canvas">
          <FileChanges change={change} load={load} t={t}>
            {/* A file with one side has nothing to put beside it. */}
            {(file) => (split && !file.created && !file.deleted ? <SplitDiffView fileDiff={file} /> : <UnifiedDiffView fileDiff={file} />)}
          </FileChanges>
        </div>
      )}
    </div>
  );
}

/** The working changes, or one commit's, as a list of files that open into their diffs, over the graph. */
export function DiffPane({
  workspaceId,
  rootPath,
  initialFile,
  gitStatus: initialGitStatus,
  t,
  onOpenFile,
  width = 600,
  task,
  onTaskDone,
  onOpenParent,
  onSendMessage,
  source,
  footer,
}: DiffPaneProps) {
  const git = source ?? window.draggy?.git;
  const [liveGitStatus, setLiveGitStatus] = useState<GitStatus | null>(null);
  const gitStatus = liveGitStatus ?? initialGitStatus ?? null;

  const [commit, setCommit] = useState<GitCommit | null>(null);
  const [files, setFiles] = useState<GitFileChange[]>([]);
  const [left, setLeft] = useState({ skipped: 0, uncounted: 0 });
  const [loading, setLoading] = useState(() => Boolean(git));
  const [error, setError] = useState<string | null>(null);
  const [reloads, setReloads] = useState(0);

  const [split, setSplit] = useState(false);
  const [hideWhitespace, setHideWhitespace] = useState(false);
  const [expanded, setExpanded] = useState<Set<string> | null>(null);
  const [searching, setSearching] = useState(false);
  const [query, setQuery] = useState("");
  const [branches, setBranches] = useState<GitBranch[]>([]);

  // The dock's stored width misses a maximized pane, so the pane measures itself.
  const root = useRef<HTMLDivElement>(null);
  const [watcher] = useState(() => createViewWatcher({ root: "[data-testid=review-list]", margin: 600, keep: 20 }));
  const [measured, setMeasured] = useState<number | null>(null);
  useEffect(() => {
    const node = root.current;
    if (!node || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(([entry]) => setMeasured(entry.contentRect.width));
    observer.observe(node);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    if (!git) return;
    let live = true;
    git.changes(workspaceId, { commit: commit?.hash, ignoreWhitespace: hideWhitespace }).then(
      (res) => {
        if (!live) return;
        if (res?.success) {
          setFiles(res.files ?? []);
          setLeft({ skipped: res.skipped ?? 0, uncounted: res.uncounted ?? 0 });
          setError(null);
        } else setError(backendError(res?.error) || t("gitNoDiff"));
        setLoading(false);
      },
      (err) => {
        if (!live) return;
        setError(backendError(err));
        setLoading(false);
      },
    );
    return () => {
      live = false;
    };
  }, [git, workspaceId, commit, hideWhitespace, reloads, t]);

  // A source that is new after each status must not ask for the next one.
  const readStatus = useEffectEvent(() => git?.status(workspaceId));
  useEffect(() => {
    if (reloads === 0) return;
    let live = true;
    readStatus()?.then(
      (res) => live && res?.success && setLiveGitStatus(res),
      (err) => logSwallow("diff", err, "keep the last known status"),
    );
    return () => {
      live = false;
    };
  }, [workspaceId, reloads]);

  const refresh = useCallback(() => {
    setLoading(true);
    setReloads((n) => n + 1);
  }, []);

  const loadAlone = useCallback(
    async (change: GitFileChange) => {
      const query = { commit: commit?.hash, path: change.path, from: change.from, ignoreWhitespace: hideWhitespace };
      try {
        const res = await git?.changes(workspaceId, query);
        return res?.files?.find((file) => file.path === change.path)?.diff ?? null;
      } catch (err) {
        logRendererError("diff", "reading one file failed", err);
        return null;
      }
    },
    [git, workspaceId, commit, hideWhitespace],
  );

  const shown = useMemo(() => {
    const needle = query.trim().toLowerCase();
    return needle ? files.filter((file) => file.path.toLowerCase().includes(needle)) : files;
  }, [files, query]);

  // Until the user opens or closes a file, the one asked for (or the first) starts open.
  const openSet = useMemo(() => {
    if (expanded) return expanded;
    const first = initialFile && files.some((file) => file.path === initialFile) ? initialFile : files[0]?.path;
    return new Set(first && !commit ? [first] : []);
  }, [expanded, files, initialFile, commit]);

  const toggle = (path: string) => {
    const next = new Set(openSet);
    if (next.has(path)) next.delete(path);
    else next.add(path);
    setExpanded(next);
  };

  const allOpen = shown.length > 0 && shown.every((file) => openSet.has(file.path));
  const canSplit = (measured || width) >= SPLIT_MIN_WIDTH;

  const showCommit = (next: GitCommit | null) => {
    setCommit(next);
    setExpanded(null);
    setLoading(true);
  };

  const loadBranches = () => {
    git?.branches(workspaceId).then(
      (res) => res?.success && setBranches(res.branches ?? []),
      (err) => logSwallow("diff", err, "the branch menu stays empty"),
    );
  };

  const checkout = async (name: string) => {
    try {
      const res = await git?.checkout(workspaceId, name);
      if (!res?.success) {
        logRendererEvent("diff", "WARN", "branch switch refused");
        setError(backendError(res?.error) || t("gitSwitchFailed"));
        return;
      }
      showCommit(null);
      refresh();
    } catch (err) {
      logRendererError("diff", "branch switch failed", err);
      setError(backendError(err));
    }
  };

  const branch = gitStatus?.detached ? t("gitDetached") : (gitStatus?.branch ?? "HEAD");
  const branchItems: MenuEntry[] =
    branches.length === 0
      ? [{ type: "heading", id: "none", label: t("gitNoBranches") }]
      : branches.map((item) => ({
          id: item.name,
          label: item.name,
          checked: item.current,
          title: item.upstream,
          onSelect: () => {
            if (!item.current) void checkout(item.name);
          },
        }));

  const moreItems: MenuEntry[] = [
    {
      id: "split",
      label: t("reviewSplit"),
      toggle: true,
      checked: split && canSplit,
      disabled: !canSplit,
      onSelect: () => setSplit(!split),
    },
    ...(source ? [] : [{ id: "whitespace", label: t("reviewHideWhitespace"), toggle: true, checked: hideWhitespace, onSelect: () => setHideWhitespace(!hideWhitespace) }]),
    { type: "separator", id: "sep" },
    {
      id: "expand",
      label: t(allOpen ? "reviewCollapseAll" : "reviewExpandAll"),
      onSelect: () => setExpanded(new Set(allOpen ? [] : shown.map((file) => file.path))),
    },
  ];

  // A file that is kept back has changed too.
  const changed = files.length + left.skipped;
  const groups = useMemo(() => [shown], [shown]);
  const fileRow = (change: GitFileChange) => {
    const { path } = change;
    return (
      <FileRow
        key={path}
        change={change}
        open={openSet.has(path)}
        split={split && canSplit}
        onToggle={() => toggle(path)}
        onOpen={onOpenFile && !commit ? () => onOpenFile(rootPath ? changePath(rootPath, path) : path) : undefined}
        load={loadAlone}
        lettered={Boolean(source)}
        t={t}
      />
    );
  };

  const tool = "p-[5px] rounded-xs text-text-secondary hover:text-text-primary hover:bg-surface-raised";

  return (
    <div ref={root} className="flex flex-col h-full bg-surface-canvas overflow-hidden select-none">
      <div className="min-h-9 px-2 py-1 flex flex-wrap items-center gap-x-2 gap-y-1 border-b border-rule bg-surface-base flex-shrink-0 text-xs">
        <Menu
          label={t("gitSwitchBranch")}
          items={branchItems}
          onOpenChange={(next) => next && loadBranches()}
          trigger={(props) => (
            <button {...props} type="button" title={branch} className="min-w-0 flex items-center gap-1.5 px-1.5 py-0.5 rounded-xs hover:bg-surface-raised">
              <Icon name="git-branch" size={14} className="text-text-secondary flex-shrink-0" />
              <span className="font-semibold text-text-primary truncate">{branch}</span>
              <Icon name="caret-down" size={10} className="text-text-tertiary flex-shrink-0" />
            </button>
          )}
        />
        {(gitStatus?.ahead ?? 0) > 0 && (
          <span className="inline-flex items-center gap-0.5 text-[0.6875rem] text-text-secondary" title={t("gitAhead")}>
            <Icon name="arrow-up" size={12} />
            {gitStatus?.ahead}
          </span>
        )}
        {(gitStatus?.behind ?? 0) > 0 && (
          <span className="inline-flex items-center gap-0.5 text-[0.6875rem] text-text-secondary" title={t("gitBehind")}>
            <Icon name="arrow-down" size={12} />
            {gitStatus?.behind}
          </span>
        )}
        <span className="text-[0.6875rem] text-text-tertiary whitespace-nowrap">
          {changed === 0 ? t("gitClean") : t("gitChangedFiles").replace("{count}", String(changed))}
        </span>
        <div className="ms-auto flex items-center gap-0.5 flex-shrink-0">
          <button
            type="button"
            aria-pressed={searching}
            onClick={() => {
              setSearching(!searching);
              setQuery("");
            }}
            title={t("search")}
            aria-label={t("search")}
            className={tool}
          >
            <Icon name="magnifying-glass" size={14} />
          </button>
          <Menu
            label={t("more")}
            align="end"
            items={moreItems}
            trigger={(props) => (
              <button {...props} type="button" title={t("more")} aria-label={t("more")} className={tool}>
                <Icon name="dots-three" size={14} />
              </button>
            )}
          />
          <button type="button" onClick={refresh} title={t("refresh")} aria-label={t("refresh")} className={tool}>
            <Icon name="arrow-clockwise" size={14} />
          </button>
        </div>
      </div>

      {task && (
        <TaskBar
          key={workspaceId}
          workspaceId={workspaceId}
          task={task}
          t={t}
          onDone={() => onTaskDone?.()}
          onOpenParent={() => onOpenParent?.()}
          onSendMessage={onSendMessage}
        />
      )}

      <PrCard workspaceId={workspaceId} branch={gitStatus?.branch} t={t} onSendMessage={onSendMessage} />

      {searching && (
        <div className="px-2 py-1.5 border-b border-rule bg-surface-base flex-shrink-0">
          <input
            autoFocus
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key !== "Escape") return;
              // Taken here, or it would stop the running answer too.
              event.preventDefault();
              event.stopPropagation();
              setSearching(false);
              setQuery("");
            }}
            placeholder={t("reviewFilter")}
            aria-label={t("reviewFilter")}
            className="w-full h-7 px-2 rounded-xs border border-rule bg-surface-canvas text-xs text-text-primary outline-none focus:border-accent"
          />
        </div>
      )}

      {commit && (
        <div className="px-2 py-1 flex items-center gap-2 border-b border-rule bg-surface-base flex-shrink-0 text-xs">
          <button
            type="button"
            onClick={() => showCommit(null)}
            className="flex-shrink-0 flex items-center gap-1 px-2 py-0.5 rounded-pill border border-rule text-text-secondary hover:text-text-primary"
          >
            <Icon name="arrow-left" size={12} />
            {t("reviewBack")}
          </button>
          <code className="flex-shrink-0 font-mono text-[0.6875rem] text-text-tertiary">{commit.short}</code>
          <span className="flex-1 min-w-0 truncate text-text-primary" title={commit.subject}>
            {commit.subject}
          </span>
        </div>
      )}

      <div data-testid="review-list" className="flex-1 min-h-0 overflow-y-auto overflow-x-hidden select-text">
        {loading ? (
          <div className="flex items-center justify-center p-8 text-text-secondary text-xs">
            <Icon name="circle-notch" size={18} className="animate-spin me-2" />
            <span>{t("gitCheckingStatus")}</span>
          </div>
        ) : error ? (
          <div className="p-6 text-center text-danger text-xs">{error}</div>
        ) : shown.length === 0 ? (
          <div className="p-8 text-center text-text-tertiary text-xs">{t(changed === 0 ? "gitClean" : "gitNoDiff")}</div>
        ) : (
          <ViewWatcherContext.Provider value={watcher}>
            <InBlocks groups={groups} {...FILES}>
              {(rows) => rows.map(fileRow)}
            </InBlocks>
          </ViewWatcherContext.Provider>
        )}
      </div>

      {!loading && !error && (left.uncounted > 0 || left.skipped > 0) && (
        <div className="px-3 py-1.5 border-t border-rule bg-surface-base flex-shrink-0 text-[0.6875rem] text-text-secondary">
          {left.uncounted > 0 && <p>{t("reviewUncounted").replace("{count}", String(left.uncounted))}</p>}
          {left.skipped > 0 && <p>{t("reviewSkipped").replace("{count}", String(left.skipped))}</p>}
        </div>
      )}

      {!source && <GitGraph workspaceId={workspaceId} t={t} reloadKey={reloads} selected={commit?.hash ?? null} onSelect={showCommit} />}
      {footer}
    </div>
  );
}
export default DiffPane;
