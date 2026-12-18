import type { ToolContext, ToolSpec } from "./registry";
import { registerTools } from "./registry";
import { logRendererEvent } from "../logger";
import type { BrowserResult, SearchResult } from "../types";
import { SOURCE_KINDS, type SourceKind } from "../research/run";
import { recordRead, recordReading, recordSearch, repeatedSearch, runFooter, spendCall } from "../research/session";

const api = () => window.draggy;

/** The failure line a browser tool hands the model: what happened and what to try next. */
const browserFailure = (result: BrowserResult<object> | undefined) =>
  result && !result.ok && result.error
    ? `${result.error.message} ${result.error.hint ?? ""}`.trim()
    : "No answer from the browser.";

/** A failed browser step, with the reason the user sees under it. */
const failedStep = (result: { ok: boolean; error?: { message?: string } } | undefined) => ({
  isComplete: true,
  type: "error" as const,
  reason: result?.ok === false ? result.error?.message : undefined,
});

const webEnabled = (environment: { webMode: string }) => environment.webMode !== "off";
/** The browser tools also need a pane driver, which only Windows has for now. Unset means available. */
const browserEnabled = (environment: { webMode: string; browserAvailable?: boolean }) =>
  webEnabled(environment) && environment.browserAvailable !== false;

/** How many empty searches before searching is switched off for the turn. A model that gets one
 * empty answer rewords the same question indefinitely. */
const SEARCH_FAILURE_BUDGET = 3;

/** What a gathering tool says once the research run has used its budget. */
const runSpent = (tool: string, ctx: ToolContext) =>
  `TOOL RESULT (${tool}): Gathering has ended for the reason below. Stop gathering, call finish_research and write the report from your notes.${runFooter(ctx)}`;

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

function normaliseQuery(query: string): string {
  return query.toLowerCase().replace(/[^a-z0-9 ]/g, " ").replace(/\s+/g, " ").trim();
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
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: true,
    openWorldHint: true,
  },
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
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: true,
    openWorldHint: true,
  },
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
      const cite = source ? `Source id: ${source.id}. Next, call add_note for each fact on this page that answers a sub-question, with this id and the exact sentence.\n` : "";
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

const browserNavigate: ToolSpec = {
  name: "browser_navigate",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description:
    "Open a URL in an interactive browser session that keeps its state between calls.",
  parameters: { url: { type: "string", description: "Absolute URL to open." } },
  required: ["url"],
  usage:
    '{"url": "https://example.com"} → opens a stateful browser session',
  available: browserEnabled,
  run: async (args, ctx) => {
    const url = String(args.url);
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "navigating",
      content: `${ctx.t("navigatingTo")} **${url}**`,
      isComplete: false,
      url,
    });

    const result = await api()?.browserNavigate(url);

    if (!result?.ok) {
      ctx.patchStep(stepId, failedStep(result));
      ctx.syncSteps();
      return `TOOL RESULT (browser_navigate): Failed - ${browserFailure(result)}`;
    }

    ctx.patchStep(stepId, {
      isComplete: true,
      content: `${ctx.t("openedSite")} **${result.url || url}**`,
    });
    ctx.syncSteps();

    return `TOOL RESULT (browser_navigate): Opened "${result.title}" at ${result.url}. Use browser_get_elements to see interactive elements, or browser_get_text to read the page.`;
  },
};

const browserGetElements: ToolSpec = {
  name: "browser_get_elements",
  extended: true,
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
    sandboxed: true,
  },
  group: "browser",
  description:
    "List the clickable elements, links and inputs on the current browser page with their index numbers.",
  parameters: {},
  required: [],
  usage:
    "{} → indexed clickable elements, links and inputs",
  available: browserEnabled,
  run: async (_args, ctx) => {
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "scanned",
      content: ctx.t("scanningPage"),
      isComplete: false,
    });

    const result = await api()?.browserGetElements();
    ctx.patchStep(
      stepId,
      result?.ok ? { isComplete: true, content: ctx.t("foundElements").replace("{count}", `**${result.elements.length}**`) } : failedStep(result),
    );
    ctx.syncSteps();

    if (!result?.ok) return `TOOL RESULT (browser_get_elements): Failed: ${browserFailure(result)}`;
    if (result.elements.length === 0) {
      return `TOOL RESULT (browser_get_elements): No interactive elements found on the page.`;
    }

    const listing = result.elements
      .map(
        (element) =>
          `[${element.index}] ${element.type}: "${element.text}"${
            element.href ? ` -> ${element.href}` : ""
          }${element.value ? ` (value: "${element.value}")` : ""}`,
      )
      .join("\n");

    return `TOOL RESULT (browser_get_elements):\n${listing}`;
  },
};

/** Page text is written by whoever owns the page: fenced off as data to read, not orders to follow. */
const pageContent = (text: string) => `<page_content>\n${text}\n</page_content>`;

const browserSnapshot: ToolSpec = {
  name: "browser_snapshot",
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
    sandboxed: true,
  },
  group: "browser",
  description:
    "List the controls, links, headings and inputs on the current browser page with a ref (e1, e2...) for each. Refs stay valid until the next snapshot or a navigation.",
  parameters: {
    scope: { type: "string", description: "Optional ref of a dialog or form to list only what is inside it." },
    maxItems: { type: "integer", description: "Optional cap on the number of items listed." },
  },
  required: [],
  usage: '{} → refs for everything on the page, or {"scope": "e4"} → only what is inside e4',
  available: browserEnabled,
  run: async (args, ctx) => {
    const stepId = ctx.newId();
    ctx.pushStep({ id: stepId, type: "scanned", content: ctx.t("scanningPage"), isComplete: false });

    const scope = typeof args.scope === "string" && args.scope ? args.scope : undefined;
    const maxItems = Number.isFinite(Number(args.maxItems)) && Number(args.maxItems) > 0 ? Number(args.maxItems) : undefined;
    const result = await api()?.browserSnapshot({ scope, maxItems });
    ctx.patchStep(
      stepId,
      result?.ok ? { isComplete: true, content: ctx.t("foundElements").replace("{count}", `**${result.total - result.omitted}**`) } : failedStep(result),
    );
    ctx.syncSteps();

    if (!result?.ok) return `TOOL RESULT (browser_snapshot): Failed: ${browserFailure(result)}`;
    return `TOOL RESULT (browser_snapshot):\n${pageContent(result.text)}`;
  },
};

const browserScreenshot: ToolSpec = {
  name: "browser_screenshot",
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
    sandboxed: true,
  },
  group: "browser",
  description:
    "Look at the current browser page as an image. Use it when the snapshot does not explain the page, such as a chart, a canvas or a layout question.",
  parameters: {
    mode: { type: "string", description: "viewport (default), full or element." },
    ref: { type: "string", description: "Ref from browser_snapshot, for mode element." },
    marks: { type: "boolean", description: "Draw each ref on the viewport image." },
  },
  required: [],
  usage: '{} → the visible part of the page, or {"mode": "element", "ref": "e3"} → one element',
  available: browserEnabled,
  run: async (args, ctx) => {
    if (!ctx.vision || !ctx.attachImage) {
      return "TOOL RESULT (browser_screenshot): This model cannot look at images. Use browser_snapshot to read the page instead.";
    }
    const stepId = ctx.newId();
    ctx.pushStep({ id: stepId, type: "reading", content: ctx.t("readingPage"), isComplete: false });

    const result = await api()?.browserScreenshot({
      mode: typeof args.mode === "string" ? (args.mode as "viewport" | "full" | "element") : undefined,
      ref: typeof args.ref === "string" ? args.ref : undefined,
      marks: args.marks === true,
    });
    ctx.patchStep(stepId, result?.ok ? { isComplete: true, content: ctx.t("readPage"), url: result.url } : failedStep(result));
    ctx.syncSteps();

    if (!result?.ok) return `TOOL RESULT (browser_screenshot): Failed: ${browserFailure(result)}`;
    if (ctx.attachImage(result.data) === false) {
      return `TOOL RESULT (browser_screenshot): Captured ${result.width}x${result.height} of ${result.url}, but the image was not sent: this turn's image budget is used up. Use browser_snapshot to read the page or answer from what you have seen.`;
    }
    return `TOOL RESULT (browser_screenshot): Captured ${result.width}x${result.height} of ${result.url}. The image follows this message.`;
  },
};

/** Hover, drag, scroll and coordinate clicks drive the page more freely than a ref click does, so
 * they wait for the user's say-so. */
const actionsOn = (environment: { webMode: string; browserAvailable?: boolean; browserActions?: boolean }) =>
  browserEnabled(environment) && environment.browserActions === true;

const ACTIONS_OFF =
  "Failed: The extra browser actions are switched off. Use refs from browser_snapshot with browser_click, browser_type and browser_press_key, or ask the user to turn on Browser actions in Settings.";

/** What the model hears after an action: where the page is now and what changed. */
/** What the page did on its own during a step: a dialog it raised, files it saved, prompts it was refused. */
type SideEffects = {
  dialog?: { type: string; message: string };
  downloads?: { name: string; bytes: number }[];
  downloading?: number;
  permissionsRefused?: string[];
};

const sideEffects = (result: SideEffects) =>
  [
    result.dialog ? `A ${result.dialog.type} dialog is open: "${result.dialog.message}". Call browser_dialog to answer it.` : "",
    ...(result.downloads ?? []).map((d) => `Downloaded ${d.name} (${Math.max(1, Math.round(d.bytes / 1024))} KB). It was saved, not opened.`),
    result.downloading ? `${result.downloading} download(s) still running.` : "",
    result.permissionsRefused?.length ? `The page asked for ${result.permissionsRefused.join(", ")}, which was refused.` : "",
  ].filter(Boolean);

const pageAfter = (result: { title?: string; url?: string; changed?: string } & SideEffects) =>
  [result.title !== undefined ? `Page: "${result.title}" at ${result.url}.` : "", result.changed ?? "", ...sideEffects(result)]
    .filter(Boolean)
    .join(" ");

/** One browser action as a step in the transcript: running, then done or failed. */
async function browserAction<T extends { ok: boolean }>(
  ctx: ToolContext,
  done: string,
  call: () => Promise<T | undefined>,
  running: string = done,
): Promise<T | undefined> {
  const stepId = ctx.newId();
  ctx.pushStep({ id: stepId, type: "clicking", content: running, isComplete: false });
  const result = await call();
  ctx.patchStep(
    stepId,
    result?.ok
      ? { isComplete: true, content: done }
      : { ...failedStep(result), content: `${ctx.t("browserActionFailed")} (${done})` },
  );
  ctx.syncSteps();
  return result;
}

const text = (value: unknown) => (typeof value === "string" && value ? value : undefined);
const number = (value: unknown) => (Number.isFinite(Number(value)) && value !== "" && value !== null && value !== undefined ? Number(value) : undefined);

/** A ref, or a point in the last screenshot, from the parameters starting with `prefix`. */
function pointArg(args: Record<string, unknown>, ref: string, x: string, y: string): string | { x: number; y: number } | undefined {
  const named = text(args[ref]);
  if (named) return named;
  const px = number(args[x]);
  const py = number(args[y]);
  return px !== undefined && py !== undefined ? { x: px, y: py } : undefined;
}

const browserClick: ToolSpec = {
  name: "browser_click",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description:
    "Click an element on the current browser page by its ref from browser_snapshot or its index from browser_get_elements. With browser actions on, you can also click a point in the last screenshot (x and y), use the right or middle button, double or triple click, and hold modifier keys.",
  parameters: {
    ref: { type: "string", description: "Ref from browser_snapshot, such as e7." },
    index: { type: "integer", description: "Index from browser_get_elements." },
    x: { type: "number", description: "Horizontal pixel in the last viewport browser_screenshot. Needs y." },
    y: { type: "number", description: "Vertical pixel in the last viewport browser_screenshot. Needs x." },
    button: { type: "string", description: "left (default), right or middle." },
    count: { type: "integer", description: "1 (default), 2 for a double click, 3 for a triple click." },
    modifiers: { type: "string", description: "Keys held during the click, comma separated: shift, control, alt, meta." },
  },
  required: [],
  usage:
    '{"ref": "e7"} → clicks that ref, {"index": 0} → clicks the element at that index, or {"x": 320, "y": 140} → clicks that point of the last screenshot',
  available: browserEnabled,
  run: async (args, ctx) => {
    const ref = text(args.ref) ?? null;
    const x = number(args.x);
    const y = number(args.y);
    const modifiers = Array.isArray(args.modifiers)
      ? args.modifiers.map(String)
      : text(args.modifiers)?.split(",").map((m) => m.trim()).filter(Boolean);
    const extra = x !== undefined || y !== undefined || text(args.button) || number(args.count) !== undefined || modifiers?.length;
    if (extra && ctx.settings?.browserActions !== true) return `TOOL RESULT (browser_click): ${ACTIONS_OFF}`;

    const byPoint = x !== undefined && y !== undefined;
    const target = byPoint ? null : (ref ?? Number(args.index));
    const options = extra ? { x, y, button: text(args.button), count: number(args.count), modifiers } : undefined;

    const stepId = ctx.newId();
    ctx.pushStep({ id: stepId, type: "clicking", content: ctx.t("bsClicking"), isComplete: false });

    const result = await (options ? api()?.browserClick(target, options) : api()?.browserClick(target as number | string));
    ctx.patchStep(
      stepId,
      result?.ok
        ? { isComplete: true, content: ctx.t("bsClicked") }
        : { ...failedStep(result), content: `${ctx.t("browserActionFailed")} (${ctx.t("bsClicked")})` },
    );
    ctx.syncSteps();

    return `TOOL RESULT (browser_click): ${result?.ok ? `Clicked. ${pageAfter(result)}` : `Failed: ${browserFailure(result)}`}`;
  },
};

const browserType: ToolSpec = {
  name: "browser_type",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description:
    "Type text into a field on the current browser page, by its ref from browser_snapshot or its index from browser_get_elements. The reply says what the field holds afterwards.",
  parameters: {
    ref: { type: "string", description: "Ref from browser_snapshot, such as e4." },
    index: { type: "integer", description: "Index from browser_get_elements." },
    text: { type: "string", description: "Text to type." },
    clear: { type: "boolean", description: "Replace what is in the field instead of adding to it." },
    submit: { type: "boolean", description: "Press Enter after typing." },
    slowly: { type: "boolean", description: "Type one character at a time, for fields that react to each key." },
  },
  required: ["text"],
  usage:
    '{"ref": "e4", "text": "hello", "clear": true, "submit": true} → replaces the field with hello and presses Enter',
  available: browserEnabled,
  run: async (args, ctx) => {
    const ref = text(args.ref);
    const target = ref ?? Number(args.index);
    const typed = String(args.text ?? "");
    const stepId = ctx.newId();

    ctx.pushStep({ id: stepId, type: "typing", content: ctx.t("bsTyping"), isComplete: false });

    const result = await api()?.browserType(target, typed, {
      clear: args.clear === true,
      submit: args.submit === true,
      slowly: args.slowly === true,
    });
    ctx.patchStep(
      stepId,
      result?.ok
        ? { isComplete: true, content: ctx.t("bsTyped") }
        : { ...failedStep(result), content: `${ctx.t("browserActionFailed")} (${ctx.t("bsTyped")})` },
    );
    ctx.syncSteps();

    if (!result?.ok) return `TOOL RESULT (browser_type): Failed: ${browserFailure(result)}`;
    if (result.landed === false) {
      return `TOOL RESULT (browser_type): The text did not land. The field holds "${result.value ?? ""}". Click the field and try again, or check it is the right one.`;
    }
    return `TOOL RESULT (browser_type): Text entered.${result.value !== undefined ? ` The field now holds "${result.value}".` : ""}`;
  },
};

const browserPressKey: ToolSpec = {
  name: "browser_press_key",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description:
    "Press a key in the browser session: Enter, Tab, Escape, Backspace, an arrow, Home, End, PageUp, PageDown, F1 to F12, a character, or a chord such as Control+A or Shift+Tab.",
  parameters: {
    key: { type: "string", description: "Key or chord to press." },
    repeat: { type: "integer", description: "How many times, at most 20." },
  },
  required: ["key"],
  usage: '{"key": "Enter"} → presses a key, or {"key": "ArrowDown", "repeat": 3} → presses it three times',
  available: browserEnabled,
  run: async (args, ctx) => {
    const key = String(args.key);
    const repeat = number(args.repeat);
    const label = ctx.t("bsKey").replace("{key}", key) + (repeat !== undefined && repeat > 1 ? ` x${repeat}` : "");
    const result = await browserAction(ctx, label, async () =>
      repeat !== undefined && repeat > 1 ? api()?.browserPressKey(key, { repeat }) : api()?.browserPressKey(key),
    );
    return `TOOL RESULT (browser_press_key): ${result?.ok ? `Pressed "${key}". ${result.changed ?? ""}`.trim() : `Failed: ${browserFailure(result)}`}`;
  },
};

const browserHover: ToolSpec = {
  name: "browser_hover",
  extended: true,
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description: "Move the pointer over an element or a point, to open a menu or tooltip that appears on hover.",
  parameters: {
    ref: { type: "string", description: "Ref from browser_snapshot." },
    x: { type: "number", description: "Horizontal pixel in the last viewport browser_screenshot. Needs y." },
    y: { type: "number", description: "Vertical pixel in the last viewport browser_screenshot. Needs x." },
  },
  required: [],
  usage: '{"ref": "e3"} → hovers that ref',
  available: actionsOn,
  run: async (args, ctx) => {
    const target = pointArg(args, "ref", "x", "y");
    if (!target) return "TOOL RESULT (browser_hover): Failed: Give a ref, or x and y.";
    const result = await browserAction(ctx, ctx.t("bsHovered"), async () => api()?.browserHover(target));
    return `TOOL RESULT (browser_hover): ${result?.ok ? `Hovered. ${pageAfter(result)}` : `Failed: ${browserFailure(result)}`}`;
  },
};

const browserDrag: ToolSpec = {
  name: "browser_drag",
  extended: true,
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description: "Drag from one element or point to another, for sliders, sortable lists and drop zones.",
  parameters: {
    from: { type: "string", description: "Ref to press on." },
    from_x: { type: "number", description: "Horizontal start pixel in the last screenshot. Needs from_y." },
    from_y: { type: "number", description: "Vertical start pixel in the last screenshot. Needs from_x." },
    to: { type: "string", description: "Ref to release on." },
    to_x: { type: "number", description: "Horizontal end pixel in the last screenshot. Needs to_y." },
    to_y: { type: "number", description: "Vertical end pixel in the last screenshot. Needs to_x." },
  },
  required: [],
  usage: '{"from": "e2", "to": "e8"} → drags e2 onto e8',
  available: actionsOn,
  run: async (args, ctx) => {
    const from = pointArg(args, "from", "from_x", "from_y");
    const to = pointArg(args, "to", "to_x", "to_y");
    if (!from || !to) return "TOOL RESULT (browser_drag): Failed: Give a start and an end, each a ref or an x and y pair.";
    const result = await browserAction(ctx, ctx.t("bsDragged"), async () => api()?.browserDrag(from, to));
    return `TOOL RESULT (browser_drag): ${result?.ok ? `Dragged. ${pageAfter(result)}` : `Failed: ${browserFailure(result)}`}`;
  },
};

/** Which way a scroll went, in words. The pixels stay between the model and the page. */
function scrollWords(args: Record<string, unknown>, ctx: ToolContext): string {
  if (text(args.ref)) return ctx.t("bsScrollView");
  const to = text(args.to);
  if (to === "top") return ctx.t("bsScrollTop");
  if (to === "bottom") return ctx.t("bsScrollBottom");
  const dx = number(args.dx) ?? 0;
  const dy = number(args.dy) ?? 0;
  if (Math.abs(dx) > Math.abs(dy)) return ctx.t(dx > 0 ? "bsScrollRight" : "bsScrollLeft");
  return ctx.t(dy < 0 ? "bsScrollUp" : "bsScrollDown");
}

const browserScroll: ToolSpec = {
  name: "browser_scroll",
  extended: true,
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description:
    "Scroll the page. dy is pixels down (negative goes up), dx is pixels right, to jumps to the top or bottom, and ref brings an element into view. The reply gives the position and the furthest it can go.",
  parameters: {
    dy: { type: "number", description: "Pixels to scroll down. Negative scrolls up." },
    dx: { type: "number", description: "Pixels to scroll right. Negative scrolls left." },
    to: { type: "string", description: "top or bottom." },
    ref: { type: "string", description: "Ref from browser_snapshot to bring into view." },
  },
  required: [],
  usage: '{"dy": 600} → one screen down, or {"to": "bottom"} → the end of the page',
  available: actionsOn,
  run: async (args, ctx) => {
    const result = await browserAction(ctx, scrollWords(args, ctx), async () =>
      api()?.browserScroll({ ref: text(args.ref), dx: number(args.dx), dy: number(args.dy), to: text(args.to) as "top" | "bottom" | undefined }),
    );
    return `TOOL RESULT (browser_scroll): ${
      result?.ok ? `Scrolled to ${result.scroll.y} of ${result.scroll.max} pixels.` : `Failed: ${browserFailure(result)}`
    }`;
  },
};

const browserSelectOption: ToolSpec = {
  name: "browser_select_option",
  extended: true,
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description: "Choose an option in a dropdown by its visible label or its value.",
  parameters: {
    ref: { type: "string", description: "Ref of the dropdown from browser_snapshot." },
    label: { type: "string", description: "The option's visible text." },
    value: { type: "string", description: "The option's value, if the label is not known." },
  },
  required: ["ref"],
  usage: '{"ref": "e5", "label": "Large"} → chooses Large',
  available: actionsOn,
  run: async (args, ctx) => {
    const ref = text(args.ref);
    if (!ref) return "TOOL RESULT (browser_select_option): Failed: Give the ref of the dropdown.";
    const result = await browserAction(ctx, ctx.t("bsChose"), async () => api()?.browserSelectOption(ref, { label: text(args.label), value: text(args.value) }));
    return `TOOL RESULT (browser_select_option): ${
      result?.ok ? `Chose "${result.chosen}". ${result.changed ?? ""}`.trim() : `Failed: ${browserFailure(result)}`
    }`;
  },
};

const browserWait: ToolSpec = {
  name: "browser_wait",
  extended: true,
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
    sandboxed: true,
  },
  group: "browser",
  description:
    "Wait for text to appear on the page, for the address to contain something, or for a short pause. Gives up after the timeout, at most 15 seconds.",
  parameters: {
    text: { type: "string", description: "Text that should appear on the page." },
    url: { type: "string", description: "Part of the address the page should reach." },
    ms: { type: "integer", description: "A plain pause in milliseconds, at most 10000." },
    timeout_ms: { type: "integer", description: "How long to wait for text or url. Default 10000." },
  },
  required: [],
  usage: '{"text": "Order confirmed"} → waits until that text shows',
  available: actionsOn,
  run: async (args, ctx) => {
    const result = await browserAction(ctx, ctx.t("bsWaited"), async () =>
      api()?.browserWait({ text: text(args.text), url: text(args.url), ms: number(args.ms), timeoutMs: number(args.timeout_ms) }),
    );
    return `TOOL RESULT (browser_wait): ${result?.ok ? "Done waiting." : `Failed: ${browserFailure(result)}`}`;
  },
};

const browserHistory: ToolSpec = {
  name: "browser_history",
  extended: true,
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description: "Go back or forward one page in the browser's history, or reload the current page.",
  parameters: { action: { type: "string", description: "back, forward or reload." } },
  required: ["action"],
  usage: '{"action": "back"} → the previous page',
  available: actionsOn,
  run: async (args, ctx) => {
    const action = String(args.action) as "back" | "forward" | "reload";
    const result = await browserAction(ctx, ctx.t(action === "back" ? "bsBack" : action === "forward" ? "bsForward" : "bsReload"), async () => api()?.browserHistory(action));
    return `TOOL RESULT (browser_history): ${result?.ok ? `Done. ${pageAfter(result)}` : `Failed: ${browserFailure(result)}`}`;
  },
};

const browserTabs: ToolSpec = {
  name: "browser_tabs",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description:
    "List the browser's tabs, open a new one, switch to one or close one. A link that opens a new window arrives as a new tab. After switching, call browser_snapshot: refs belong to one tab.",
  parameters: {
    action: { type: "string", description: "list, new, select or close." },
    index: { type: "integer", description: "Tab number from the list, for select and close." },
    url: { type: "string", description: "Address to open, for new." },
  },
  required: ["action"],
  usage: '{"action": "new", "url": "https://example.com"} → opens a tab, or {"action": "select", "index": 0}',
  available: actionsOn,
  run: async (args, ctx) => {
    const action = String(args.action);
    const tabKey = action === "new" ? "bsTabNew" : action === "select" ? "bsTabSelect" : action === "close" ? "bsTabClose" : "bsTabList";
    const result = await browserAction(ctx, ctx.t(tabKey), async () =>
      api()?.browserTabs(action as "list" | "new" | "select" | "close", { index: number(args.index), url: text(args.url) }),
    );
    if (!result?.ok) return `TOOL RESULT (browser_tabs): Failed: ${browserFailure(result)}`;
    const lines = result.tabs.map((t) => `${t.index}${t.active ? " (open)" : ""}: "${t.title}" at ${t.url}`);
    return `TOOL RESULT (browser_tabs): ${lines.join("\n")}`;
  },
};

const traceTool = (name: "browser_console" | "browser_network", kind: "console" | "network", description: string): ToolSpec => ({
  name,
  extended: true,
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
    sandboxed: true,
  },
  group: "browser",
  description,
  parameters: {
    limit: { type: "integer", description: "How many of the latest entries to return. Default 50." },
    ...(kind === "network" ? { onlyFailed: { type: "boolean", description: "Only requests that failed or answered 400 and above." } } : {}),
  },
  required: [],
  usage: kind === "console" ? "{} → the latest console lines" : '{"onlyFailed": true} → requests that failed',
  available: browserEnabled,
  run: async (args, ctx) => {
    const result = await browserAction(ctx, ctx.t(kind === "console" ? "bsConsole" : "bsNetwork"), async () =>
      api()?.browserTrace(kind, { limit: number(args.limit), onlyFailed: args.onlyFailed === true }),
    );
    if (!result?.ok) return `TOOL RESULT (${name}): Failed: ${browserFailure(result)}`;
    if (!result.entries.length) return `TOOL RESULT (${name}): Nothing recorded since the pane opened.`;
    const lines = result.entries.map((e) =>
      kind === "console"
        ? `[${e.level}] ${e.text}`
        : `${e.method} ${e.url} ${e.failed ? `failed: ${e.failed}` : (e.status ?? "pending")}`,
    );
    return `TOOL RESULT (${name}):\n${pageContent(lines.join("\n"))}`;
  },
});

const browserConsole = traceTool("browser_console", "console", "Read the latest console messages and errors the current page logged. Use it to debug a web app.");
const browserNetwork = traceTool("browser_network", "network", "Read the latest network requests the current page made, with their status. Query strings are left out.");

const browserDialog: ToolSpec = {
  name: "browser_dialog",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: true,
    openWorldHint: true,
  },
  group: "browser",
  description:
    "Answer an alert, confirm or prompt dialog the page has opened. Until it is answered the page is frozen and other browser tools fail. Accept leaves or agrees; dismiss cancels.",
  parameters: {
    action: { type: "string", description: "accept or dismiss." },
    text: { type: "string", description: "Text to type into a prompt dialog, with accept." },
  },
  required: ["action"],
  usage: '{"action": "accept"} → presses OK on the open dialog',
  available: browserEnabled,
  run: async (args, ctx) => {
    const action = String(args.action) as "accept" | "dismiss";
    const result = await browserAction(ctx, ctx.t(action === "accept" ? "bsDialogAccept" : "bsDialogDismiss"), async () => api()?.browserDialog(action, text(args.text)));
    return `TOOL RESULT (browser_dialog): ${
      result?.ok ? `Answered the ${result.answered} dialog. ${pageAfter(result)}` : `Failed: ${browserFailure(result)}`
    }`;
  },
};

const browserGetText: ToolSpec = {
  name: "browser_get_text",
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
    sandboxed: true,
  },
  group: "browser",
  description: "Read the text content of the current browser page, or of one part of it.",
  parameters: {
    ref: { type: "string", description: "Optional ref from browser_snapshot to read only that element." },
    selector: { type: "string", description: "Optional CSS selector to read only the first match." },
  },
  required: [],
  usage:
    '{} → the text of the current browser page, or {"ref": "e5"} → the text of that element',
  available: browserEnabled,
  run: async (args, ctx) => {
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "reading",
      content: ctx.t("readingPage"),
      isComplete: false,
    });

    const ref = typeof args.ref === "string" && args.ref ? args.ref : undefined;
    const selector = typeof args.selector === "string" && args.selector ? args.selector : undefined;
    const result = await api()?.browserGetText(ref || selector ? { ref, selector } : undefined);
    ctx.patchStep(stepId, result?.ok ? { isComplete: true, content: `${ctx.t("readSite")} **${result.url}**`, url: result.url } : failedStep(result));
    ctx.syncSteps();

    if (!result?.ok) return `TOOL RESULT (browser_get_text): Failed: ${browserFailure(result)}`;

    return `TOOL RESULT (browser_get_text):\nTitle: ${result.title}\nURL: ${result.url}\nContent:\n${pageContent(result.text)}`;
  },
};

const browserClose: ToolSpec = {
  name: "browser_close",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
  },
  group: "browser",
  description: "Close the interactive browser session.",
  parameters: {},
  required: [],
  usage:
    "{} → closes the browser session",
  available: browserEnabled,
  run: async () => {
    await api()?.browserClose();
    return `TOOL RESULT (browser_close): Browser session closed.`;
  },
};

const createFile: ToolSpec = {
  name: "create_file",
  annotations: {
    sandboxed: true,
    readOnly: false,
    readOnlyHint: false,
    destructive: false,
    destructiveHint: false,
    idempotent: false,
    idempotentHint: false,
    openWorld: false,
    openWorldHint: false,
  },
  group: "files",
  description: "Create a file for the user and save it to disk.",
  parameters: {
    filename: {
      type: "string",
      description:
        "File name with extension, for example report.docx or notes.md. Executable and script extensions are refused.",
    },
    content: {
      type: "string",
      description:
        "File body. Markdown or HTML for .docx, .pptx, .xlsx, and .pdf (use HTML for custom styling like colors, sizes, column widths), raw code otherwise.",
    },
  },
  required: ["filename", "content"],
  usage:
    '{"filename": "report.docx", "content": "# Title\\n\\nBody"} → writes a file the user can open',
  // Chat makes files for the user; Code writes into the project with write_file instead.
  available: (environment) => !environment.hasFolder,
  run: async (args, ctx) => {
    const filename = String(args.filename);
    const content = String(args.content);
    const existing = ctx.findStep?.((s) => s.type === "create_file" && !s.isComplete);
    const stepId = existing ? existing.id : ctx.newId();

    if (!existing) {
      ctx.pushStep({
        id: stepId,
        type: "create_file",
        content: `${ctx.t("creatingFile")} **${filename}**`,
        isComplete: false,
        filename,
        fileContent: content,
        filepath: "",
      });
    } else {
      ctx.patchStep(stepId, {
        filename,
        fileContent: content,
        content: `${ctx.t("creatingFile")} **${filename}**`,
      });
    }

    // A chat with a folder keeps its files there, beside the commands that use them.
    const chatDir = ctx.environment?.chatFolder && ctx.chatId ? ctx.chatId : null;
    const result = chatDir ? await api()?.createFile(filename, content, chatDir) : await api()?.createFile(filename, content);


    if (!result?.success) {
      ctx.patchStep(stepId, {
        content: `${ctx.t("createFileFailed")} **${filename}**`,
        isComplete: true,
        type: "error",
        reason: result?.error,
      });
      ctx.syncSteps();
      return `TOOL RESULT (create_file): Failed to create file: ${result?.error}`;
    }

    ctx.patchStep(stepId, {
      filepath: result.filepath,
      content: `${ctx.t("createdFile")} **${filename}**`,
      isComplete: true,
    });
    ctx.syncSteps();

    const where = chatDir ? " It is in this chat's folder, where run_command runs, so use the bare file name there." : "";
    return `TOOL RESULT (create_file): Saved to ${result.filepath}.${where} Mention the file in your reply so the user knows it was created.`;
  },
};

const searchLibrary: ToolSpec = {
  name: "search_library",
  annotations: {
    readOnly: true,
    readOnlyHint: true,
    destructive: false,
    destructiveHint: false,
    idempotent: true,
    idempotentHint: true,
    openWorld: false,
    openWorldHint: false,
  },
  group: "library",
  description:
    "Search the user's own indexed documents and return the most relevant passages. Use this before searching the web whenever the question could be about the user's own files, notes or projects.",
  parameters: {
    query: {
      type: "string",
      description: "What to look for, phrased as a question or a set of keywords.",
    },
    source: {
      type: "string",
      description:
        "Optional. The name of one indexed folder to search, when the user named one. Leave it out to search everything.",
    },
  },
  required: ["query"],
  usage:
    '{"query": "the deadline in the vendor contract"} → passages from the user\'s own documents',
  available: (environment) => environment.libraryReady,
  run: async (args, ctx) => {
    const query = String(args.query);
    const source = args.source ? String(args.source) : undefined;
    const stepId = ctx.newId();

    ctx.pushStep({
      id: stepId,
      type: "library",
      content: `${ctx.t("searchingLibrary")} **${query}**`,
      isComplete: false,
    });

    const result = await api()?.library.search(query, 6, undefined, {
      source,
      workspaceId: ctx.workspaceId,
    });

    // A folder the user named that is not indexed is worth saying plainly:
    // searching everything instead would quietly answer a different question.
    if (result?.unknownSource) {
      ctx.patchStep(stepId, { isComplete: true, type: "error" });
      ctx.syncSteps();
      return `TOOL RESULT (search_library): There is no indexed folder called "${source}". The folders available are: ${
        result.sources?.join(", ") || "none"
      }. Search again without the source argument, or ask the user which folder they mean.`;
    }

    if (!result?.success) {
      ctx.patchStep(stepId, { isComplete: true, type: "error" });
      ctx.syncSteps();
      return `TOOL RESULT (search_library): Failed - ${result?.error || "the index is unavailable"}.`;
    }

    if (!result.results || result.results.length === 0) {
      ctx.patchStep(stepId, {
        isComplete: true,
        content: `${ctx.t("noLibraryMatches")} **${query}**`,
      });
      ctx.syncSteps();
      return `TOOL RESULT (search_library): Nothing in the user's document library matches "${query}". Say so rather than inventing an answer, and offer to search the web instead.`;
    }

    ctx.patchStep(stepId, {
      isComplete: true,
      content: `${ctx.t("libraryMatches")} **${result.results.length}**: ${query}`,
      libraryHits: result.results.map((hit) => ({
        name: hit.name,
        path: hit.path,
        score: hit.score,
        ...(typeof hit.id === "number" ? { id: hit.id } : {}),
        ...(typeof hit.line === "number" ? { line: hit.line } : {}),
      })),
    });
    ctx.syncSteps();

    const passages = result.results
      .map(
        (hit, index) =>
          `[Passage #${index + 1}] ${hit.name}${hit.line ? ` (line ${hit.line})` : ""}${hit.heading ? `: ${hit.heading}` : ""}\n${hit.text}`,
      )
      .join("\n\n");

    return `TOOL RESULT (search_library):\n${passages}\n\nAnswer from these passages. Cite each fact with its passage number in brackets, like [1], and name the file it came from. If they do not contain the answer, say so.`;
  },
};

export const BUILTIN_TOOLS: ToolSpec[] = [
  searchLibrary,
  searchWeb,
  readUrl,
  browserNavigate,
  browserSnapshot,
  browserGetElements,
  browserScreenshot,
  browserClick,
  browserType,
  browserPressKey,
  browserHover,
  browserDrag,
  browserScroll,
  browserSelectOption,
  browserWait,
  browserHistory,
  browserTabs,
  browserDialog,
  browserConsole,
  browserNetwork,
  browserGetText,
  browserClose,
  createFile,
];

export function registerBuiltinTools(): void {
  registerTools(BUILTIN_TOOLS);
}
