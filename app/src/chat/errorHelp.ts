import { createContext } from "react";
import { providerOf } from "../ai/providers";
import { translations } from "../translations";
import type { OpenSettings } from "../settings/pages";
import type { ProviderInstance } from "../types";

/** Where a failure's text sends the reader: a provider's settings, its sign-in, the model menu or a settings page. */
export type ErrorHelp = "provider" | "signIn" | "pickModel" | "models" | "hooks";

export interface ErrorHelpActions {
  /** The model in use, whose provider is meant when several fit the text. */
  model: string;
  openSettings: OpenSettings;
  /** Absent where the screen has no model menu. */
  pickModel?: () => void;
}

/** Null on a screen that cannot open settings, such as a paired phone: the text stands alone there. */
export const ErrorHelpContext = createContext<ErrorHelpActions | null>(null);

/** By the article of the docs' error page a failure links to, which every language and every saved chat has. */
const BY_ARTICLE: Record<string, ErrorHelp> = {
  "provider-invalid-key": "provider",
  "provider-tools-unsupported": "provider",
  "account-signed-out": "signIn",
  "provider-no-credit": "pickModel",
  "account-limit-reached": "pickModel",
  "provider-model-not-found": "pickModel",
  "provider-region-unavailable": "pickModel",
  "provider-silent": "pickModel",
  "image-not-supported": "pickModel",
  "tool-call-unreadable": "pickModel",
  "unsupported-architecture": "pickModel",
  "colibri-unsupported-model": "pickModel",
};

/** Texts without an article of their own, or with one that says something else, by translation key. */
const BY_SENTENCE: Record<string, ErrorHelp> = {
  imageErrorNoEngine: "models",
  imageErrorMissingLibrary: "models",
  imageErrorNoModel: "models",
  imageErrorModelGone: "models",
  hooksUntrustedNotice: "hooks",
  hookFixInSettings: "hooks",
  providerToolsOrThinking: "pickModel",
};

/** Failures that can pass by themselves, so trying again comes before any other way out. */
const MAY_PASS = new Set(["provider-silent", "tool-call-unreadable"]);

const articleOf = (text: string) => /\/error#([\w-]+)/.exec(text)?.[1] ?? "";

/** Whether a text is this sentence, whatever was filled into its `{name}` slots. */
const says = (text: string, sentence: string) => sentence.split(/\{\w+\}/).every((part) => text.includes(part));

export function errorHelp(text: string): ErrorHelp | null {
  const key = Object.keys(BY_SENTENCE).find((name) => Object.values(translations).some((table) => table[name] && says(text, table[name])));
  return (key ? BY_SENTENCE[key] : BY_ARTICLE[articleOf(text)]) ?? null;
}

/** Whether trying again unchanged can work, so Retry stays the first choice. */
export const mayPass = (text: string) => !errorHelp(text) || MAY_PASS.has(articleOf(text));

/** The provider a failure names. The model may have been changed since, so its provider goes first only when it fits. */
export function failedProvider(text: string, model: string, instances: ProviderInstance[]): string | undefined {
  const current = providerOf(model) ?? undefined;
  const named = instances.filter((instance) => text.includes(instance.label));
  const longest = Math.max(...named.map((instance) => instance.label.length));
  const best = named.filter((instance) => instance.label.length === longest);
  return (best.find((instance) => instance.id === current) ?? best[0])?.id ?? current;
}
