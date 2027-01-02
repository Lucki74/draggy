import type { PixelTheme, Rect } from "./effortPixels";

/** The accent and the box's own colours, read where the canvas sits, so a themed part of the page reads right. */
export function pixelTheme(el: HTMLElement, calm: readonly Rect[] = []): PixelTheme {
    const style = getComputedStyle(el);
    const read = (name: string, other: string) => {
        const value = style.getPropertyValue(name).trim();
        return /^#[0-9a-f]{6}$/i.test(value) ? value : other;
    };
    const dark = Boolean(el.closest(".dark"));
    return {
        base: read("--ember-2", "#D55E00"),
        dark,
        text: read("--text-secondary", dark ? "#a0a0a0" : "#5a5a5a"),
        surface: read("--surface-base", dark ? "#15171c" : "#ffffff"),
        calm,
    };
}
