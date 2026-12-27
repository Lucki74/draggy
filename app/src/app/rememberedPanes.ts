import { filePathOf, terminalIdOf, type DockLayout, type PaneId } from "./dockLayout";

/** The panes the Views menu opens. A shell ends with the app, so what is remembered is "terminal", not its tab. */
export const VIEW_PANES = ["files", "diff", "browser", "terminal", "plan"] as const;
export type ViewPane = (typeof VIEW_PANES)[number];

/** The menu's name for a dock tab, or null for a tab the menu does not open, such as a file. */
export function viewPaneOf(pane: PaneId): ViewPane | null {
  if (terminalIdOf(pane) !== null) return "terminal";
  return VIEW_PANES.find((one) => one === pane) ?? null;
}

/** Saved panes as a list of known names without repeats; anything else reads as none. */
export function sanitizeOpenPanes(raw: unknown): ViewPane[] {
  return Array.isArray(raw) ? VIEW_PANES.filter((pane) => raw.includes(pane)).sort((a, b) => raw.indexOf(a) - raw.indexOf(b)) : [];
}

/** Remembers a pane as the last one picked, which is the one a new chat shows in front. */
export const rememberPane = (open: readonly ViewPane[], pane: ViewPane): ViewPane[] => [...open.filter((one) => one !== pane), pane];

/** The panes of the menu that one layout has and the next does not. */
export function closedPanes(before: DockLayout, after: DockLayout): ViewPane[] {
  const open = after.panes.map(viewPaneOf);
  return VIEW_PANES.filter((pane) => before.panes.some((one) => viewPaneOf(one) === pane) && !open.includes(pane));
}

/** A pane the app opened by itself, such as the browser for a clicked link: it stays with its chat. */
export const keepWithChat = (layout: DockLayout, pane: Exclude<ViewPane, "terminal">): DockLayout => ({
  ...layout,
  ownPanes: [...(layout.ownPanes ?? []).filter((one) => one !== pane), pane],
});

/** A chat's dock with the remembered panes that can show here added, and the ones closed in another chat gone.
 * A running shell or an open file keeps its tab; a remembered terminal needs a shell, which the caller starts. */
export function withRememberedPanes(layout: DockLayout, remembered: readonly ViewPane[], canShow: (pane: ViewPane) => boolean): DockLayout {
  const stays = (pane: PaneId) => {
    const kind = viewPaneOf(pane);
    return kind === null || kind === "terminal" || remembered.includes(kind) || Boolean(layout.ownPanes?.includes(kind));
  };
  const kept = layout.panes.filter(stays);
  const added = remembered.filter((pane): pane is Exclude<ViewPane, "terminal"> => pane !== "terminal" && !kept.includes(pane as PaneId) && canShow(pane));
  if (kept.length === layout.panes.length && !added.length) return layout;
  const panes: PaneId[] = [...kept, ...added];
  const active = layout.active && panes.includes(layout.active) ? layout.active : (panes.at(-1) ?? null);
  const split = layout.split && layout.split !== active && panes.includes(layout.split) ? layout.split : null;
  return { ...layout, panes, active, split, file: (active && filePathOf(active)) ?? layout.file };
}
