const alphaOf = (color: string) => Number(/^rgba\(.*?([\d.]+)\)$/.exec(color)?.[1] ?? 1);

/** Nothing lies over a scene. What a page puts there, buttons mostly, stands above or below it instead, and is read on
 * the ground of the page. */
export function unstackScenes(page: Document): void {
  const view = page.defaultView;
  if (!view) return;
  for (const scene of page.querySelectorAll("a-scene")) {
    for (let at: Element | null = scene; at && at !== page.body; at = at.parentElement) {
      for (const box of at.parentElement?.children ?? []) {
        const { position, backgroundColor, backgroundImage } = view.getComputedStyle(box);
        if (!/absolute|fixed/.test(position)) continue;
        const { style } = box as HTMLElement;
        for (const [name, value] of [["position", "relative"], ["inset", "auto"], ["transform", "none"]]) style.setProperty(name, value, "important");
        if (box === at) continue;
        // The scene has round corners, and a box of the page has its own.
        style.setProperty(box.compareDocumentPosition(scene) & Node.DOCUMENT_POSITION_FOLLOWING ? "margin-bottom" : "margin-top", "0.5rem", "important");
        if (backgroundImage === "none" && alphaOf(backgroundColor) < 0.5) style.setProperty("color", "var(--text)", "important");
      }
    }
  }
}
