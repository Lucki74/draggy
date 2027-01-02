import { createContext } from "react";
import type { ResearchRunView } from "../research/runView";
import { replaceMarks, type CitedPage } from "../research/webMarks";
import { hostnameOf } from "../utils";
import type { SearchStep } from "../types";

/** The research run a reply cites, so `[n1]` in its text can name a source. Null outside research. */
export const CitationContext = createContext<ResearchRunView | null>(null);

export function runOf(steps: SearchStep[]): ResearchRunView | null {
  for (let at = steps.length - 1; at >= 0; at -= 1) {
    if (steps[at].type === "research_run" && steps[at].researchRun) return steps[at].researchRun!;
  }
  return null;
}

/** The pages the reply read, for the marks `[s1.2]` in an ordinary answer. */
export const CitedPagesContext = createContext<CitedPage[]>([]);

/** The pages of a reply, each once, though a long page may have been read in parts. */
export function pagesOf(steps: SearchStep[]): CitedPage[] {
  const pages = new Map<string, CitedPage>();
  for (const { cited } of steps) if (cited && !pages.has(cited.id)) pages.set(cited.id, cited);
  return [...pages.values()];
}

const MOST_SITE_CHARS = 30;

/** The site a page came from. Of a long name the end stays, as that is the part its owner can't choose freely. */
export function siteNameOf(page: CitedPage): string {
  const site = hostnameOf(page.url).replace(/^www\./, "");
  return site.length > MOST_SITE_CHARS ? `…${site.slice(1 - MOST_SITE_CHARS)}` : site;
}

/** A reply for the clipboard or a file: each mark as links to its pages, which read the same outside Draggy. */
export function withSourceLinks(text: string, steps: SearchStep[]): string {
  const pages = pagesOf(steps);
  if (pages.length === 0) return text;
  return replaceMarks(text, (ids) => {
    const links = ids.flatMap((id) => {
      const page = pages.find((candidate) => candidate.id === id);
      return page ? [`[${siteNameOf(page)}](${page.url.replace(/[()\s]/g, (char) => `%${char.charCodeAt(0).toString(16)}`)})`] : [];
    });
    return links.length > 0 ? ` (${links.join(", ")})` : "";
  });
}
