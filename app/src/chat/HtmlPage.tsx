import { useLayoutEffect, useRef } from "react";
import baseStyles from "./htmlPage.css?inline";

/** Shows a page a model wrote in a shadow root of its own, so its styles and names never meet the app's.
 * It gets an <html> and a <body> there, for the rules a page has for them. */
export function HtmlPage({ html }: { html: string }) {
  const host = useRef<HTMLDivElement>(null);

  useLayoutEffect(() => {
    if (!host.current) return;
    const root = host.current.shadowRoot ?? host.current.attachShadow({ mode: "open" });
    const base = document.createElement("style");
    base.textContent = baseStyles;
    const page = document.createElement("html");
    page.appendChild(document.createElement("body")).innerHTML = html;
    root.replaceChildren(base, page);
  }, [html]);

  return <div ref={host} />;
}
