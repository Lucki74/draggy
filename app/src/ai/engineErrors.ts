import { translate } from "../i18n";
import { translations } from "../translations";

const DOCS = "https://docs.draggy.org";

/** The phrases llama.cpp prints. Only the image, tool-call and missing-file ones have been seen in Draggy's logs. */
const BY_TEXT: ReadonlyArray<{ pattern: RegExp; slug: string; key: string }> = [
  { pattern: /image input is not supported/i, slug: "image-not-supported", key: "engineImageNotSupported" },
  { pattern: /exceeds? the available context size|context size has been exceeded/i, slug: "context-too-long", key: "engineContextTooLong" },
  { pattern: /failed to parse (messages|tool call)/i, slug: "tool-call-unreadable", key: "engineToolCallUnreadable" },
  // The whole message: "error loading model" in a failed load must not match.
  { pattern: /^\s*loading model\.?\s*$/i, slug: "model-still-loading", key: "engineModelStillLoading" },
  { pattern: /out of memory|failed to allocate|cudaMalloc|OutOfDeviceMemory|OutOfHostMemory/i, slug: "out-of-memory", key: "engineOutOfMemory" },
  { pattern: /unknown model architecture|unknown pre-tokenizer type/i, slug: "unsupported-architecture", key: "engineUnsupportedArchitecture" },
  { pattern: /invalid magic characters|not within the file bounds|model is corrupted or incomplete/i, slug: "damaged-model-file", key: "engineDamagedModelFile" },
  { pattern: /failed to load GGUF split|failed to open GGUF file/i, slug: "missing-model-file", key: "engineMissingModelFile" },
  { pattern: /couldn't bind HTTP server socket|address already in use/i, slug: "port-in-use", key: "enginePortInUse" },
];

/** What the main process and the gateway name their failures, so nothing has to parse their English.
 * A kind missing here is shown in its own words, with the unknown-error article. */
const BY_KIND: Record<string, { slug: string; key: string }> = {
  "load-timeout": { slug: "load-timeout", key: "engineLoadTimeout" },
  "stopped-loading": { slug: "engine-stopped-loading", key: "engineStoppedLoading" },
  "parts-missing": { slug: "model-parts-missing", key: "engineModelPartsMissing" },
  "another-model": { slug: "another-model-started", key: "engineAnotherModelStarted" },
  "engine-missing": { slug: "engine-would-not-start", key: "missingGgufEngine" },
  "port-in-use": { slug: "port-in-use", key: "enginePortInUse" },
  "colibri-nomem": { slug: "colibri-out-of-memory", key: "engineColibriNoMemory" },
  "colibri-io": { slug: "colibri-disk-read", key: "engineColibriDiskRead" },
  "colibri-format": { slug: "colibri-model-format", key: "engineColibriFormat" },
  "colibri-unsupported": { slug: "colibri-unsupported-model", key: "engineColibriUnsupported" },
  "colibri-blocked": { slug: "colibri-blocked-by-windows", key: "engineColibriBlocked" },
  "provider-unreachable": { slug: "provider-unreachable", key: "providerUnreachable" },
  "provider-invalid-key": { slug: "provider-invalid-key", key: "providerInvalidKey" },
  "provider-no-credit": { slug: "provider-no-credit", key: "providerNoCredit" },
  "provider-rate-limited": { slug: "provider-rate-limited", key: "providerRateLimited" },
  "provider-model-not-found": { slug: "provider-model-not-found", key: "providerModelNotFound" },
  "provider-tools-unsupported": { slug: "provider-tools-unsupported", key: "providerToolsUnsupported" },
  "provider-context-too-long": { slug: "provider-context-too-long", key: "providerContextTooLong" },
  "provider-refused": { slug: "provider-refused", key: "providerRefused" },
  "provider-region-unavailable": { slug: "provider-region-unavailable", key: "providerRegionUnavailable" },
  "provider-unknown-error": { slug: "provider-unknown-error", key: "providerUnknownError" },
  "account-signed-out": { slug: "account-signed-out", key: "accountSignedOut" },
  "account-limit-reached": { slug: "account-limit-reached", key: "accountLimitReached" },
  "account-runtime-unavailable": { slug: "account-runtime-unavailable", key: "accountRuntimeUnavailable" },
};

/** Why a model start could not install the missing engine, as the main process names it. */
const ENGINE_INSTALL_CAUSES: Record<string, string> = {
  unreachable: "engineDownloadUnreachable",
  checksum: "engineDownloadChecksum",
  "no-release": "engineDownloadNoRelease",
};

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

/** The entry for a failure on the docs' error page, in the reader's language when the docs have one, English otherwise. */
export function articleUrl(slug: string, language: string): string {
  const folder = language !== "en" && translations[language] ? `${language}/` : "";
  return `${DOCS}/${folder}error#${slug}`;
}

function withArticle(message: string, slug: string, language: string, options: Options): string {
  const url = articleUrl(slug, language);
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
  "missing-library": { key: "imageErrorMissingLibrary", slug: "image-engine-would-not-start" },
  "unsupported-cpu": { key: "imageErrorUnsupportedCpu", slug: "image-engine-unsupported-cpu" },
  "unsupported-platform": { key: "imageErrorUnsupportedPlatform" },
  "download-failed": { key: "imageErrorEngineDownload" },
  E_MODEL_MISSING: { key: "imageErrorNoModel" },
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
