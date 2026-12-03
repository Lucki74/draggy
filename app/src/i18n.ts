import { useCallback } from "react";
import { translations } from "./translations";
import { logRendererOnce } from "./logger";

/** One string in the user's language. English is the fallback, and the key itself is the last
 * resort, so a string added mid-feature shows its name rather than an empty space. */
export function translate(language: string, key: string): string {
  const text = translations[language]?.[key] || translations["en"][key];
  if (text) return text;
  logRendererOnce(`i18n:${key}`, "i18n", "WARN", "missing translation", { key, language });
  return key;
}

let uiLanguage = "en";

/** Tells the parts of the interface that have no settings of their own which language is on. */
export function setUiLanguage(language: string) {
  uiLanguage = language;
}

/** The language numbers and times are written in, for code that is not handed the settings. */
export function uiLocale(): string {
  return uiLanguage;
}

/** A string for a shared control (toast, lightbox, error screen) that is not handed `t`. */
export function uiText(key: string): string {
  return translate(uiLanguage, key);
}

/** A string with its `{name}` slots filled, for code that is not handed `t`. */
export function uiFill(key: string, values: Record<string, string | number> = {}): string {
  return uiText(key).replace(/\{(\w+)\}/g, (_, name: string) => String(values[name] ?? ""));
}

/** A worker's failure in the user's language: its key when it named one, its own words otherwise. */
export function workerFailure(reply: { message?: string; key?: string; values?: Record<string, string> }): Error {
  return new Error(reply.key ? uiFill(reply.key, reply.values) : (reply.message ?? ""));
}

/** The same lookup, with an identity stable enough for a memo() to trust. */
export function useTranslator(language: string) {
  return useCallback((key: string) => translate(language, key), [language]);
}
