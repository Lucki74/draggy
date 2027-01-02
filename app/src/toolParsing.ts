import { safeJsonParse } from "./utils";
import { PartialArgsScanner, firstArg } from "./agent/partialArgs";
import { allToolNames, onRegistryChange } from "./tools/registry";

export const TOOL_MARKER_RE = /<tool|<function|<invoke|<search_|<read_|<run_|<browser_|<create_|"name"/i;
export const TOOL_MARKER_OVERLAP = 16;

/** New text without one of these cannot finish a call, since every form ends in `>` or `}`.
 * The backtick is a safety margin, because it moves the fences that hide a call. */
export const TOOL_CLOSER_RE = /[>}`]/;

export const MAX_TOOL_LOOPS = 75;
export const STREAM_UI_INTERVAL_MS = 50;

const TOOL_TAG_RE =
  /<(?:tool|tool_call|function|invoke)>([\s\S]*?)<\/(?:tool|tool_call|function|invoke)>/i;

const REACT_TOOL_RE = /<tool\s+([a-zA-Z0-9_]+)\s*=\s*(\{[\s\S]*?\})\s*\/?>?/i;

/** Every tag that opens or closes reasoning: the usual pair, and Mistral's own in brackets. */
export const THINK_TAG_RE = /<\/?think>|\[\/?THINK\]/i;
export const THINK_CLOSER_RE = /<\/think>|\[\/THINK\]/i;
const EVERY_THINK_TAG_RE = new RegExp(THINK_TAG_RE.source, "gi");
/** The end of a text that may still become one of those tags. */
export const THINK_TAG_START_RE = /[<[]\/?(?:t|th|thi|thin|think)?$/i;
/** A line up to a tag the model meant as one. Prose that names a tag puts a space, a quote or a bracket before it. */
const MEANT_TAG_RE = /^\s*$|[^\s"'`\u201c\u201d\u2018\u2019\u00ab([{*]$/;

const FENCED_BLOCK_RE = /```[\s\S]*?(?:```|$)/g;
const INLINE_CODE_RE = /`[^`\n]*`/g;

const FUNCTION_ENVELOPE_RE =
  /\{\s*"type"\s*:\s*"function"[\s\S]*?(?:\}\s*)+/gi;

const TOOL_CALLS_ENVELOPE_RE =
  /\{\s*"tool_calls"\s*:[\s\S]*?(?:\}\s*)+/gi;

const ORPHAN_BRACE_LINE_RE = /(?:^|\n)[ \t]*[{}[\]]+[ \t]*(?=\n|$)/g;

/** The whole JSON object that opens at `start`, nested ones included, or null when it never closes. The lazy
 * pattern alone stops at the first pair of closing braces, which cuts a call whose arguments nest. */
function balancedObjectAt(text: string, start: number): string | null {
  let depth = 0;
  let inString = false;
  for (let i = start; i < text.length; i++) {
    const ch = text[i];
    if (inString) {
      if (ch === "\\") i++;
      else if (ch === '"') inString = false;
      continue;
    }
    if (ch === '"') inString = true;
    else if (ch === "{") depth++;
    else if (ch === "}" && --depth === 0) return text.slice(start, i + 1);
  }
  return null;
}

function protectCode(text: string): { masked: string; restore: (value: string) => string } {
  const stored: string[] = [];

  const mask = (match: string) => {
    stored.push(match);
    return `__DRAGGY_CODE_${stored.length - 1}__`;
  };

  const masked = text.replace(FENCED_BLOCK_RE, mask).replace(INLINE_CODE_RE, mask);

  return {
    masked,
    restore: (value) =>
      value.replace(
        /__DRAGGY_CODE_(\d+)__/g,
        (whole, index) => stored[Number(index)] ?? whole,
      ),
  };
}

export interface ToolParser {
  detect: (raw: string) => string | null;
  /** `thoughtApart`: the reasoning came in a field of its own, so a tag in the reply is text. */
  strip: (raw: string, thoughtApart?: boolean) => string;
}

function escapeForRegex(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
}

export function createToolParser(names: string[]): ToolParser {
  const safeNames = names.filter(Boolean).map(escapeForRegex);
  const alternation = safeNames.join("|") || "__no_tools__";

  const shorthandTagRe = new RegExp(
    `<(${alternation})>([\\s\\S]*?)</\\1>`,
    "i",
  );

  const malformedTagRe = new RegExp(
    `<(${alternation})\\s*(\\{[\\s\\S]*?\\})`,
    "i",
  );

  const bareJsonRe = new RegExp(
    `\\{\\s*"name"\\s*:\\s*"(?:${alternation})"\\s*,\\s*"(?:args|arguments|parameters)"\\s*:\\s*\\{[\\s\\S]*?\\}\\s*\\}`,
    "i",
  );

  const stripPatterns: RegExp[] = [
    new RegExp(
      `<(?:tool|tool_call|function|invoke|${alternation})>[\\s\\S]*?(<\\/(?:tool|tool_call|function|invoke|${alternation})>|$)`,
      "gi",
    ),
    new RegExp(`<(?:${alternation})\\s*\\{[\\s\\S]*?\\}\\}?>?`, "gi"),
    new RegExp(
      `\\{\\s*"name"\\s*:\\s*"(?:${alternation})"[\\s\\S]*?\\}\\s*\\}`,
      "gi",
    ),
    /<tool\s+[a-zA-Z0-9_]+\s*=\s*\{[\s\S]*?\}\s*\/?>?/gi,
    FUNCTION_ENVELOPE_RE,
    TOOL_CALLS_ENVELOPE_RE,
    ORPHAN_BRACE_LINE_RE,
  ];

  // A call shown as an example inside a fenced block is prose, not a request to run it. A reply that is only
  // a fenced block is the model wrapping its real call, so that one is still read.
  const detect = (raw: string): string | null => {
    const fences: string[] = [];
    const masked = raw.replace(FENCED_BLOCK_RE, (block) => {
      fences.push(block);
      return `__DRAGGY_FENCE_${fences.length - 1}__`;
    });
    if (fences.length === 0) return detectIn(raw);
    const found = detectIn(masked);
    if (found) return found.replace(/__DRAGGY_FENCE_(\d+)__/g, (whole, index) => fences[Number(index)] ?? whole);
    return masked.trim().match(/^__DRAGGY_FENCE_\d+__$/) ? detectIn(raw) : null;
  };

  const detectIn = (raw: string): string | null => {
    const tagged = raw.match(TOOL_TAG_RE);
    if (tagged) return tagged[1];

    const shorthand = raw.match(shorthandTagRe);
    if (shorthand) {
      const name = shorthand[1];
      const inner = shorthand[2].trim();
      const parsed = inner.startsWith("{")
        ? safeJsonParse<Record<string, unknown>>(inner)
        : null;

      if (parsed) return JSON.stringify({ name, args: parsed });
      return JSON.stringify({ name, args: primaryArgument(name, inner) });
    }

    const malformed = raw.match(malformedTagRe);
    if (malformed) {
      const jsonStr = malformed[2].replace(/\}\}+$/, "}").replace(/>$/, "").trim();
      const parsed = safeJsonParse<Record<string, unknown>>(jsonStr);
      if (parsed) return JSON.stringify({ name: malformed[1], args: parsed });
    }

    const bareJson = raw.match(bareJsonRe);
    if (bareJson) return balancedObjectAt(raw, bareJson.index ?? 0) ?? bareJson[0];

    const reactStyle = raw.match(REACT_TOOL_RE);
    if (reactStyle) {
      const jsonStr = reactStyle[2]
        .replace(/\}\}+>?$/, "}")
        .replace(/>$/, "")
        .trim();
      const args = safeJsonParse<Record<string, unknown>>(jsonStr);
      if (args) return JSON.stringify({ name: reactStyle[1], args });
    }

    return null;
  };

  const strip = (raw: string, thoughtApart = false): string => {
    const { masked, restore } = protectCode(raw);

    let text = thoughtApart ? masked : splitThought(masked).answer;
    for (const pattern of stripPatterns) text = text.replace(pattern, "");

    return restore(text).trim();
  };

  return { detect, strip };
}

const PRIMARY_ARGUMENT: Record<string, string> = {
  search_web: "query",
  search_library: "query",
  read_url: "url",
  browser_navigate: "url",
  browser_press_key: "key",
};

function primaryArgument(name: string, value: string): Record<string, string> {
  const key = PRIMARY_ARGUMENT[name] || "query";
  return { [key]: value };
}

let activeParser = createToolParser(allToolNames());

onRegistryChange(() => {
  activeParser = createToolParser(allToolNames());
});

export function detectToolCall(raw: string): string | null {
  return activeParser.detect(raw);
}

export function stripToolSyntax(raw: string, thoughtApart = false): string {
  return activeParser.strip(raw, thoughtApart);
}

/** Whether the tag at `index` stands where a model puts its own. */
function meantAsTag(text: string, index: number): boolean {
  const lineStart = index === 0 ? 0 : text.lastIndexOf("\n", index - 1) + 1;
  return MEANT_TAG_RE.test(text.slice(lineStart, index));
}

/** Splits a reply that carries its reasoning between tags; `thought` is the first of it. `text` has its code masked.
 * `openAnywhere` also takes an open tag inside a sentence, for speech, which cannot be taken back. */
function splitThought(text: string, openAnywhere = false): { thought: string | null; answer: string } {
  let thought: string | null = null;
  let answer = "";
  let at = 0;
  const tags = [...text.matchAll(EVERY_THINK_TAG_RE)];
  for (const [position, tag] of tags.entries()) {
    if (tag.index < at) continue;
    const after = tag.index + tag[0].length;
    if (tag[0][1] === "/") {
      // Many chat templates write the opening tag themselves, so only the closing one reaches the reply.
      if (thought !== null || !meantAsTag(text, tag.index)) continue;
      thought = text.slice(0, tag.index);
      at = after;
      continue;
    }
    const before = answer + text.slice(at, tag.index);
    // Mistral's pair counts only before the answer, since a bracketed word can be prose.
    if (tag[0][0] === "[" && before.trim()) continue;
    const closer = tags.slice(position + 1).find((later) => later[0][1] === "/" && later[0][0] === tag[0][0]);
    const meant = meantAsTag(text, tag.index) || (closer ? meantAsTag(text, closer.index) : openAnywhere);
    if (!meant) continue;
    thought ??= text.slice(after, closer?.index);
    answer = before;
    at = closer ? closer.index + closer[0].length : text.length;
  }
  return { thought, answer: answer + text.slice(at) };
}

/** The reasoning a reply carries between tags, closed or still open while streaming. A tag inside code is text. */
export function extractThought(raw: string): string | null {
  if (!THINK_TAG_RE.test(raw)) return null;
  const { masked, restore } = protectCode(raw);
  const { thought } = splitThought(masked);
  return thought === null ? null : restore(thought);
}

/** A reply without the reasoning it carries between tags. */
export function stripThought(raw: string, openAnywhere = false): string {
  if (!THINK_TAG_RE.test(raw)) return raw;
  const { masked, restore } = protectCode(raw);
  return restore(splitThought(masked, openAnywhere).answer);
}

export function parseToolCall(rawJson: string): {
  name?: string;
  args?: Record<string, unknown>;
} {
  let clean = rawJson.trim();
  if (clean.startsWith("```json")) clean = clean.replace(/^```json\n?/, "");
  else if (clean.startsWith("```")) clean = clean.replace(/^```\n?/, "");
  if (clean.endsWith("```")) clean = clean.replace(/\n?```$/, "");

  const json = clean.match(/\{[\s\S]*\}/);
  if (!json) return {};

  const parsed = safeJsonParse<{
    name?: string;
    args?: Record<string, unknown>;
    arguments?: Record<string, unknown>;
    parameters?: Record<string, unknown>;
  }>(json[0]);

  if (!parsed) return {};

  return {
    name: parsed.name,
    args: parsed.args ?? parsed.arguments ?? parsed.parameters,
  };
}

/** Reads a file call that is still streaming. Both scanners resume, so each chunk costs only its new text.
 * Use one reader per model pass and give it the whole text so far. */
export class FileStreamingArgsReader {
  private readonly outer = new PartialArgsScanner();
  private readonly inner = new PartialArgsScanner();

  /** Characters scanned in all. Tests use it to prove the work stays linear. */
  get scanned(): number {
    return this.outer.scanned + this.inner.scanned;
  }

  read(argsOrJson: string): { filename?: string; content?: string } {
    // Text-format calls arrive as `<tool>{"name": .., "args": {..}}`, so the arguments sit one object down.
    const start = argsOrJson.indexOf("{");
    let parsed = this.outer.update(start < 0 ? "" : argsOrJson.slice(start));
    if (!firstArg(parsed, ["filename", "path", "content"])) {
      const wrapped = firstArg(parsed, ["args", "arguments", "parameters"]);
      if (wrapped?.kind === "json" && wrapped.value.startsWith("{")) parsed = this.inner.update(wrapped.value);
    }
    const pick = (keys: string[]) => {
      const arg = firstArg(parsed, keys);
      return arg?.kind === "string" ? arg.value : undefined;
    };
    return { filename: pick(["filename", "path"]), content: pick(["content"]) };
  }
}

/** Reads unescaped partial content from an unfinished streaming file tool call. */
export function extractFileStreamingArgs(argsOrJson: string): { filename?: string; content?: string } {
  return new FileStreamingArgsReader().read(argsOrJson);
}
