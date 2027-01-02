let place: HTMLElement | null = null;

/** The one place all notices stand in, below each other. It lies above dialogs, which would keep a covered notice from
 * being closed, and only moves, so a screen reader hears each notice once. */
export function noticePlace(): HTMLElement {
  if (!place?.isConnected) {
    place = document.createElement("div");
    place.dataset.toastHost = "";
    place.className =
      "pointer-events-none fixed inset-x-0 top-[calc(var(--top-row-height,2.5rem)+0.5rem)] z-[130] flex flex-col items-center gap-2 px-4";
    document.body.append(place);
  }
  return place;
}

/** A ref for the part of the window that notices stand over, at its top. Without one they use the whole window. */
export function noticesOver(area: HTMLElement | null) {
  if (!area) return;
  const follow = () => {
    const { top, left, width } = area.getBoundingClientRect();
    Object.assign(noticePlace().style, { top: `calc(${top}px + 0.5rem)`, left: `${left}px`, width: `${width}px` });
  };
  follow();
  const observer = typeof ResizeObserver === "undefined" ? undefined : new ResizeObserver(follow);
  observer?.observe(area);
  window.addEventListener("resize", follow);
  return () => {
    observer?.disconnect();
    window.removeEventListener("resize", follow);
    noticePlace().removeAttribute("style");
  };
}
