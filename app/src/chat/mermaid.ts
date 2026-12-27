/** Lazy Mermaid loader. The library is its own chunk and loads on the first diagram only. */
import { uiText } from "../i18n";
import { loadsFiles, withoutEscapes } from "./safeCss";

type MermaidApi = typeof import("mermaid").default;

let loading: Promise<MermaidApi> | null = null;
const cache = new Map<string, string>();
let cachedChars = 0;
let counter = 0;
let configured = "";
let queue: Promise<unknown> = Promise.resolve();

const MAX_SOURCE = 50_000;
const MAX_CACHE_CHARS = 8_000_000;
const MAX_CANVAS_SIDE = 8192;
const MAX_CANVAS_AREA = 32_000_000;
const NODE_SIZE = { wrappingWidth: 200, minNodeWidth: 0 };
const SVG_ROOT = /^\s*(<\?xml[^>]*>\s*)?<svg[\s>]/;

const TOKENS = {
  bg: ["--surface-base", "#ffffff"],
  raised: ["--surface-raised", "#f3f4f6"],
  text: ["--text-primary", "#1a1e24"],
  line: ["--text-secondary", "#565b62"],
  accent: ["--accent", "#d55e00"],
} as const;

export function isDarkTheme(): boolean {
  return typeof document !== "undefined" && document.body.classList.contains("dark");
}

/** Accepts only hex or rgb(a) colours, so a theme value can never break out of an SVG attribute. */
export function safeColor(value: string, fallback: string): string {
  return /^(#[0-9a-f]{3,8}|rgba?\([\d\s.,%]+\))$/i.test(value) ? value : fallback;
}

function token(name: keyof typeof TOKENS): string {
  const [variable, fallback] = TOKENS[name];
  if (typeof document === "undefined") return fallback;
  const value = safeColor(getComputedStyle(document.body).getPropertyValue(variable).trim(), fallback);
  return value || fallback;
}

export function themeVariables() {
  return {
    background: token("bg"),
    primaryColor: token("raised"),
    primaryTextColor: token("text"),
    primaryBorderColor: token("line"),
    lineColor: token("line"),
    secondaryColor: token("raised"),
    tertiaryColor: token("bg"),
    textColor: token("text"),
    noteBkgColor: token("raised"),
    noteTextColor: token("text"),
    darkMode: isDarkTheme(),
  };
}

type GroupBy = <T>(items: Iterable<T>, keyOf: (item: T, index: number) => PropertyKey) => Record<PropertyKey, T[]>;

/** Mermaid's parser calls Object.groupBy, which the Safari 17.0 web view on macOS 14.0 lacks. */
export function addGroupBy(target: { groupBy?: GroupBy } = Object as unknown as { groupBy?: GroupBy }): void {
  target.groupBy ??= <T>(items: Iterable<T>, keyOf: (item: T, index: number) => PropertyKey) => {
    const groups: Record<PropertyKey, T[]> = Object.create(null);
    let index = 0;
    for (const item of items) (groups[keyOf(item, index++)] ??= []).push(item);
    return groups;
  };
}

function loadMermaid(): Promise<MermaidApi> {
  addGroupBy();
  loading ??= import("mermaid").then((mod) => mod.default);
  loading.catch(() => {
    loading = null;
  });
  return loading;
}

const BLOCK_COMMENT = /\/\*[\s\S]*?\*\//g;
const ANY_COMMENT = /\/\*[\s\S]*?\*\/|\/\/[^\n]*\n?/g;

/** Attributes that name a file. */
const LOADING_ATTRIBUTE = /\b(?:src|srcset|href|poster|background|style)\s*=/i;

/** Whether text in a drawing could fetch something. Mermaid drops CSS comments, which can join a name, so they are left out too. */
export function loadsFromWeb(text: string): boolean {
  if ([text, text.replace(BLOCK_COMMENT, ""), text.replace(ANY_COMMENT, "")].some(loadsFiles)) return true;
  // Up to the end of the text, as a ">" may be part of a value and end no tag.
  const tag = text.search(/<[a-z]/i);
  if (tag >= 0 && LOADING_ATTRIBUTE.test(text.slice(tag))) return true;
  return /\bsequenceDiagram\b/i.test(text) && /\bproperties\b[^\n]*\{/i.test(text);
}

/** Kinds of diagram that put labels into the page as HTML. The others do so only for a label with a formula, `$$x$$`. */
const HTML_KINDS = new Set(["architecture", "eventmodeling"]);

/** Text with its entities written out, in Mermaid's spelling (`#lt;`, and how it stores that) as well as in HTML's. */
function withoutEntities(text: string): string {
  const entities = text
    .replace(/ﬂ°°/g, "&#")
    .replace(/ﬂ°/g, "&")
    .replace(/¶ß/g, ";")
    .replace(/#(?=\d+;)/g, "&#")
    .replace(/#(?=[a-z]\w*;)/gi, "&");
  return new DOMParser().parseFromString(`<!doctype html><body>${entities.replace(/</g, "&lt;")}`, "text/html").body.textContent ?? "";
}

/** The start of a tag, or of what looks like one. A class diagram turns "~" into the brackets of a type. */
const TAG_START = /[<~][a-z/!?]/i;
/** A tag name ends only in a space, "/" or ">". So the "<b=c" and "<b$$" of a formula cannot have attributes. */
const WHOLE_TAG_NAME = /[<~](?:[!?]|\/?[a-z][\w:-]*[\s/>"'~])/i;

/** Whether a label could put an element with an attribute into the page. Mermaid does that while it measures, so the
 * finished drawing is too late to look at. Without a value no element names a file, so tags are not told apart. */
function writesElements(text: string, kind: string): boolean {
  // Read three times over, as a label may be decoded more than once.
  const forms = [text];
  for (let read = 0; read < 3; read++) forms.push(withoutEntities(withoutEscapes(forms[read])));
  if (!HTML_KINDS.has(kind) && !forms.some((form) => form.split("$").length > 4)) return false;
  return forms.some((form) => {
    const plain = form.replace(/<br\s*\/?>/gi, " ");
    const start = plain.search(TAG_START);
    if (start >= 0 && LOADING_ATTRIBUTE.test(plain.slice(start))) return true;
    const tag = WHOLE_TAG_NAME.exec(plain);
    return tag !== null && /[^\s=]\s*=/.test(plain.slice(tag.index + tag[0].length));
  });
}

/** Reads a diagram as Mermaid does, with its directives, comments and YAML resolved, and says whether drawing it could fetch something. */
async function drawsFromWeb(mermaid: MermaidApi, source: string): Promise<boolean> {
  const parsed = await mermaid.parse(source);
  const texts: string[] = [];
  JSON.stringify(parsed.config, (key, value: unknown) => {
    texts.push(key);
    if (typeof value === "string") texts.push(value);
    return value;
  });
  const diagram = await mermaid.mermaidAPI.getDiagramFromText(source);
  if ([diagram.text, ...texts].some(loadsFromWeb)) return true;
  if ([source, diagram.text, ...texts].some((text) => writesElements(text, parsed.diagramType))) return true;
  const { nodes } = (diagram.db as { getData?: () => { nodes?: { img?: unknown }[] } }).getData?.() ?? {};
  // Without a list of nodes, the key of a picture is looked for in the text, escapes and folds aside.
  return nodes ? nodes.some((node) => Boolean(node.img)) : /@\{.*img/is.test(withoutEscapes(diagram.text).replace(/\s/g, ""));
}

interface BarChart {
  yAxis: { title: string };
  plots: { type: string; data: [unknown, number][] }[];
}

/** Mermaid starts a chart's scale at its smallest value, which leaves that value's bar with no height. A bar chart that
 * names no range of its own gets one from zero, unless it has values below zero. */
export async function withBarsFromZero(mermaid: Pick<MermaidApi, "mermaidAPI">, source: string): Promise<string> {
  if (!/\bxychart/.test(source) || /^[ \t]*y-axis\b[^\n]*-->/m.test(source)) return source;
  const { db } = await mermaid.mermaidAPI.getDiagramFromText(source);
  const { plots = [], yAxis } = (db as { getXYChartData?: () => BarChart }).getXYChartData?.() ?? {};
  const values = plots.flatMap((plot) => plot.data.map(([, value]) => value));
  const top = Math.max(...values);
  if (!plots.some((plot) => plot.type === "bar") || Math.min(...values) < 0 || !(top > 0)) return source;
  // The last line about an axis counts, so it repeats the title an earlier one gave.
  return `${source}\ny-axis "${yAxis?.title ?? ""}" 0 --> ${top}`;
}

const ADDRESSES = new Set(["background", "data", "href", "poster", "src", "srcset"]);
/** A drawing refers to its own arrowheads and gradients by id. */
const OWN_PARTS = /url\(\s*["']?#[^"')]*["']?\s*\)/gi;

/** Mermaid writes links as xlink:href without saying what xlink is, and such an SVG shows nothing. */
const withLinkNames = (svg: string): string =>
  svg.includes("xlink:") && !/<svg\b[^>]*\sxmlns:xlink=/.test(svg) ? svg.replace(/<svg\b/, '$& xmlns:xlink="http://www.w3.org/1999/xlink"') : svg;

/** Mermaid can leave HTML's spelling in a drawing, like `&nbsp;` or an open `<br>`, and such an SVG shows nothing.
 * Read as HTML and written out again it is valid, and only then it is checked. */
function withSvgSpelling(svg: string): string {
  if (!new DOMParser().parseFromString(svg, "image/svg+xml").querySelector("parsererror")) return svg;
  const drawing = new DOMParser().parseFromString(svg, "text/html").querySelector("svg");
  // The serializer names the namespaces itself, and some then write one twice.
  drawing?.querySelectorAll("[xmlns]").forEach((element) => element.removeAttribute("xmlns"));
  return drawing ? new XMLSerializer().serializeToString(drawing) : svg;
}

/** Whether a finished drawing still names a file, read as the page reads it, with entities and escapes resolved. */
export function drawingLoads(svg: string): boolean {
  const root = new DOMParser().parseFromString(svg, "image/svg+xml");
  if (root.querySelector("parsererror")) return true;
  const loads = (css: string) => loadsFiles(withoutEscapes(css).replace(OWN_PARTS, ""));
  return [...root.querySelectorAll("*")].some((element) => {
    if (element.localName === "style" && loads(element.textContent ?? "")) return true;
    return [...element.attributes].some(({ localName, value }) =>
      // A link waits for a click.
      ADDRESSES.has(localName) ? element.localName !== "a" && !/^\s*(?:#|data:image\/)/i.test(value) : loads(value),
    );
  });
}

export type MermaidResult = { ok: true; svg: string } | { ok: false; error: string };

/** Renders one diagram to SVG text; never throws. Renders run one at a time; results are cached per theme and source.
 * isCancelled is checked when the render reaches the front of the queue, so an unmounted block skips the work. */
export function renderMermaid(source: string, isCancelled: () => boolean = () => false): Promise<MermaidResult> {
  const run = queue.then(() => renderOne(source, isCancelled));
  queue = run;
  return run;
}

export function cachedKeys(): string[] {
  return [...cache.keys()];
}

/** Keeps at most 30 diagrams and about 8M characters of SVG, evicting the oldest first. */
export function remember(key: string, svg: string): void {
  while (cache.size > 0 && (cache.size >= 30 || cachedChars + svg.length > MAX_CACHE_CHARS)) {
    const oldest = cache.keys().next().value as string;
    cachedChars -= cache.get(oldest)?.length ?? 0;
    cache.delete(oldest);
  }
  cache.set(key, svg);
  cachedChars += svg.length;
}

/** Mermaid leaves its temp render node in body when a render fails. */
export function removeStrayNodes(id: string): void {
  if (typeof document === "undefined") return;
  document.getElementById(`d${id}`)?.remove();
  document.getElementById(id)?.remove();
}

/** Scale for a PNG of this size: 2x, capped by side length and total pixel area. */
export function canvasScale(width: number, height: number): number {
  const side = Math.max(width, height, 1);
  const area = Math.max(width * height, 1);
  return Math.min(2, MAX_CANVAS_SIDE / side, Math.sqrt(MAX_CANVAS_AREA / area));
}

/** Data URL that loads the SVG as an image, so its markup never runs in the page. */
export function svgDataUrl(svg: string): string {
  return `data:image/svg+xml;base64,${svgBase64(svg)}`;
}

/** Gives each returned copy its own SVG id, so the same diagram shown twice keeps its #id styles apart. */
function uniqueId(svg: string): string {
  const next = `draggy-mermaid-${++counter}`;
  return svg.replace(/draggy-mermaid-\d+/g, next);
}

async function renderOne(source: string, isCancelled: () => boolean): Promise<MermaidResult> {
  if (isCancelled()) return { ok: false, error: uiText("mermaidCancelled") };
  const vars = themeVariables();
  const theme = Object.values(vars).join("|");
  const key = `${theme}\n${source}`;
  const hit = cache.get(key);
  if (hit) return { ok: true, svg: uniqueId(hit) };
  const id = `draggy-mermaid-${++counter}`;
  try {
    if (source.length > MAX_SOURCE) throw new Error(uiText("mermaidTooLarge"));
    if (loadsFromWeb(source)) throw new Error(uiText("mermaidLoadsFromWeb"));
    const mermaid = await loadMermaid();
    if (configured !== theme) {
      mermaid.initialize({
        startOnLoad: false,
        securityLevel: "strict",
        theme: "base",
        themeVariables: vars,
        // Mermaid 12 changed the default look, layout engine and node widths. These keep diagrams as they were,
        // and set the layout per type so mindmaps keep their own.
        look: "classic",
        flowchart: { htmlLabels: false, ...NODE_SIZE, layout: "dagre" },
        state: { ...NODE_SIZE, layout: "dagre" },
        class: { layout: "dagre" },
        er: { layout: "dagre" },
        requirement: { layout: "dagre" },
        htmlLabels: false,
        // A diagram's own settings may not turn HTML labels back on. The rest are Mermaid's defaults.
        secure: [
          "secure", "securityLevel", "startOnLoad", "maxTextSize", "suppressErrorRendering", "maxEdges",
          "htmlLabels", "dompurifyConfig",
        ],
        suppressErrorRendering: true,
        maxTextSize: MAX_SOURCE,
        maxEdges: 500,
      } as Parameters<MermaidApi["initialize"]>[0]);
      configured = theme;
    }
    if (await drawsFromWeb(mermaid, source)) throw new Error(uiText("mermaidLoadsFromWeb"));
    const svg = withSvgSpelling(withLinkNames((await mermaid.render(id, await withBarsFromZero(mermaid, source))).svg));
    if (!SVG_ROOT.test(svg)) throw new Error(uiText("mermaidUnsafe"));
    if (drawingLoads(svg)) throw new Error(uiText("mermaidLoadsFromWeb"));
    remember(key, svg);
    return { ok: true, svg: uniqueId(svg) };
  } catch (error) {
    removeStrayNodes(id);
    const message = error instanceof Error ? error.message : String(error);
    return { ok: false, error: message.split("\n").find((line) => line.trim()) ?? uiText("mermaidInvalid") };
  }
}

/** Reads the SVG's size from its viewBox, falling back to width and height. */
export function svgSize(svg: string): { width: number; height: number } {
  const box = /viewBox="[-\d.]+ [-\d.]+ ([\d.]+) ([\d.]+)"/.exec(svg);
  if (box) return { width: Number(box[1]), height: Number(box[2]) };
  const w = /width="([\d.]+)/.exec(svg);
  const h = /height="([\d.]+)/.exec(svg);
  return { width: Number(w?.[1] ?? 800), height: Number(h?.[1] ?? 600) };
}

/** Adds a background rect under the diagram so a saved SVG matches the current theme. */
export function svgWithBackground(svg: string): string {
  const { width, height } = svgSize(svg);
  const box = /viewBox="([-\d.]+) ([-\d.]+) /.exec(svg);
  const rect = `<rect x="${box?.[1] ?? 0}" y="${box?.[2] ?? 0}" width="${width}" height="${height}" fill="${token("bg")}"/>`;
  return svg.replace(/<svg\b[^>]*>/, (open) => `${open}${rect}`);
}

export function svgBase64(svg: string): string {
  const bytes = new TextEncoder().encode(svg);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin);
}

/** Rasterises the SVG to a PNG data URL at 2x. */
export function svgToPng(svg: string): Promise<string> {
  const { width, height } = svgSize(svg);
  const sized = svg.replace(/<svg /, `<svg width="${width}" height="${height}" `).replace(/(<svg [^>]*?)width="100%"/, "$1");
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.onload = () => {
      const scale = canvasScale(width, height);
      if (scale < 0.5) return reject(new Error("too large, save SVG"));
      const canvas = document.createElement("canvas");
      canvas.width = Math.max(1, Math.round(width * scale));
      canvas.height = Math.max(1, Math.round(height * scale));
      const ctx = canvas.getContext("2d");
      if (!ctx) return reject(new Error("no canvas"));
      ctx.fillStyle = token("bg");
      ctx.fillRect(0, 0, canvas.width, canvas.height);
      ctx.drawImage(img, 0, 0, canvas.width, canvas.height);
      const url = canvas.toDataURL("image/png");
      if (!url.startsWith("data:image/png")) return reject(new Error("render failed"));
      resolve(url);
    };
    img.onerror = () => reject(new Error("render failed"));
    img.src = `data:image/svg+xml;base64,${svgBase64(sized)}`;
  });
}
