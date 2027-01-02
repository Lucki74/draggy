import { createRoot } from "react-dom/client";
import "@fontsource-variable/geologica/wght.css";
import "@fontsource-variable/jetbrains-mono/wght.css";
import "katex/dist/katex.min.css";
import "../../index.css";
import "./remote.css";
import { applyAccent, DEFAULT_ACCENT } from "../../app/accent";
import { ErrorBoundary } from "../../ErrorBoundary";
import { setCopyHandler } from "../../utils";
import type { RemoteConnection } from "./connection";
import { openExternal, setExternalLinkHandler } from "./links";
import { RemoteApp } from "./RemoteApp";
import { DARK } from "./useScreen";

/** Takes over the page the relay loaded. The loader calls this once, with the encrypted link already open. */
export function mount(root: HTMLElement, connection: RemoteConnection) {
  const dark = window.matchMedia(DARK);
  document.body.classList.toggle("dark", dark.matches);
  applyAccent(DEFAULT_ACCENT, dark.matches);
  dark.addEventListener("change", () => applyAccent(DEFAULT_ACCENT, dark.matches));
  setExternalLinkHandler(connection.openLink ?? null);
  setCopyHandler(connection.copyText ?? null);
  document.addEventListener("click", (event) => {
    const link = (event.target as Element | null)?.closest("a[href]") as HTMLAnchorElement | null;
    if (!link || event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const href = link.getAttribute("href");
    if (!href || href.startsWith("#")) return;
    event.preventDefault();
    openExternal(link.href);
  });
  root.replaceChildren();
  createRoot(root).render(
    // Not the window's screen: the app on the PC goes on, and a phone has no title bar.
    <ErrorBoundary scope="area" className="r-app">
      <RemoteApp connection={connection} />
    </ErrorBoundary>,
  );
}
