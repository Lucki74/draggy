import { logRendererEvent, logSwallow, swallowed } from "./logger";

let copyHandler: ((text: string) => Promise<void>) | null = null;

/** Has someone else write to the clipboard, for the page on a paired device: its frame may not do that itself. */
export function setCopyHandler(handler: typeof copyHandler): void {
  copyHandler = handler;
}

/** Puts text on the clipboard, with HTML beside it for editors that take formatting, and says whether
 * it got there, so a copy button only claims what actually happened. */
export async function copyText(text: string, html?: string): Promise<boolean> {
  // WebKit allows the write only inside the click, so nothing may be awaited before it.
  if (!copyHandler && html && typeof ClipboardItem !== "undefined" && typeof navigator.clipboard?.write === "function") {
    try {
      const item = new ClipboardItem({
        "text/plain": new Blob([text], { type: "text/plain" }),
        "text/html": new Blob([html], { type: "text/html" }),
      });
      await navigator.clipboard.write([item]);
      return true;
    } catch (error) {
      logSwallow("clipboard", error, "ClipboardItem write refused, writing the text alone");
    }
  }
  try {
    await (copyHandler ? copyHandler(text) : navigator.clipboard.writeText(text));
    return true;
  } catch (error) {
    logRendererEvent("clipboard", "WARN", "copy failed", { error: error instanceof Error ? error.message : String(error) });
    return false;
  }
}

/** Escapes everything that could open markup, quotes included, so no content can break out of the page. */
export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, "&amp;")
    .replace(/</g, "&lt;")
    .replace(/>/g, "&gt;")
    .replace(/"/g, "&quot;")
    .replace(/'/g, "&#39;");
}

/** Copies text still on its way, such as an IPC answer. WebKit allows a clipboard write only inside
 * the click, so the write starts now and takes the text when it arrives. Where that write is missing
 * or refused, it writes the text once it arrives instead. */
export async function copyPendingText(text: Promise<string>): Promise<boolean> {
  // A path below may fail before it awaits the text; this keeps the text's rejection handled meanwhile.
  text.catch(swallowed("clipboard", "the copy reports its own failure"));
  const clipboard = typeof navigator === "undefined" ? undefined : navigator.clipboard;
  if (typeof ClipboardItem !== "undefined" && typeof clipboard?.write === "function") {
    try {
      const blob = text.then((value) => new Blob([value], { type: "text/plain" }));
      blob.catch(swallowed("clipboard", "the copy reports its own failure"));
      await clipboard.write([new ClipboardItem({ "text/plain": blob })]);
      return true;
    } catch (error) {
      logSwallow("clipboard", error, "ClipboardItem write refused, writing the text once it arrives");
    }
  }
  try {
    await navigator.clipboard.writeText(await text);
    return true;
  } catch (error) {
    logRendererEvent("clipboard", "WARN", "copy failed", { error: error instanceof Error ? error.message : String(error) });
    return false;
  }
}

export const generateId = (): string => {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return crypto.randomUUID();
  }
  const bytes = new Uint8Array(16);
  if (typeof crypto !== "undefined" && typeof crypto.getRandomValues === "function") {
    crypto.getRandomValues(bytes);
  }
  return Array.from(bytes, (b) => b.toString(16).padStart(2, "0")).join("");
};

// eslint-disable-next-line no-control-regex
const CONTROL_CHARS_RE = /[\x00-\x08\x0B\x0C\x0E-\x1F\x7F-\x9F\uFFFD]/;

export const isBinary = (str: string): boolean => {
  if (!str) return false;
  if (str.startsWith("data:")) return false;
  // Control characters and U+FFFD mark binary; letters outside ASCII (Cyrillic, CJK) are ordinary text.
  return CONTROL_CHARS_RE.test(str);
};

/** The text of a file's bytes. Windows saves "Unicode" text as UTF-16, which its byte order mark gives away. */
export const decodeText = (bytes: Uint8Array): string => {
  let encoding = "utf-8";
  if (bytes[0] === 0xff && bytes[1] === 0xfe) encoding = "utf-16le";
  if (bytes[0] === 0xfe && bytes[1] === 0xff) encoding = "utf-16be";
  return new TextDecoder(encoding).decode(bytes);
};

// eslint-disable-next-line no-control-regex
const INVISIBLE_CONTROL_RE = /[\x00-\x08\x0B\x0C\x0E-\x1F\x7F-\x9F]/g;

/** Text without its invisible control characters. U+FFFD stays: it is a visible sign the writer may have meant. */
export const withoutControlChars = (text: string): string => text.replace(INVISIBLE_CONTROL_RE, "");

export interface FileProgressEvent {
  file?: string;
  loaded?: number;
  total?: number;
}

/** One figure for a multi-file download. Per-file counts make a tokenizer hit 100% then fall back
 * to nought, so files are summed by name instead. */
export function createFileProgressTracker(): (event: FileProgressEvent) => number {
  const files = new Map<string, { loaded: number; total: number }>();
  let total = 0;
  let percent = 0;

  return (event) => {
    const fileTotal = event.total || 0;
    if (fileTotal <= 0) return percent;

    const key = event.file || "";
    const seen = files.get(key);
    files.set(key, {
      total: fileTotal,
      // Events can repeat for the same file; a file never un-downloads.
      loaded: Math.max(seen?.loaded ?? 0, event.loaded || 0),
    });

    const previousTotal = total;
    let loaded = 0;
    total = 0;
    for (const file of files.values()) {
      loaded += file.loaded;
      total += file.total;
    }

    const measured = total > 0 ? (loaded / total) * 100 : 0;
    // A newly discovered file makes the job bigger, so going back is honest.
    // While the job stays the same size the figure only ever grows.
    percent = total === previousTotal ? Math.max(percent, measured) : measured;
    return percent;
  };
}

export function safeJsonParse<T = unknown>(text: string): T | null {
  try {
    return JSON.parse(text) as T;
  } catch {
    return null;
  }
}

export function writeLocalStorage(key: string, value: string): boolean {
  try {
    localStorage.setItem(key, value);
    return true;
  } catch (error) {
    logSwallow("app", error, "localStorage write refused");
    return false;
  }
}

export function hostnameOf(url: string): string {
  try {
    return new URL(url).hostname;
  } catch {
    return "";
  }
}

/** The part of a hostname a person would actually name it by: "bbc" for "www.bbc.co.uk". Used for
 * the little site badge on a search result. */
export function siteLabel(hostname: string): string {
  const clean = hostname.replace(/^www\./i, "").toLowerCase();
  if (!clean) return "?";

  const parts = clean.split(".").filter(Boolean);
  if (parts.length === 0) return "?";

  // Drop the public suffix, including two-part ones such as .co.uk.
  const SHORT_SUFFIXES = new Set(["co", "com", "org", "net", "gov", "ac", "edu"]);
  let name = parts[0];
  if (parts.length > 2 && SHORT_SUFFIXES.has(parts[parts.length - 2])) {
    name = parts[parts.length - 3];
  } else if (parts.length > 1) {
    name = parts[parts.length - 2];
  }

  return name || clean;
}

/** A stable colour for a site badge, derived from the name. Fetching favicons from Google announced
 * every domain the user looked at, and was blocked. */
/** A reply as one line of plain text for a preview: markdown markers and code blocks removed, so
 * `**VRAM**` reads as VRAM. */
export function plainPreview(markdown: string): string {
  return String(markdown || "")
    .replace(/```[\s\S]*?```/g, " ")
    .replace(/^\s{0,3}#{1,6}\s+/gm, "")
    .replace(/^\s*>\s?/gm, "")
    .replace(/^\s*[-*+]\s+/gm, "")
    .replace(/(\*\*|__|`)/g, "")
    .replace(/\s+/g, " ")
    .trim();
}

export function hueFor(text: string): number {
  let hash = 0;
  for (let i = 0; i < text.length; i++) {
    hash = (hash * 31 + text.charCodeAt(i)) % 360000;
  }
  return hash % 360;
}

/** How much of the first message is used to name a chat. */
export const TITLE_LENGTH = 40;

/** Names a chat after the message that started it. Asking a model was slow and sometimes titled the
 * chat with its own refusal; a wrong title is worse. */
export function titleFromContent(content: string, fallback: string): string {
  const trimmed = content.trim().replace(/\s+/g, " ");
  if (!trimmed) return fallback;

  if (trimmed.length <= TITLE_LENGTH) return trimmed;

  // Prefer to stop at a word boundary rather than mid-word.
  const cut = trimmed.slice(0, TITLE_LENGTH);
  const lastSpace = cut.lastIndexOf(" ");
  const head = lastSpace > TITLE_LENGTH / 2 ? cut.slice(0, lastSpace) : cut;

  return head.trimEnd() + "...";
}

/** The bytes a call may spread onto the stack at once. */
const BYTES_PER_CALL = 8192;

export function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let start = 0; start < bytes.length; start += BYTES_PER_CALL) {
    binary += String.fromCharCode.apply(null, bytes.subarray(start, start + BYTES_PER_CALL) as unknown as number[]);
  }
  return btoa(binary);
}

/** A plain loop, since `Uint8Array.from` with a callback freezes the window for seconds on a large file. */
export function fromBase64(text: string): Uint8Array<ArrayBuffer> {
  const binary = atob(text);
  const bytes = new Uint8Array(binary.length);
  for (let at = 0; at < binary.length; at++) bytes[at] = binary.charCodeAt(at);
  return bytes;
}

/** The day on the reader's clock, as 2026-09-06. `toISOString` would name the day in UTC. */
export function localDay(date: Date): string {
  const pad = (value: number) => String(value).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

/** Case and accents out of the way, so "Réglages" and "reglages" are one word. */
export const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase().replace(/œ/g, "oe");
