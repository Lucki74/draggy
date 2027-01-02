import { useEffect, useState } from "react";
import { isDarkTheme } from "./mermaid";

const themeKey = () => `${isDarkTheme() ? "d" : "l"}${document.body.style.getPropertyValue("--surface-canvas")}`;
const textSize = () => document.documentElement.style.fontSize;

/** What `read` says, read again when the class or style of the element changes. */
function useStyleOf(element: HTMLElement, read: () => string): string {
  const [value, setValue] = useState(read);
  useEffect(() => {
    const observer = new MutationObserver(() => setValue(read()));
    observer.observe(element, { attributes: true, attributeFilter: ["class", "style"] });
    return () => observer.disconnect();
  }, [element, read]);
  return value;
}

/** Changes with the page's theme, so what is drawn with it is drawn again in the new colours. */
export const useThemeKey = (): string => useStyleOf(document.body, themeKey);

/** The text size of the settings, as the root has it. */
export const useTextSize = (): string => useStyleOf(document.documentElement, textSize);
