import { logSwallow } from "../logger";

type FileLinkOpener = (path: string) => void;
let openFileLink: FileLinkOpener | null = null;

/** Names who opens the file behind a link such as `[plane.svg](plane.svg)`. Until then such a click does nothing. */
export function provideFileLinkOpener(open: FileLinkOpener): () => void {
  openFileLink = open;
  return () => {
    if (openFileLink === open) openFileLink = null;
  };
}

/** By name, since a link inside a drawing is an SVG element of its own kind. */
const isLink = (node: EventTarget): node is Element => node instanceof Element && (node.localName === "a" || node.localName === "area");

/** The link's address when it leads to the app's own host, where only the app's page lives. Null for any other link. */
function ownAddress(link: Element): { written: string; url: URL } | null {
  const written = link.getAttribute("href") ?? link.getAttribute("xlink:href");
  if (written === null) return null;
  try {
    const url = new URL(written, document.baseURI);
    return url.protocol === location.protocol && url.host === location.host ? { written, url } : null;
  } catch (error) {
    logSwallow("links", error, "a malformed address leads nowhere");
    return null;
  }
}

/** The file a link names, without its query and fragment. The link's own text stands in for an address that names none. */
function namedFile(link: Element, { written, url }: { written: string; url: URL }): string {
  const absolute = /^[a-z][a-z\d+.-]*:|^\/\//i.test(written);
  const path = (absolute ? url.pathname.slice(1) : written).replace(/[?#].*$/s, "");
  if (!path) return link.textContent?.trim() ?? "";
  try {
    // /C:/notes.txt is how an address writes C:/notes.txt.
    return decodeURIComponent(path).replace(/^\/(?=[a-z]:[\\/])/i, "");
  } catch (error) {
    logSwallow("links", error, "a stray percent sign is part of the name");
    return path;
  }
}

function onLinkClick(event: MouseEvent): void {
  // The right button only opens the menu.
  if (event.button === 2) return;
  const link = event.composedPath().find(isLink);
  const address = link && ownAddress(link);
  if (!address) return;
  const inPage = address.written.startsWith("#");
  if (inPage && event.button === 0 && !event.ctrlKey && !event.metaKey && !event.shiftKey && !event.altKey) return;
  event.preventDefault();
  if (!inPage) openFileLink?.(namedFile(link, address));
}

const isTextField = (node: EventTarget | null) =>
  node instanceof HTMLTextAreaElement || node instanceof HTMLInputElement || (node instanceof HTMLElement && node.isContentEditable);

/** Runs after the app's own drop targets, which prevent the default for what they take. */
function refuseDrop(event: DragEvent): void {
  const kinds = event.dataTransfer?.types ?? [];
  const wouldNavigate = kinds.includes("Files") || (kinds.includes("text/uri-list") && !isTextField(event.target));
  if (event.defaultPrevented || !wouldNavigate) return;
  event.preventDefault();
  if (event.dataTransfer) event.dataTransfer.dropEffect = "none";
}

/** A relative link or a dropped file would load over the app and take unsent text with it. Neither may navigate. */
export function stayInApp(target: Window = window): () => void {
  // Capture, so a handler that stops the click cannot let the link through.
  target.addEventListener("click", onLinkClick, true);
  target.addEventListener("auxclick", onLinkClick, true);
  target.addEventListener("dragover", refuseDrop);
  target.addEventListener("drop", refuseDrop);
  return () => {
    target.removeEventListener("click", onLinkClick, true);
    target.removeEventListener("auxclick", onLinkClick, true);
    target.removeEventListener("dragover", refuseDrop);
    target.removeEventListener("drop", refuseDrop);
  };
}
