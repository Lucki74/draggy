import { invoke } from "@tauri-apps/api/core";
import { logSwallow } from "../logger";

/** Opens an address in the system browser through the opener plugin. */
export function openExternal(url: string): void {
  invoke("plugin:opener|open_url", { url }).catch((error: unknown) => logSwallow("links", error, "the link stays unopened"));
}

/** A Ctrl or Shift click on a web, mail or phone link in the main window goes to the system browser, as the
 * opener plugin's link script sent it before that script was turned off for the Browser pane. */
export function sendModifierClicksOut(target: Window = window): () => void {
  const onClick = (event: MouseEvent) => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.altKey) return;
    if (!event.ctrlKey && !event.shiftKey) return;
    const link = event.composedPath().find((node): node is HTMLAnchorElement => node instanceof HTMLAnchorElement && Boolean(node.href));
    if (!link || !["http:", "https:", "mailto:", "tel:"].includes(new URL(link.href).protocol)) return;
    event.preventDefault();
    openExternal(link.href);
  };
  target.addEventListener("click", onClick);
  return () => target.removeEventListener("click", onClick);
}
