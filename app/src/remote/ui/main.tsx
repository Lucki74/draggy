import { createRoot } from "react-dom/client";
import "@fontsource-variable/geologica/wght.css";
import "@fontsource-variable/jetbrains-mono/wght.css";
import "katex/dist/katex.min.css";
import "../../index.css";
import "./remote.css";
import { applyAccent, DEFAULT_ACCENT } from "../../app/accent";
import type { RemoteConnection } from "./connection";
import { setExternalLinkHandler } from "./links";
import { RemoteApp } from "./RemoteApp";
import { DARK } from "./useScreen";

/** Takes over the page the relay loaded. The loader calls this once, with the encrypted link already open. */
export function mount(root: HTMLElement, connection: RemoteConnection) {
  const dark = window.matchMedia(DARK);
  document.body.classList.toggle("dark", dark.matches);
  applyAccent(DEFAULT_ACCENT, dark.matches);
  dark.addEventListener("change", () => applyAccent(DEFAULT_ACCENT, dark.matches));
  setExternalLinkHandler(connection.openLink ?? null);
  root.replaceChildren();
  createRoot(root).render(<RemoteApp connection={connection} />);
}
