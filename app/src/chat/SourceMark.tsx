import { useContext, type ReactNode } from "react";
import { ExternalLink } from "../ui/ExternalLink";
import { hostnameOf } from "../utils";
import { uiText } from "../i18n";
import type { CitedPage } from "../research/webMarks";
import { CitedPagesContext, siteNameOf } from "./citationContext";
import { SiteBadge } from "./SiteBadge";
import { SourceCard } from "./SourceCard";
import { useSourceCard } from "./useSourceCard";

/** From the parsed host on, since "https://bank.example@evil.example" only looks like the bank. */
const addressOf = (page: CitedPage) => siteNameOf(page) + page.url.replace(/^https?:\/\/[^/?#]*/i, "").replace(/\/$/, "");

/** `[s1.2]` or `[s1.2,s3.1]` after a statement: the site it comes from, with the page and its passage on hover. */
export function SourceMark({ reference }: { reference: string }) {
  const pages = useContext(CitedPagesContext);
  const { anchor, card } = useSourceCard<HTMLAnchorElement>();
  const sources = reference.split(",").flatMap((part) => {
    const [id, mark] = part.split(".");
    const page = pages.find((candidate) => candidate.id === id);
    const passages = page?.passages[Number(mark) - 1];
    return page && passages ? [{ page, passages }] : [];
  });
  // In a reply that read no page it isn't a mark but text, as in chats from before there were any.
  if (sources.length === 0) return pages.length === 0 ? <>{`[${reference}]`}</> : null;
  const first = sources[0].page;

  return (
    <>
      <ExternalLink
        {...anchor}
        href={first.url}
        aria-label={sources.map(({ page }) => `${siteNameOf(page)}: ${page.title}`).join(", ")}
        className="source-mark inline-flex h-[18px] max-w-48 -translate-y-px items-center rounded-pill bg-surface-raised px-1.5 align-middle text-[0.6875rem] font-medium leading-none text-text-secondary no-underline outline-none hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus"
      >
        <span className="truncate">{siteNameOf(first)}</span>
        {sources.length > 1 && <span data-copy-skip className="ms-1 text-text-tertiary">+{sources.length - 1}</span>}
      </ExternalLink>
      <SourceCard {...card} className="w-80 gap-3">
        {sources.map(({ page, passages }) => (
          <span key={page.id} className="flex flex-col gap-1">
            <span className="block break-words text-[0.8125rem] font-medium text-text-primary">{page.title || siteNameOf(page)}</span>
            <span className="flex items-center gap-1.5 text-text-tertiary">
              <SiteBadge hostname={hostnameOf(page.url)} small />
              <span className="truncate">{addressOf(page)}</span>
            </span>
            {passages.map((passage) => (
              <span key={passage} className="block break-words border-s-2 border-rule-strong ps-2">
                {passage}
              </span>
            ))}
          </span>
        ))}
      </SourceCard>
    </>
  );
}

/** The pages an answer has marks for, in one line under it. */
export function SourcesLine(): ReactNode {
  const used = useContext(CitedPagesContext).filter((page) => page.passages.length > 0);
  if (used.length === 0) return null;
  return (
    <div className="mt-3 flex flex-wrap items-center gap-x-3 gap-y-1 text-[0.8125rem] text-text-secondary">
      <span className="text-text-tertiary">{uiText("researchRunSourceList")}</span>
      {used.map((page) => (
        <ExternalLink key={page.id} href={page.url} title={page.title} className="inline-flex min-w-0 max-w-full items-center gap-1.5 rounded-xs outline-none hover:text-text-primary focus-visible:ring-2 focus-visible:ring-focus">
          <SiteBadge hostname={hostnameOf(page.url)} small />
          <span className="truncate">{siteNameOf(page)}</span>
        </ExternalLink>
      ))}
    </div>
  );
}
