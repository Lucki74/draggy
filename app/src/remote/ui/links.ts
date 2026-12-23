/** Stands in for `platform/externalLinks` in this bundle, where a link opens on the device in hand. */
export function openExternal(url: string): void {
  window.open(url, "_blank", "noopener,noreferrer");
}
