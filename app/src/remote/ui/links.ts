import { logSwallow } from "../../logger";

let externalHandler: ((url: string) => void) | null = null;

/** Wires external links to the parent shell when this interface runs inside its sandboxed frame. */
export function setExternalLinkHandler(handler: ((url: string) => void) | null): void {
  externalHandler = handler;
}

/** Stands in for `platform/externalLinks` in this bundle, where a link opens on the device in hand. */
export function openExternal(url: string): void {
  if (externalHandler) {
    externalHandler(url);
    return;
  }
  try {
    const parsed = new URL(url);
    if (parsed.protocol === "http:" || parsed.protocol === "https:") window.open(parsed.href, "_blank", "noopener,noreferrer");
  } catch (error) {
    logSwallow("remote", error, "malformed external link ignored");
  }
}
