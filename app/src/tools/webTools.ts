import type { ToolContext, ToolSpec } from "./registry";
import { logRendererEvent } from "../logger";
import type { SearchResult } from "../types";
import { SOURCE_KINDS, type SourceKind } from "../research/run";
import { recordRead, recordReading, recordSearch, repeatedSearch, runFooter, spendCall } from "../research/session";
import { toolFlags } from "../agent/permissions";

export const api = () => window.draggy;

export const webEnabled = (environment: { webMode: string }) => environment.webMode !== "off";

/** How many empty searches before searching is switched off for the turn. A model that gets one
 * empty answer rewords the same question indefinitely. */
const SEARCH_FAILURE_BUDGET = 3;

/** What a gathering tool says once the research run has used its budget. */
const runSpent = (tool: string, ctx: ToolContext) =>
  `TOOL RESULT (${tool}): Gathering has ended for the reason below. Stop gathering, call finish_research and write the report from your notes.${runFooter(ctx)}`;

/** Asks for a mark after each statement from a page. It comes with the page, so a turn that reads none pays nothing. */
const markRequest = (id: string) => `Source id: ${id}. In your answer, put [${id}] after each fact from this page, also in lists and tables.\n`;

const SEARCH_MEMO = "search:asked";

const SEARCH_FAILURES = "search:failures";

function searchMemo(context: ToolContext): Map<string, string> {
  const existing = context.memo.get(SEARCH_MEMO) as Map<string, string> | undefined;
  if (existing) return existing;
  const fresh = new Map<string, string>();
  context.memo.set(SEARCH_MEMO, fresh);
  return fresh;
}

/** The host without a leading www., so the model can weigh a source by where it comes from. */
function domainOf(url: string): string {
  try {
    return new URL(url).hostname.toLowerCase().replace(/^www\./, "");
  } catch {
    return "";
  }
}

/** One key for a search in any script, so case and punctuation make no new search. `+` and `#` stay, as C++ and C# are
 * not C. A query of signs alone keeps them, or every such query would share the empty key. */
function normaliseQuery(query: string): string {
  const words = query.toLowerCase().replace(/[^\p{L}\p{N}\p{M}+#]+/gu, " ").trim();
  return words || query.trim();
}

/** Source tag, year, authors and DOI lines for papers, wiki and code results. */
function resultExtras(result: SearchResult): string {
  const lines = [
    result.source ? `Source: ${result.source}` : "",
    result.year ? `Year: ${result.year}` : "",
    result.authors ? `Authors: ${result.authors}` : "",
    result.doi ? `DOI: ${result.doi}` : "",
  ].filter(Boolean);
  return lines.length > 0 ? `\n${lines.join("\n")}` : "";
}

const searchWeb: ToolSpec = {
  name: "search_web",
  annotations: toolFlags({ readOnly: true, idempotent: true, openWorld: true }),
  group: "web",
  description:
    "Search and return a list of results with titles, URLs and snippets. The source parameter picks where: web (default), papers (academic, with year, authors and DOI), wiki (Wikipedia and Wikidata) or code (GitHub, npm, PyPI, crates.io).",
  parameters: {
    query: { type: "string", description: "The search query." },
    source: { type: "string", description: "web (default), papers, wiki or code." },
  },
  required: ["query"],
  usage:
    '{"query": "your search query", "source": "papers"} → a list of results from that source',
  available: webEnabled,
  run: async (args, ctx) => {
    const query = String(args.query);
    const asked = searchMemo(ctx);
    const wanted = String(args.source ?? "web").trim().toLowerCase();
    const kind: SourceKind = (SOURCE_KINDS as string[]).includes(wanted) ? (wanted as SourceKind) : "web";
    const key = kind === "web" ? normaliseQuery(query) : `${kind}:${normaliseQuery(query)}`;

    const repeat = asked.get(key);
    if (repeat !== undefined) {
      return `TOOL RESULT (search_web): You already searched for "${query}" in this turn. Here is what it returned, unchanged:
${repeat}

Do not search for this again. Use what you have, or read one of the URLs.`;
    }

    const earlier = await repeatedSearch(ctx, query, kind);
    if (earlier) {
      return `TOOL RESULT (search_web): This research already ran a search like "${query}". It found:\n${earlier.join("\n") || "(nothing)"}\n\nSearch for a different sub-question, or read one of these.${runFooter(ctx)}`;
    }
    if (await spendCall(ctx)) return runSpent("search_web", ctx);

    // Read fresh after the search too: searches run side by side, and a count taken before the await
    // would let each one overwrite the others.
    const failureCount = () => (ctx.memo.get(SEARCH_FAILURES) as number) ?? 0;
    if (failureCount() >= SEARCH_FAILURE_BUDGET) {
      return `TOOL RESULT (search_web): The last few searches came back empty or failed, so searching has been switched off for this reply. Do not call search_web again. Answer from your notes and your own knowledge and say plainly which parts you could not check.`;
    }

    const stepId = ctx.newId();
    ctx.pushStep({
      id: stepId,
      type: "searching",
      tool: "search_web",
      content: `${ctx.t("searchingFor")} **${query}**`,
      isComplete: false,
    });

    try {
      const outcome = kind === "web" ? await api()?.searchWebDetailed(query) : await api()?.searchSource(query, kind);

      if (!outcome) {
        ctx.patchStep(stepId, { isComplete: true, type: "error" });
        ctx.syncSteps();
        return `TOOL RESULT (search_web): Web search is unavailable in this build. Answer from your own knowledge.`;
      }

      const { results, status } = outcome;

      if (results.length === 0) {
        if (status !== "blocked" && status !== "unavailable") await recordSearch(ctx, query, [], kind);
        const failures = failureCount();
        ctx.memo.set(SEARCH_FAILURES, failures + 1);
        ctx.patchStep(stepId, { isComplete: true, type: "error" });
        ctx.syncSteps();

        const remaining = SEARCH_FAILURE_BUDGET - failures - 1;

        // An engine that will not answer is an outage, not evidence that
        // nothing exists. Saying so stops the model inventing more queries.
        if (status === "blocked") {
          return `TOOL RESULT (search_web): The search was blocked: the engines asked for a CAPTCHA or refused automated requests (tried ${outcome.tried.join(", ") || "none"}). This is temporary and says nothing about whether the subject exists.${remaining > 0 ? " Retry later or rephrase the question once; do not conclude that nothing exists." : " Answer from your own knowledge and say which parts you could not check."}`;
        }

        if (status === "unavailable") {
          return `TOOL RESULT (search_web): No search engine would answer just now (tried ${outcome.tried.join(", ") || "none"}). This is a temporary outage, not a sign that nothing exists on the subject.${remaining > 0 ? " Do not reword the question; if you retry at all, wait for a different question." : " Answer from your own knowledge and say which parts you could not check."}`;
        }

        return `TOOL RESULT (search_web): No results for "${query}".${remaining > 0 ? " Try one clearly different query, using fewer and more common words." : " Stop searching and answer from your own knowledge."}`;
      }

      // A hit clears the run of failures: the engines are evidently working.
      ctx.memo.set(SEARCH_FAILURES, 0);

      ctx.patchStep(stepId, {
        isComplete: true,
        content: `${ctx.t("searchedFor")} **${query}**`,
      });
      ctx.pushStep({
        id: ctx.newId(),
        type: "results",
        content: `${ctx.t("searchResultsFor")} **${query}**${outcome.provider ? ` · ${outcome.provider}` : ""}`,
        isComplete: true,
        results,
      });

      const summary = results
        .slice(0, 8)
        .map(
          (result, index) =>
            `[Result #${index + 1}] ${result.title}
Domain: ${domainOf(result.url)}
URL: ${result.url}${resultExtras(result)}
Snippet: ${result.snippet}`,
        )
        .join("\n\n");

      asked.set(key, summary);
      await recordSearch(ctx, query, results.map((result) => result.url), kind);

      return `TOOL RESULT (search_web, via ${outcome.provider ?? "unknown"}):
${summary}

${runFooter(ctx) ? `Read the most relevant URL(s) with read_url, then call add_note for each useful page.${runFooter(ctx)}` : "Read the most relevant URL(s) with read_url when you need the full text. If you already have enough to answer, stop calling tools and reply."}`;
    } catch (error) {
      ctx.memo.set(SEARCH_FAILURES, failureCount() + 1);
      ctx.patchStep(stepId, { isComplete: true, type: "error" });
      ctx.syncSteps();
      const reason = error instanceof Error ? error.message : String(error);
      logRendererEvent("renderer.tools", "ERROR", "search_web failed", {
        error: error instanceof Error ? error.name : "Error",
        message: reason,
        failures: failureCount(),
      }, ctx.correlationId);
      return `TOOL RESULT (search_web): The search could not be run (${reason}). Answer from your own knowledge.`;
    }
  },
};

const readUrl: ToolSpec = {
  name: "read_url",
  annotations: toolFlags({ readOnly: true, idempotent: true, openWorld: true }),
  group: "web",
  description: "Read a web page or PDF as Markdown. Long pages come in parts: pass page to read the next one.",
  parameters: {
    url: { type: "string", description: "Absolute URL of the page to read." },
    page: { type: "integer", description: "Optional 1-based part of a long page. Default 1." },
  },
  required: ["url"],
  usage:
    '{"url": "https://example.com", "page": 2} → the Markdown of a page, one part at a time',
  available: webEnabled,
  run: async (args, ctx) => {
    const url = String(args.url);
    const wanted = Number.isInteger(Number(args.page)) && Number(args.page) > 0 ? Number(args.page) : 1;
    if (await spendCall(ctx)) return runSpent("read_url", ctx);
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "reading",
      content: `${ctx.t("readingSite")} **${url}**`,
      isComplete: false,
      url,
      retryUrl: url,
    });
    await recordReading(ctx, url);

    try {
      const page = await api()?.readUrl(url, wanted);
      if (!page) throw new Error("No data");

      // An address the tools will not fetch. Saying so once, and why, is what
      // stops the model looking for a way around it.
      if (page.blocked) await recordRead(ctx, { url, title: page.title, ok: false });
      if (page.blocked === "refused" || page.blocked === "unreachable") {
        ctx.patchStep(stepId, { isComplete: true, type: "error" });
        ctx.syncSteps();
        return `TOOL RESULT (read_url): ${page.reason || "That address cannot be opened."}`;
      }

      // A human-verification page is not worth retrying. Saying so once stops
      // the model trying the same URL five more ways.
      if (page.blocked === "human-verification") {
        ctx.patchStep(stepId, { isComplete: true, type: "error" });
        ctx.pushStep({
          id: ctx.newId(),
          type: "error",
          content: `${ctx.t("pageNeedsVerification")} ${url}`,
          isComplete: true,
        });
        ctx.syncSteps();

        return `TOOL RESULT (read_url): This page is behind a human-verification challenge (such as Cloudflare) and cannot be read automatically. Do not retry this URL or try to work around the check. Tell the user the page needs them to open it and pass the check themselves, and give them the link: ${url}`;
      }

      ctx.patchStep(stepId, {
        isComplete: true,
        content: `${ctx.t("readSite")} **${url}**`,
      });
      ctx.syncSteps();

      const source = await recordRead(ctx, {
        url,
        title: page.title,
        text: page.text,
        site: page.site,
        published: page.published,
        author: page.author,
        ok: true,
        ...(page.oaRescue ? { oaProvider: page.oaRescue.provider, rescuedUrl: page.oaRescue.rescuedUrl } : {}),
      });
      // The run asks for notes instead, and its report has marks of its own.
      const address = page.finalUrl ?? url;
      const mark = source ? undefined : ctx.webMarks?.add({ url: address, title: page.title, site: page.site, published: page.published, text: page.text });
      if (mark) ctx.patchStep(stepId, { cited: { id: mark, title: page.title, url: address, passages: [] } });
      const cite = source ? `Source id: ${source.id}. Next, call add_note for each fact on this page that answers a sub-question, with this id and the exact sentence.\n` : mark ? markRequest(mark) : "";
      const facts = [
        page.site ? `Site: ${page.site}` : "",
        page.author ? `Author: ${page.author}` : "",
        page.published ? `Published: ${page.published}` : "",
        page.modified ? `Modified: ${page.modified}` : "",
        page.language ? `Language: ${page.language}` : "",
        // A rescued page names the open copy it came from; its canonical address is that copy's own.
        page.oaRescue
          ? `Open-Access Rescue: ${page.oaRescue.provider} (${page.oaRescue.rescuedUrl})`
          : page.canonicalUrl && page.canonicalUrl !== url
            ? `Canonical: ${page.canonicalUrl}`
            : "",
        page.pageNote ?? "",
      ].filter(Boolean);
      const meta = facts.length ? `${facts.join("\n")}\n` : "";
      return `TOOL RESULT (read_url):\n${cite}Title: ${page.title}\n${meta}Content:\n${page.text}${runFooter(ctx)}`;
    } catch (error) {
      // The message can echo the address, so only the error name is logged.
      logRendererEvent("renderer.tools", "ERROR", "read_url failed", {
        error: error instanceof Error ? error.name : "Error",
      }, ctx.correlationId);
      await recordRead(ctx, { url, ok: false });
      ctx.patchStep(stepId, { isComplete: true, type: "error" });
      ctx.syncSteps();
      return `TOOL RESULT (read_url): Failed to read URL.`;
    }
  },
};

export const WEB_TOOLS: ToolSpec[] = [searchWeb, readUrl];
