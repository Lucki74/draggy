import { translate } from "../i18n";
import { translations } from "../translations";
import table from "../../../shared/errors/engine.json";

const DOCS = "https://docs.draggy.org";

/** The phrases llama.cpp prints, and how the main process and the gateway name their failures, so nothing has to
 * parse their English. A kind missing from `byKind` is shown in its own words, with the unknown-error article. */
const BY_TEXT = table.byText.map(({ pattern, slug, key }) => ({ pattern: new RegExp(pattern, "i"), slug, key }));
const BY_KIND: Record<string, { slug: string; key: string }> = table.byKind;
const ENGINE_INSTALL_CAUSES: Record<string, string> = table.engineInstallCauses;

const ENGINE_INSTALL_KEYS = new Set(["missingGgufEngine", ...Object.values(ENGINE_INSTALL_CAUSES)]);

/** The message for an engine install that failed for `cause`, as the setup screens show it. */
export const engineInstallKey = (cause: string | undefined): string => ENGINE_INSTALL_CAUSES[cause ?? ""] ?? "missingGgufEngine";

export const isEngineInstallKey = (text: string | undefined): text is string => ENGINE_INSTALL_KEYS.has(text ?? "");

/** A plan's reset in the reader's own clock; a day name only when it is not today. */
function resetTime(language: string, resetsAt: string | undefined): string | null {
  const seconds = Number(resetsAt);
  if (!resetsAt || !Number.isFinite(seconds) || seconds <= 0) return null;
  const when = new Date(seconds * 1000);
  const today = when.toDateString() === new Date().toDateString();
  const format: Intl.DateTimeFormatOptions = today ? { hour: "numeric", minute: "2-digit" } : { weekday: "long", hour: "numeric", minute: "2-digit" };
  return new Intl.DateTimeFormat(language, format).format(when);
}

export interface EngineResult {
  error?: string;
  kind?: string;
  params?: Record<string, string>;
}

interface Options {
  /** Chat renders markdown, so the link there is a real one; elsewhere it is the bare address. */
  markdown?: boolean;
}

const languageNow = () =>
  typeof document !== "undefined" ? document.documentElement.lang || "en" : "en";

function say(language: string, key: string, params: Record<string, string> = {}): string {
  return translate(language, key).replace(/\{(\w+)\}/g, (_, name) => params[name] ?? "");
}

/** The docs' error page, in the reader's language when the docs have one, English otherwise. */
export function errorPage(language: string): string {
  const folder = language !== "en" && translations[language] ? `${language}/` : "";
  return `${DOCS}/${folder}error`;
}

function withArticle(message: string, slug: string, language: string, options: Options): string {
  const url = `${errorPage(language)}#${slug}`;
  return options.markdown
    ? `${message} [${say(language, "engineErrorLink")}](${url})`
    : `${message} ${url}`;
}

function known(text: string) {
  return BY_TEXT.find(({ pattern }) => pattern.test(text)) ?? null;
}

/** What to show for a failure of the engine, in the reader's language with a link to the article on it. */
export function engineFailure(source: string | EngineResult | null | undefined, options: Options = {}): string {
  const language = languageNow();
  const result: EngineResult = typeof source === "string" ? { error: source } : (source ?? {});
  const text = String(result.error ?? "").trim();
  const params = result.params ?? {};

  if (result.kind && BY_KIND[result.kind]) {
    const { slug } = BY_KIND[result.kind];
    let { key } = BY_KIND[result.kind];

    // A crash whose last words are a known cause is that cause, not the generic crash.
    if (result.kind === "stopped-loading") {
      const cause = known(`${params.log ?? ""}\n${params.reason ?? ""}`);
      if (cause) return withArticle(say(language, cause.key), cause.slug, language, options);
    }

    const detail = params.reason ? `: ${params.reason}` : "";
    // A provider's failure names the provider, so "Claude (plan)" and "Anthropic (API key)" are never confused.
    const provider = params.provider || say(language, "providerFallbackName");
    const time = result.kind === "account-limit-reached" ? resetTime(language, params.resetsAt) : null;
    if (time) key = "accountLimitReachedUntil";
    if (result.kind === "engine-missing") key = ENGINE_INSTALL_CAUSES[params.cause] ?? key;
    return withArticle(say(language, key, { ...params, detail, provider, text, time: time ?? "" }), slug, language, options);
  }

  if (!text) return withArticle(say(language, "engineWouldNotStart"), "engine-would-not-start", language, options);

  const match = known(text);
  if (match) return withArticle(say(language, match.key), match.slug, language, options);

  // Unrecognised: the engine's own words stay, since hiding them leaves nothing to search for.
  return withArticle(say(language, "engineUnknownProblem", { text }), "unknown-engine-error", language, options);
}

/** Image engine failures by code: the message key, and the article on it where the site has one. */
const IMAGE_ERRORS: Record<string, { key: string; slug?: string }> = {
  E_VRAM: { key: "imageErrorMemory", slug: "image-out-of-memory" },
  E_ENGINE_MISSING: { key: "imageErrorNoEngine" },
  E_ENGINE_START: { key: "imageErrorEngineStart", slug: "image-engine-would-not-start" },
  E_LOAD_TIMEOUT: { key: "imageErrorLoadTimeout", slug: "image-engine-would-not-start" },
  E_CRASH: { key: "imageErrorCrash", slug: "image-engine-would-not-start" },
  timeout: { key: "imageErrorEngineStart", slug: "image-engine-would-not-start" },
  "missing-binary": { key: "imageErrorEngineStart", slug: "image-engine-would-not-start" },
  failed: { key: "imageErrorEngineStart", slug: "image-engine-would-not-start" },
  "needs-library": { key: "imageErrorNeedsLibrary", slug: "image-engine-would-not-start" },
  "missing-library": { key: "imageErrorMissingLibrary", slug: "image-engine-would-not-start" },
  "unsupported-cpu": { key: "imageErrorUnsupportedCpu", slug: "image-engine-unsupported-cpu" },
  "unsupported-platform": { key: "imageErrorUnsupportedPlatform" },
  "download-failed": { key: "imageErrorEngineDownload" },
  E_MODEL_MISSING: { key: "imageErrorNoModel" },
  E_MODEL_GONE: { key: "imageErrorModelGone" },
  E_MODEL_HASH: { key: "imageErrorModelDamaged", slug: "image-model-damaged" },
  E_BUSY: { key: "imageErrorBusy" },
  E_EXISTS: { key: "imageErrorExists" },
  E_PATH: { key: "imageErrorPath" },
  E_LORA: { key: "imageErrorLora" },
  E_INIT_IMAGE: { key: "imageErrorStartImage" },
};

/** What to show for an image job or engine setup that failed, in the reader's language. */
export function imageFailure(
  result: { code?: string; kind?: string; error?: string; params?: Record<string, string> },
  options: Options = {},
): string {
  // A cloud model's provider fails as it does in a chat, so the chat's sentences tell it.
  if (result.code === "E_CLOUD") return engineFailure(result, options);

  const language = languageNow();
  const known = IMAGE_ERRORS[result.code ?? ""] ?? IMAGE_ERRORS[result.kind ?? ""];
  const params = { ...(result.params ?? {}), reason: result.params?.reason || result.error || "" };

  if (!known) return say(language, "imageErrorFailed", { reason: String(result.error ?? "").trim() });
  const message = say(language, known.key, params);
  return known.slug ? withArticle(message, known.slug, language, options) : message;
}

/** The engine started and then could not be connected to. */
export function engineUnreachable(options: Options = {}): string {
  const language = languageNow();
  return withArticle(say(language, "engineUnreachable"), "engine-unreachable", language, options);
}
