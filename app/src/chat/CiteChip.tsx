import { useContext, useId, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { Icon } from "../ui";
import { usePlaceInWindow } from "../ui/float";
import { hostnameOf } from "../utils";
import { uiText } from "../i18n";
import { CitationContext } from "./citationContext";
import { resolveCitation } from "../research/runView";

/** The text of a citation marker back to its reference: "[n3]" gives "n3", "[2]" gives "2". */
function citeRef(children: ReactNode): string {
  const text = Array.isArray(children) ? children.join("") : String(children ?? "");
  return text.replace(/^\[|\]$/g, "");
}

/** The end of the text column: a wider card would reach under the Browser pane, which is drawn above the page. */
const columnEdge = (anchor: HTMLElement) => anchor.closest(".markdown-body")?.getBoundingClientRect().right ?? window.innerWidth;

/** `[n1]` in a report as a small numbered chip with the source, date and supporting quote on hover. */
export function CiteChip({ children }: { children?: ReactNode }) {
  const run = useContext(CitationContext);
  const t = uiText;
  const [open, setOpen] = useState(false);
  const cardId = useId();
  const chipRef = useRef<HTMLButtonElement>(null);
  const cardRef = useRef<HTMLSpanElement>(null);
  const place = usePlaceInWindow(open, chipRef, cardRef, "start", columnEdge);
  const ref = citeRef(children);
  const cite = run ? resolveCitation(run, ref) : null;
  // Outside a research reply, or for an id the run does not have, the marker stays as written.
  if (!cite) return <>{`[${ref}]`}</>;
  const host = hostnameOf(cite.source.url);
  const title = cite.source.title === cite.source.url ? host : cite.source.title;

  return (
    <>
      <button
        ref={chipRef}
        type="button"
        onClick={() => window.open(cite.source.url, "_blank")}
        onMouseEnter={() => setOpen(true)}
        onMouseLeave={() => setOpen(false)}
        // Only for the keyboard: coming back from the browser focuses the clicked mark again.
        onFocus={(event) => setOpen(event.currentTarget.matches(":focus-visible"))}
        onBlur={() => setOpen(false)}
        aria-describedby={open ? cardId : undefined}
        aria-label={`${t("citeSource").replace("{n}", String(cite.n))}: ${title}`}
        className="mx-0.5 inline-flex h-[18px] min-w-[18px] -translate-y-px items-center justify-center rounded-pill border border-rule bg-surface-raised px-1 align-baseline text-[0.6875rem] font-medium leading-none tabular-nums text-text-secondary outline-none hover:border-rule-strong hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus"
      >
        {cite.n}
      </button>
      {open &&
        // A message row clips what it holds, and so does a table, so the card is drawn over the page.
        createPortal(
          <span
            ref={cardRef}
            id={cardId}
            role="tooltip"
            style={place ?? { top: 0, left: 0 }}
            className="pointer-events-none fixed z-[110] flex w-72 max-w-[80vw] flex-col gap-1 overflow-hidden rounded-md border border-rule-strong bg-surface-base p-3 text-start text-[0.75rem] leading-5 text-text-secondary shadow-lg"
          >
            <span className="block break-words text-[0.8125rem] font-medium text-text-primary">{title}</span>
            <span className="block truncate text-text-tertiary">
              {[cite.source.site || host, cite.source.published?.slice(0, 10)].filter(Boolean).join(" · ")}
            </span>
            <span className="block break-words italic">{cite.quote}</span>
            <span className={`flex items-center gap-1 ${cite.verified ? "text-ok" : "text-text-tertiary"}`}>
              <Icon name={cite.verified ? "check-circle" : "warning-circle"} size={12} />
              {t(cite.verified ? "citeVerified" : "citeNotVerified")}
            </span>
          </span>,
          document.body,
        )}
    </>
  );
}
export default CiteChip;
