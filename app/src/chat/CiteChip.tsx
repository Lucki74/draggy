import { useContext, type ReactNode } from "react";
import { Icon } from "../ui";
import { hostnameOf } from "../utils";
import { uiText } from "../i18n";
import { CitationContext } from "./citationContext";
import { resolveCitation } from "../research/runView";
import { SourceCard } from "./SourceCard";
import { useSourceCard } from "./useSourceCard";
import { SourceMark } from "./SourceMark";

/** The text of a citation marker back to its reference: "[n3]" gives "n3", "[2]" gives "2". */
function citeRef(children: ReactNode): string {
  const text = Array.isArray(children) ? children.join("") : String(children ?? "");
  return text.replace(/^\[|\]$/g, "");
}

/** A mark in the text: a page of an ordinary answer or a note of a report. */
export function CiteChip({ children }: { children?: ReactNode }) {
  const ref = citeRef(children);
  return ref.startsWith("s") ? <SourceMark reference={ref} /> : <NoteChip reference={ref} />;
}

/** `[n1]` in a report as a small numbered chip with the source, date and supporting quote on hover. */
function NoteChip({ reference: ref }: { reference: string }) {
  const run = useContext(CitationContext);
  const t = uiText;
  const { anchor, card } = useSourceCard<HTMLButtonElement>();
  const cite = run ? resolveCitation(run, ref) : null;
  // Outside a research reply, or for an id the run does not have, the marker stays as written.
  if (!cite) return <>{`[${ref}]`}</>;
  const host = hostnameOf(cite.source.url);
  const title = cite.source.title === cite.source.url ? host : cite.source.title;

  return (
    <>
      <button
        {...anchor}
        type="button"
        onClick={() => window.open(cite.source.url, "_blank")}
        aria-label={`${t("citeSource").replace("{n}", String(cite.n))}: ${title}`}
        className="mx-0.5 inline-flex h-[18px] min-w-[18px] -translate-y-px items-center justify-center rounded-pill border border-rule bg-surface-raised px-1 align-baseline text-[0.6875rem] font-medium leading-none tabular-nums text-text-secondary outline-none hover:border-rule-strong hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus"
      >
        {cite.n}
      </button>
      <SourceCard {...card} className="w-72 gap-1">
        <span className="block break-words text-[0.8125rem] font-medium text-text-primary">{title}</span>
        <span className="block truncate text-text-tertiary">
          {[host, cite.source.published?.slice(0, 10)].filter(Boolean).join(" · ")}
        </span>
        <span className="block break-words italic">{cite.quote}</span>
        <span className={`flex items-center gap-1 ${cite.verified ? "text-ok" : "text-text-tertiary"}`}>
          <Icon name={cite.verified ? "check-circle" : "warning-circle"} size={12} />
          {t(cite.verified ? "citeVerified" : "citeNotVerified")}
        </span>
      </SourceCard>
    </>
  );
}
export default CiteChip;
