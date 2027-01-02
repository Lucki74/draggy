import type { AccountStatus, ProviderCapability } from "../types";
import { fill } from "../onboarding/text";

export type Translate = (key: string) => string;

export const CAPABILITIES: { flag: ProviderCapability; label: string }[] = [
  { flag: "tools", label: "capabilityTools" },
  { flag: "vision", label: "capabilityVision" },
  { flag: "thinking", label: "capabilityThinking" },
];

/** What the user may say about an ability. Null leaves it to what Draggy finds. */
export const CHOICES = [
  { value: null, name: "automatic" },
  { value: true, name: "answerYes" },
  { value: false, name: "answerNo" },
] as const;

/** The catalog entry a found server with no known signature is named after. */
export const GENERIC = "openai-compatible";

/** Servers that can repeat at other addresses under one catalog name, so the user may name each. */
export const NAMEABLE = new Set(["custom", GENERIC]);

/** A provider's name in the narrow list. Found servers were once saved under a long name with the port at its end, which
 * was cut off, so those go by the port as well. */
export function listName(label: string, t: Translate): string {
  const port = /^OpenAI-compatible server \(:(\d+)\)$/.exec(label)?.[1];
  return port ? fill(t("foundPort"), { port }) : label;
}

const LOOPBACK = new Set(["127.0.0.1", "localhost", "[::1]"]);

export const hostOf = (baseUrl: string) => {
  try {
    return new URL(baseUrl).host;
  } catch {
    return baseUrl;
  }
};

/** The host two addresses of one server share: `localhost` is what a certificate names, 127.0.0.1 what a scan finds. */
export const serverOf = (baseUrl: string) => hostOf(baseUrl).replace(/^localhost(?=:|$)/, "127.0.0.1");

/** Plain http to anything but this computer: readable by whoever is on the network in between. */
export function isUnencrypted(baseUrl: string): boolean {
  try {
    const url = new URL(baseUrl);
    return url.protocol === "http:" && !LOOPBACK.has(url.hostname);
  } catch {
    return false;
  }
}

const OWN_RANGES = /^(127|10|192\.168|169\.254|172\.(1[6-9]|2\d|3[01])|100\.(6[4-9]|[7-9]\d|1[01]\d|12[0-7]))\./;
const OWN_NAMES = /^(\[(::1\]|f[cd]|fe[89ab]).*|[^.[]+|.+\.(local|lan|internal|home\.arpa|ts\.net))$/;

/** Whether an address is on this computer or in a network of the person's own, where a request costs no money. */
export function isOwnNetwork(baseUrl: string): boolean {
  try {
    const { hostname } = new URL(baseUrl);
    return /^[\d.]+$/.test(hostname) ? OWN_RANGES.test(hostname) : OWN_NAMES.test(hostname);
  } catch {
    return false;
  }
}

/** The fullest plan-wide window, for the note beside the plan in the list. */
export function usageNote(status: AccountStatus | null): string | null {
  const used = (status?.signedIn ? (status.limits ?? []) : [])
    .filter((limit) => limit.windowMins && !limit.model && !limit.spend)
    .map((limit) => Math.round(limit.usedPercent));
  return used.length ? `${Math.max(...used)}%` : null;
}
