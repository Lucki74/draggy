import Logo from "../Logo";
import { IconButton } from "../ui/IconButton";
import { Icon } from "../ui/icons/Icon";
import { WindowControls } from "./WindowControls";
import { TITLE_BAR_END, useTitleBarStart } from "./windowChrome";
import { keyLabel } from "../ui/shortcuts";

export interface TitleBarProps {
  t: (key: string) => string;
  /** Given only while a newer Draggy is available and not put off; opens Updates in Settings. */
  onOpenUpdate?: () => void;
  sidebarOpen: boolean;
  onToggleSidebar: () => void;
  dockOpen?: boolean;
  /** Given where a dock can show; opens and closes it. */
  onToggleDock?: () => void;
  /** Changed-file counts from git status, not line counts. */
  diffStats?: { added: number; modified?: number; removed: number } | null;
  onOpenDiff?: () => void;
  onOpenPlan?: () => void;
  /** "3 of 7" while a run works through a plan; opens the plan pane. */
  planProgress?: string | null;
  className?: string;
}

// Window header containing 16px dragon mark, update indicator, diff metrics and dock toggle.
export function TitleBar({
  t,
  onOpenUpdate,
  sidebarOpen,
  onToggleSidebar,
  dockOpen = false,
  onToggleDock,
  diffStats,
  onOpenDiff,
  onOpenPlan,
  planProgress,
  className = "",
}: TitleBarProps) {
  const titleBarStart = useTitleBarStart();

  return (
    <header
      data-tauri-drag-region
      className={`drag-region relative h-10 w-full flex-shrink-0 flex items-center justify-between border-b border-rule bg-surface-canvas text-text-primary select-none ${titleBarStart} ${TITLE_BAR_END} ${className}`}
    >
      {/* Left side: dragon mark, sidebar toggle and the update indicator */}
      <div data-tauri-drag-region className="flex items-center min-w-0 gap-2">
        <div data-tauri-drag-region className="w-4 h-4 shrink-0 flex items-center justify-center no-drag">
          <Logo className="w-4 h-4 text-text-primary shrink-0" />
        </div>

        <IconButton
          name="sidebar-simple"
          label={sidebarOpen ? t("hideSidebar") : t("showSidebar")}
          shortcut={keyLabel("Mod+B")}
          size="dense"
          onClick={onToggleSidebar}
          className="no-drag"
        />

        {onOpenUpdate && (
          <button
            type="button"
            onClick={onOpenUpdate}
            className="no-drag inline-flex shrink-0 items-center gap-1 px-2 py-0.5 rounded-pill text-[0.6875rem] font-medium text-accent-ink bg-surface-tint border border-rule hover:bg-surface-raised cursor-pointer transition-colors outline-none focus-visible:ring-2 focus-visible:ring-focus"
          >
            <Icon name="download-simple" size={12} />
            {t("updateToLatest")}
          </button>
        )}
      </div>

      {/* Spacer handles window dragging */}
      <div data-tauri-drag-region className="flex-1 h-full min-w-4" />

      {/* Right side: plan progress, diff indicator and dock toggle */}
      <div className="flex items-center gap-2 no-drag">
        {planProgress && (
          <button
            type="button"
            onClick={onOpenPlan}
            aria-label={`${t("plan")}: ${planProgress}`}
            title={t("plan")}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-pill text-[0.6875rem] tabular-nums text-text-secondary bg-surface-tint border border-rule hover:bg-surface-raised hover:text-text-primary cursor-pointer transition-colors"
          >
            <Icon name="circle-half" size={12} />
            {planProgress}
          </button>
        )}
        {diffStats && (diffStats.added > 0 || (diffStats.modified ?? 0) > 0 || diffStats.removed > 0) && (
          <button
            onClick={onOpenDiff}
            aria-label={t("openDiff")}
            title={t("openDiff")}
            className="inline-flex items-center gap-1 px-2 py-0.5 rounded-pill text-[0.6875rem] font-mono tabular-nums bg-surface-tint border border-rule hover:bg-surface-raised cursor-pointer transition-colors"
          >
            {diffStats.added > 0 && <span className="text-ok font-semibold">+{diffStats.added}</span>}
            {(diffStats.modified ?? 0) > 0 && (
              <span className="text-text-secondary font-semibold">~{diffStats.modified}</span>
            )}
            {diffStats.removed > 0 && (
              <span className="text-danger font-semibold">{"−"}{diffStats.removed}</span>
            )}
          </button>
        )}

        {onToggleDock && (
          <IconButton
            name="sidebar-simple"
            label={dockOpen ? t("hideRightSidebar") : t("showRightSidebar")}
            size="dense"
            onClick={onToggleDock}
            className="shrink-0 -scale-x-100"
          />
        )}
      </div>

      {/* Caption buttons sit in the 140px reserved at the right end, except on macOS */}
      <div className="absolute inset-y-0 end-0 flex">
        <WindowControls t={t} />
      </div>
    </header>
  );
}
export default TitleBar;
