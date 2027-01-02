import type { ContextBreakdown } from "./agent/contextBreakdown";
import { AUX_CONTEXT, AUX_PREFIX, isAux, isRemote, parseRef, remoteModelInfo, unsettledCapabilities } from "./ai/providers";
import { safeJsonParse } from "./utils";
import type { PromptProfile } from "./prompts";
import { logSwallow, newCorrelationId, swallowed } from "./logger";
import { readTokenUsage, type TokenUsage } from "./stats/tokenUsage";
import { uiFill } from "./i18n";
import { ratioFor } from "./agent/contextFit";

/** How long the GGUF engine is asked to keep a model resident. The engine itself has no such
 * setting; kept only so callers built around the idea need no changes. */
export const KEEP_ALIVE = "30m";

export const FALLBACK_CONTEXT_LENGTH = 8192;

export const CONTEXT_BUCKETS = [4096, 8192, 16384, 32768, 65536, 131072, 262144];

export interface ModelInfo {
  contextLength: number | null;
  capabilities: string[];
  parameterCount: number | null;
  quantization: string | null;
  /** What the weights call their design, such as "qwen3". Only for a model the built-in engine runs. */
  architecture?: string;
  /** A provider's model only; the built-in engine always gets the compact prompt. */
  promptProfile?: PromptProfile;
  /** A provider's model that is shown a whole 3D scene even in the full prompt. */
  sceneExample?: boolean;
  /** A provider's model that runs on someone else's servers, and is billed or counted there. */
  cloud?: boolean;
  /** Capabilities nobody has settled yet: tried as if the model had them, and never shown as missing. */
  unknown?: string[];
  /** The thinking levels the model takes, in its endpoint's own names, where they are known. */
  efforts?: string[] | null;
  /** The level the endpoint runs at when none is asked for. Shown, never sent. */
  defaultEffort?: string | null;
  /** With tools it answers without thinking on Auto, since its endpoint was seen to refuse the two together. */
  toolsStopAuto?: boolean;
  /** It was seen thinking without being asked to, so on Auto it thinks. */
  thinksUnasked?: boolean;
  /** When its server last refused tools and answered without them, in the last day. */
  toolsRefusedAt?: number;
  /** Its provider takes tools from it only with thinking off. */
  toolsStopThinking?: boolean;
  /** Capabilities the user turned on for a model detected without them; also listed in `capabilities`. */
  forced?: ForcedCapability[];
}

export interface GenerationMetrics {
  promptTokens: number;
  responseTokens: number;
  promptMs: number;
  responseMs: number;
  loadMs: number;
  totalMs: number;
  tokensPerSecond: number;
  timeToFirstTokenMs: number | null;
  contextWindow: number;
  model: string;
  gpuPercent: number | null;
  /** What the window held when the turn ended: the last pass's prompt and reply. */
  contextTokens?: number;
  breakdown?: ContextBreakdown;
  /** One entry per request the turn made, in order. Each is priced alone because a long prompt can move
   * a single request into a dearer tier; absent for an engine that reports no split (a local model). */
  passUsage?: TokenUsage[];
}

export interface LoadedModel {
  name: string;
  size: number;
  sizeVram: number;
  /** Null: the engine does not report how many layers it offloaded. */
  gpuPercent: number | null;
}

export interface InstalledModel {
  name: string;
  size: number;
  parameterSize: string;
  family: string;
  /** What the model can do, worked out from its chat template. Tools and completion for every model,
   * thinking for one whose template supports it. */
  capabilities: string[];
  contextLength?: number | null;
  /** The weight format. A record without it is GGUF. MLX models exist only on Apple silicon Macs. */
  format?: "gguf" | "mlx";
}

/** A model identifier with any leading "aux:" and "gguf:" stripped, matching the filename the engine was
 * given when it was started. */
function bareModelName(model: string): string {
  const name = isAux(model) ? model.slice(AUX_PREFIX.length) : model;
  return name.toLowerCase().startsWith("gguf:") ? name.slice(5) : name;
}

/** The file name the engine's own reports give this model. */
export const engineFileName = (model: string): string => servedFileName(bareModelName(model));

/** The engine reports the full path of the file it serves; the app names models by file name. */
function servedFileName(served: string): string {
  return served.split(/[\\/]/).pop() || served;
}

/** The quantization a GGUF file name carries, such as Q4_K_M or BF16. */
export function quantizationOf(name: string): string {
  const match = name.match(/(?:^|[-_.:])(I?Q\d(?:_[A-Z0-9]+)*|BF16|F16|F32)(?=$|[-.])/i);
  return match ? match[1].toUpperCase() : "";
}

/** A model's name as shown to people: a split model's part counter says nothing to whoever picks it,
 * nor a provider's `@instance/` prefix, which the pill's icon and title name instead. */
export function displayModelName(model: string): string {
  const ref = parseRef(model);
  if (ref.kind === "remote") return ref.modelId || model;
  return model
    .replace(/-\d{5}-of-\d{5}(?=\.gguf$)/i, "")
    .replace(/\.gguf$/i, "")
    .replace(/[-_.](?:I?Q\d(?:_[A-Z0-9]+)*|BF16|F16|F32)$/i, "");
}

/** Formats a model's context ceiling into a compact label, such as "128k" or "8k". */
export function formatContextCeiling(tokens: number): string {
  if (tokens >= 1024 && tokens % 1024 === 0) {
    const k = tokens / 1024;
    if (k >= 1024 && k % 1024 === 0) return `${k / 1024}M`;
    return `${k}k`;
  }
  if (tokens >= 1_000_000) return `${(tokens / 1_000_000).toFixed(1).replace(/\.0$/, "")}M`;
  if (tokens >= 1000) return `${Math.round(tokens / 1000)}k`;
  return String(tokens);
}

/** Labels for installed models, numbering duplicates with the same clean name and parameters
 * so different quants or ceilings remain distinct. */
export function installedModelDisplayNames(models: InstalledModel[]): Map<string, string> {
  const counts = new Map<string, number>();
  const names = new Map<string, string>();
  for (const model of models) {
    const base = displayModelName(model.name);
    const key = `${base.toLowerCase()}::${(model.parameterSize || "").toLowerCase()}`;
    const seen = counts.get(key) || 0;
    counts.set(key, seen + 1);
    names.set(model.name, seen === 0 ? base : `${base} (${seen})`);
  }
  return names;
}

/** The short name people recognise: no extension, quantisation tag or split counter, dashes as spaces. */
export function modelLabel(model: string): string {
  const name = displayModelName(model);
  const ref = parseRef(model);
  if (ref.kind === "remote") return name;
  const short = name.replace(/[-_]+/g, " ").trim();
  return short || name;
}

const modelInfoCache = new Map<string, Promise<ModelInfo | null>>();

async function fetchModelInfo(model: string): Promise<ModelInfo | null> {
  if (typeof window === "undefined") return null;

  try {
    const models = await window.draggy?.gguf?.listModels();
    if (!Array.isArray(models)) return null;

    const target = bareModelName(model);
    const entry = models.find((m) => m.filename === target || m.filename === model);
    if (!entry) return null;

    return {
      contextLength: entry.contextLength,
      capabilities: entry.capabilities ?? ["tools", "completion"],
      parameterCount: null,
      quantization: entry.fileType !== null && entry.fileType !== undefined ? String(entry.fileType) : null,
      ...(entry.architecture ? { architecture: entry.architecture } : {}),
    };
  } catch (error) {
    logSwallow("app", error, "describing a model failed: it shows without its details");
    return null;
  }
}

/** A model's capabilities from the last probe, kept in the database, so a slow start at launch
 * does not drop a capable model into text mode. */
const CAPABILITY_KEY = "modelCapabilities";

let rememberedCapabilities: Record<string, string[]> | null = null;

async function capabilityRecord(): Promise<Record<string, string[]>> {
  if (rememberedCapabilities) return rememberedCapabilities;

  // The voice worker and the tests run this module without a window at all.
  if (typeof window === "undefined") return (rememberedCapabilities = {});

  // A stub bridge in a test has a `db` with nothing in it, so the function
  // itself is what has to be checked, not just the object holding it.
  const get = window.draggy?.db?.get;

  const stored =
    typeof get === "function"
      ? await get(CAPABILITY_KEY).catch(swallowed("app", "the capability cache is optional"))
      : undefined;

  rememberedCapabilities =
    (stored?.value ? safeJsonParse<Record<string, string[]>>(stored.value) : null) ??
    {};

  return rememberedCapabilities;
}

/** What a user can turn on for a model that was detected without it. */
export type ForcedCapability = "tools" | "thinking";

/** Kept apart from the detected record, so turning one off brings back what was detected. */
const FORCED_KEY = "forcedCapabilities";

type ForcedRecord = Record<string, ForcedCapability[]>;

/** The saved choices, or null until a read of them worked. */
let forcedRecord: ForcedRecord | null = null;
let forcedReading: Promise<ForcedRecord | null> | null = null;

/** Choices made while the saved ones could not be read. They apply at once and are saved after a read that works. */
const forcedWaiting: { model: string; capability: ForcedCapability; on: boolean }[] = [];

function withWaiting(record: ForcedRecord): ForcedRecord {
  for (const { model, capability, on } of forcedWaiting) {
    const others = (record[model] ?? []).filter((entry) => entry !== capability);
    const next = on ? [...others, capability] : others;
    if (next.length > 0) record[model] = next;
    else delete record[model];
  }
  return record;
}

/** The saved choices. Null when they could not be read, so nothing is saved over them. */
async function readForced(): Promise<ForcedRecord | null> {
  const get = typeof window === "undefined" ? undefined : window.draggy?.db?.get;
  if (typeof get !== "function") return {};
  try {
    const stored = await get(FORCED_KEY);
    if (stored?.success === false) throw new Error(stored.error);
    return (stored?.value ? safeJsonParse<ForcedRecord>(stored.value) : null) ?? {};
  } catch (failure) {
    logSwallow("app", failure, "read again the next time a model is looked at");
    return null;
  }
}

async function forcedCapabilities(): Promise<ForcedRecord> {
  if (!forcedRecord) {
    forcedReading ??= readForced().finally(() => (forcedReading = null));
    const read = await forcedReading;
    forcedRecord ??= read;
  }
  if (!forcedRecord) return withWaiting({});
  if (forcedWaiting.length > 0) {
    withWaiting(forcedRecord);
    forcedWaiting.length = 0;
    const set = typeof window === "undefined" ? undefined : window.draggy?.db?.set;
    if (typeof set === "function") {
      await set(FORCED_KEY, JSON.stringify(forcedRecord)).catch(swallowed("app", "the choice lasts until the app closes"));
    }
  }
  return forcedRecord;
}

/** Turns a capability on or off for one model, whatever was detected, and tells every open screen. */
export async function forceCapability(model: string, capability: ForcedCapability, on: boolean) {
  forcedWaiting.push({ model, capability, on });
  const saved = forcedCapabilities();
  for (const listener of modelInfoListeners) listener();
  await saved;
}

/** What was turned on by hand for a model that was detected without it. */
export async function missingForced(model: string, detected: string[]): Promise<ForcedCapability[]> {
  return ((await forcedCapabilities())[model] ?? []).filter((entry) => !detected.includes(entry));
}

async function rememberCapabilities(model: string, capabilities: string[]) {
  const record = await capabilityRecord();

  const known = record[model];
  if (known && known.join() === capabilities.join()) return;

  record[model] = capabilities;
  if (typeof window === "undefined") return;

  const set = window.draggy?.db?.set;
  if (typeof set !== "function") return;

  await set(CAPABILITY_KEY, JSON.stringify(record)).catch(swallowed("app", "the capability cache is optional"));
}

export async function recalledCapabilities(model: string): Promise<string[]> {
  const detected = (await capabilityRecord())[model] ?? [];
  return [...detected, ...(await missingForced(model, detected))];
}

/** What a model can do: what was detected, plus what the user turned on anyway. */
export async function getModelInfo(model: string): Promise<ModelInfo | null> {
  const info = await detectedModelInfo(model);
  if (!info) return info;
  const forced = await missingForced(model, info.capabilities);
  return forced.length > 0 ? { ...info, capabilities: [...info.capabilities, ...forced], forced } : info;
}

function detectedModelInfo(model: string): Promise<ModelInfo | null> {
  const cached = modelInfoCache.get(model);
  if (cached) return cached;
  // A provider's model is described by its provider's listing, which main keeps for a day.
  if (isRemote(model)) {
    const remote = remoteModelInfo(model).then((found) => {
      if (!found) modelInfoCache.delete(model);
      return found
        ? {
            contextLength: found.contextLength,
            capabilities: found.capabilities,
            unknown: unsettledCapabilities(found),
            efforts: found.efforts ?? null,
            defaultEffort: found.defaultEffort ?? null,
            toolsStopAuto: found.toolsStopAuto,
            thinksUnasked: found.thinksUnasked,
            toolsRefusedAt: found.toolsRefusedAt,
            toolsStopThinking: found.toolsStopThinking,
            parameterCount: null,
            quantization: null,
            promptProfile: found.promptProfile,
            sceneExample: found.sceneExample,
            cloud: found.cloud,
          }
        : null;
    });
    modelInfoCache.set(model, remote);
    return remote;
  }

  const pending = fetchModelInfo(model).then(async (value) => {
    if (value === null) {
      modelInfoCache.delete(model);
      return value;
    }

    await rememberCapabilities(model, value.capabilities);
    return value;
  }).catch((error: unknown) => {
    // A failed look is asked again next time rather than served from the cache.
    modelInfoCache.delete(model);
    throw error;
  });

  modelInfoCache.set(model, pending);
  return pending;
}

export function forgetModelInfo(model: string) {
  modelInfoCache.delete(model);
}

const modelInfoListeners = new Set<() => void>();

/** Runs when what a model can do has changed under a screen that already asked. Returns the way to stop. */
export function onModelInfoChange(listener: () => void): () => void {
  modelInfoListeners.add(listener);
  return () => modelInfoListeners.delete(listener);
}

/** A provider was set up, changed or removed: what its models can do is asked again, by every screen. */
export function forgetRemoteModelInfo() {
  for (const model of [...modelInfoCache.keys()]) if (isRemote(model)) modelInfoCache.delete(model);
  for (const listener of modelInfoListeners) listener();
}

/** Models whose engine refused a tool grammar since it last started. */
const grammarRefusals = new Set<string>();

export function noteGrammarRefused(model: string) {
  grammarRefusals.add(model);
}

export function grammarRefused(model: string): boolean {
  return grammarRefusals.has(model);
}

/** Whether an image projector's refusal at start-up should take vision off this model. The listing
 * cannot know: only the engine can say whether it reads the projector beside a model. */
export function noteEngineStart(
  model: string,
  started?: { success?: boolean; alreadyRunning?: boolean; projectorRefused?: boolean; contextSize?: number } | null,
) {
  // A fresh start or reload may run another engine build, so the grammar is asked about again.
  if (started?.success && !started.alreadyRunning) grammarRefusals.delete(model);
  // The engine may load a bigger window than asked when the card has room. Asking for that one from
  // now on keeps every later start a reuse, and the meter honest.
  if (started?.contextSize && started.contextSize > (loadedContextSizes.get(model) ?? 0)) {
    loadedContextSizes.set(model, started.contextSize);
  }
  // A window that started is one memory allows.
  const ceiling = memoryCeilings.get(model);
  if (ceiling && started?.contextSize && started.contextSize > ceiling) memoryCeilings.set(model, started.contextSize);
  if (!started?.projectorRefused) return;
  forgetModelInfo(model);
  for (const listener of modelInfoListeners) listener();
}

export function hasCapability(
  info: ModelInfo | null,
  capability: string,
): boolean {
  return info?.capabilities.includes(capability) ?? false;
}

/** Whether a model has a capability: yes, no, or null while nobody knows. Only a no may take something away. */
export function knownCapability(info: ModelInfo | null, capability: string): boolean | null {
  if (hasCapability(info, capability)) return true;
  return info === null || info.unknown?.includes(capability) ? null : false;
}

export function needsTextModeTools(info: ModelInfo | null): boolean {
  return knownCapability(info, "tools") === false;
}

/** How far a model's window can grow: its own maximum, or the fallback a turn is held to without one.
 * Never less than what is already loaded. */
export function windowCeiling(maxContext: number | null, loaded = 0): number {
  return Math.max(loaded, maxContext ?? FALLBACK_CONTEXT_LENGTH);
}

/** The window folding is measured against: null when a provider does not say. A fixed size is for the local
 * engine only, so it never reaches a provider's model. */
export function foldWindow(
  model: string,
  maxContext: number | null,
  fixedContext: number | "max" | null | undefined,
  loaded = 0,
): number | null {
  if (isRemote(model)) return maxContext;
  if (fixedContext === "max") return maxContext ?? FALLBACK_CONTEXT_LENGTH;
  if (typeof fixedContext === "number") return fixedContext;
  const maxLocal = CONTEXT_BUCKETS[CONTEXT_BUCKETS.length - 1];
  return Math.min(maxLocal, memoryCeilingFor(model) ?? maxLocal, windowCeiling(maxContext, loaded));
}

/** Tokens a window keeps free above the prompt for the reply. */
export const REPLY_HEADROOM_TOKENS = 2048;

/** The smallest window that holds `promptTokens` and a reply. */
export function pickContextSize(
  promptTokens: number,
  maxContext: number | null,
): number {
  const cap = windowCeiling(maxContext);
  const needed = Math.ceil(promptTokens) + REPLY_HEADROOM_TOKENS;

  for (const bucket of CONTEXT_BUCKETS) {
    if (bucket >= needed) return Math.min(bucket, cap);
  }
  return Math.min(cap, CONTEXT_BUCKETS[CONTEXT_BUCKETS.length - 1]);
}


/** The window each model is loaded at. Changing context size restarts the server,
 * so it is kept once per model and only resets when fixed settings change. */
const loadedContextSizes = new Map<string, number>();
/** The largest window a model could be started at on this computer, learned when a bigger one failed. */
const memoryCeilings = new Map<string, number>();
let activeFixedContext: number | "max" | null | undefined;

function syncFixedContext(fixedContext?: number | "max" | null): void {
  if (fixedContext !== activeFixedContext) {
    loadedContextSizes.clear();
    activeFixedContext = fixedContext;
  }
}

export function contextSizeFor(
  model: string,
  promptTokens: number,
  maxContext: number | null,
  fixedContext?: number | "max" | null,
): number {
  // A provider holds the whole window already: no buckets to grow through, and nothing to reload.
  if (isRemote(model)) return maxContext ?? FALLBACK_CONTEXT_LENGTH;
  // The auxiliary engine runs at one window.
  if (isAux(model)) return AUX_CONTEXT;
  syncFixedContext(fixedContext);
  if (fixedContext === "max") {
    const size = maxContext ?? FALLBACK_CONTEXT_LENGTH;
    loadedContextSizes.set(model, size);
    return size;
  }
  if (typeof fixedContext === "number") {
    loadedContextSizes.set(model, fixedContext);
    return fixedContext;
  }
  const size = underCeiling(model, Math.max(
    loadedContextSizes.get(model) ?? 0,
    pickContextSize(promptTokens, maxContext),
  ));
  loadedContextSizes.set(model, size);
  return size;
}

function underCeiling(model: string, size: number): number {
  const ceiling = memoryCeilings.get(model);
  return ceiling ? Math.min(size, ceiling) : size;
}

/** A bigger window would not start: the automatic window stays at `size` from now on. */
export function limitContextSize(model: string, size: number): void {
  memoryCeilings.set(model, size);
  loadedContextSizes.set(model, size);
}

/** The memory limit `limitContextSize` learned for a model, if any. */
export function memoryCeilingFor(model: string): number | null {
  return memoryCeilings.get(model) ?? null;
}

/** The next window above the one loaded, or null when the model cannot go higher. */
export function nextContextSize(model: string, maxContext: number | null, from = 0): number | null {
  if (isRemote(model) || isAux(model)) return null;
  const loaded = Math.max(from, loadedContextSizes.get(model) ?? 0);
  const cap = underCeiling(model, windowCeiling(maxContext));
  return CONTEXT_BUCKETS.find((bucket) => bucket > loaded && bucket <= cap) ?? null;
}

/** Raises the window the next turn loads at, so a cut reply can continue instead of being cut again. */
export function growContext(model: string, maxContext: number | null, from = 0): number | null {
  const next = nextContextSize(model, maxContext, from);
  if (next !== null) loadedContextSizes.set(model, next);
  return next;
}

/** The window a turn would ask for, without committing to it. For a look that must not grow the
 * tally, and with it force a reload later. */
export function peekContextSize(
  model: string,
  promptTokens: number,
  maxContext: number | null,
  fixedContext?: number | "max" | null,
): number {
  if (isAux(model)) return AUX_CONTEXT;
  if (isRemote(model) || fixedContext === "max") {
    return maxContext ?? FALLBACK_CONTEXT_LENGTH;
  }
  if (typeof fixedContext === "number") {
    return fixedContext;
  }
  return underCeiling(model, Math.max(loadedContextSizes.get(model) ?? 0, pickContextSize(promptTokens, maxContext)));
}

/** Requests generating right now, anywhere in the app. A measurement waits for none of them and
 * gives way to all of them, so it never slows a reply. */
let generating = 0;
const workListeners = new Set<() => void>();

/** `model` leaves a provider's turn out of the count: it never touches the engine, so it neither
 * waits for local work nor holds it up. */
export function beginLlamaWork(model?: string): () => void {
  if (model && isRemote(model)) return () => {};
  generating++;
  for (const listener of workListeners) listener();
  let ended = false;
  return () => {
    if (ended) return;
    ended = true;
    generating--;
    for (const listener of workListeners) listener();
  };
}

export const llamaIsBusy = () => generating > 0;

export function onLlamaWork(listener: () => void): () => void {
  workListeners.add(listener);
  return () => {
    workListeners.delete(listener);
  };
}

export function forgetContextSize(model: string) {
  loadedContextSizes.delete(model);
  memoryCeilings.delete(model);
}

type GgufListing = Awaited<ReturnType<NonNullable<NonNullable<Window["draggy"]>["gguf"]>["listModels"]>>;

/** The engine's listing in the shape the rest of the app reads; empty for anything but a list. */
export function describeInstalled(models: GgufListing | null | undefined): InstalledModel[] {
  if (!Array.isArray(models)) return [];
  return models.map((m) => ({
    name: m.filename,
    size: m.size,
    parameterSize: m.blockCount ? `${m.blockCount}L` : "",
    family: m.architecture || "gguf",
    capabilities: m.capabilities ?? ["tools", "completion"],
    contextLength: m.contextLength ?? null,
  }));
}

export async function listInstalledModels(): Promise<InstalledModel[]> {
  if (typeof window === "undefined") return [];

  try {
    return describeInstalled(await window.draggy?.gguf?.listModels());
  } catch (error) {
    logSwallow("app", error, "listing installed models failed: the list shows empty");
    return [];
  }
}

/** Split models with some of their files missing. They cannot run, so no other list has them. */
export async function listIncompleteModels(): Promise<InstalledModel[]> {
  try {
    return describeInstalled(await window.draggy?.gguf?.listIncompleteModels?.());
  } catch (error) {
    logSwallow("app", error, "listing incomplete models failed: none are shown");
    return [];
  }
}

/** The model the GGUF engine currently has loaded, if any. Only ever one at a time, so the list
 * is at most a single entry. */
export async function describeLoadedModels(): Promise<LoadedModel[]> {
  if (typeof window === "undefined") return [];

  try {
    const status = await window.draggy?.gguf?.status();
    if (!status?.running || !status.model) return [];
    return [{ name: servedFileName(status.model), size: 0, sizeVram: 0, gpuPercent: null }];
  } catch (error) {
    logSwallow("app", error, "reading the running model failed: none shown");
    return [];
  }
}

export async function gpuShareFor(model: string): Promise<number | null> {
  if (isRemote(model)) return null;
  const loaded = await describeLoadedModels();
  const target = bareModelName(model);
  const match = loaded.find((entry) => entry.name === target || entry.name === model);
  return match ? match.gpuPercent : null;
}

/** Stops the GGUF engine, which unloads whatever model it was holding. A provider's model is not in
 * it, and stopping the engine for one would take the local model away instead. */
export async function unloadModel(model: string): Promise<void> {
  if (typeof window === "undefined" || isRemote(model)) return;
  await window.draggy?.gguf?.stop();
}

/** Whether the model is already loaded at this window. Null when the engine could not say. `exact` is set for a
 * window the user fixed, which a bigger one does not serve. */
export async function isLoadedAt(
  model: string,
  contextSize: number,
  exact = false,
): Promise<boolean | null> {
  // Nothing loads locally for a provider's model, and the auxiliary engine starts itself on the request.
  if (isRemote(model) || isAux(model)) return true;
  if (typeof window === "undefined") return null;

  try {
    const status = await window.draggy?.gguf?.status();
    if (!status) return null;
    // Another chat's start may still be loading it.
    if (!status.running || !status.model || status.loading) return false;

    const target = bareModelName(model);
    const served = servedFileName(status.model);
    if (status.model !== target && status.model !== model && served !== target) return false;

    // The engine never runs below the smallest bucket, whatever window was fixed.
    if (exact && status.contextSize > Math.max(contextSize, CONTEXT_BUCKETS[0])) return false;
    // A bigger window serves a smaller request: the engine reuses it rather than reloading.
    return status.contextSize >= contextSize;
  } catch (error) {
    logSwallow("app", error, "checking the loaded model failed: treated as unknown");
    return null;
  }
}

const NS_PER_MS = 1e6;

export function readMetrics(
  chunk: Record<string, unknown>,
  model: string,
  contextWindow: number,
  timeToFirstTokenMs: number | null,
  durationFallbackMs?: number,
): GenerationMetrics | null {
  const responseTokens = Number(chunk.eval_count) || 0;
  const responseNs = Number(chunk.eval_duration) || 0;
  if (responseTokens === 0 && responseNs === 0) return null;

  const responseMs = responseNs > 0
    ? responseNs / NS_PER_MS
    : (durationFallbackMs !== undefined && durationFallbackMs > 0 ? durationFallbackMs : 0);

  const promptNs = Number(chunk.prompt_eval_duration) || 0;
  const promptMs = promptNs > 0
    ? promptNs / NS_PER_MS
    : (timeToFirstTokenMs !== null && timeToFirstTokenMs > 0 ? timeToFirstTokenMs : 0);

  const loadMs = (Number(chunk.load_duration) || 0) / NS_PER_MS;
  const totalNs = Number(chunk.total_duration) || 0;
  const totalMs = totalNs > 0 ? totalNs / NS_PER_MS : promptMs + responseMs + loadMs;
  const split = readTokenUsage((chunk.usage as { draggy_usage?: unknown } | undefined)?.draggy_usage);

  return {
    ...(split ? { passUsage: [split] } : {}),
    promptTokens: Number(chunk.prompt_eval_count) || 0,
    responseTokens,
    promptMs,
    responseMs,
    loadMs,
    totalMs: wallTotalMs(totalMs, timeToFirstTokenMs, responseMs),
    tokensPerSecond: tokenRate(responseTokens, responseMs),
    timeToFirstTokenMs,
    contextWindow,
    model,
    gpuPercent: null,
  };
}

/** Rate over at least two tokens and a millisecond: one token in ~0 ms printed 1,000,000 tok/s. */
export function tokenRate(tokens: number, ms: number): number {
  return tokens >= 2 && ms >= 1 ? (tokens / ms) * 1000 : 0;
}

/** TTFT is wall time (load and queue included) and the engine's total is not, so a slow load read as
 * a TTFT longer than the whole reply. The total is never shorter than TTFT plus generation. */
export function wallTotalMs(totalMs: number, timeToFirstTokenMs: number | null, responseMs: number): number {
  return timeToFirstTokenMs && timeToFirstTokenMs > 0 ? Math.max(totalMs, timeToFirstTokenMs + responseMs) : totalMs;
}

export function mergeMetrics(
  a: GenerationMetrics | null,
  b: GenerationMetrics | null,
): GenerationMetrics | null {
  if (!a) return b;
  if (!b) return a;

  const responseTokens = a.responseTokens + b.responseTokens;
  const responseMs = a.responseMs + b.responseMs;

  return {
    promptTokens: Math.max(a.promptTokens, b.promptTokens),
    responseTokens,
    promptMs: a.promptMs + b.promptMs,
    responseMs,
    loadMs: Math.max(a.loadMs, b.loadMs),
    totalMs: a.totalMs + b.totalMs,
    tokensPerSecond: tokenRate(responseTokens, responseMs),
    timeToFirstTokenMs: a.timeToFirstTokenMs ?? b.timeToFirstTokenMs,
    contextWindow: Math.max(a.contextWindow, b.contextWindow),
    model: a.model,
    gpuPercent: b.gpuPercent ?? a.gpuPercent,
    ...(a.passUsage || b.passUsage ? { passUsage: [...(a.passUsage ?? []), ...(b.passUsage ?? [])] } : {}),
  };
}

/** What the prompt and tool catalogue add to a turn: 5.4 to 8.5 KB, so this is the middle. Guessing
 * low costs one reload; guessing high spills to the CPU. */
const SYSTEM_PROMPT_CHARS = 6000;

/** Starts the engine on this model ahead of a turn, at the size that turn will ask for. Warming
 * without `charEstimate` did not merely waste time: it forced a reload. */
export async function warmModel(
  name: string,
  _keepAlive: string,
  charEstimate = 0,
  fixedContext?: number | "max" | null,
): Promise<void> {
  if (typeof window === "undefined" || isRemote(name) || isAux(name)) return;

  const info = await getModelInfo(name);
  // Before a start there is no engine to count with, so the model's last real count stands in.
  const numCtx = contextSizeFor(
    name,
    Math.ceil((charEstimate + SYSTEM_PROMPT_CHARS) / ratioFor(name)),
    info?.contextLength ?? null,
    fixedContext,
  );

  const started = await window.draggy?.gguf?.start({
    modelPath: bareModelName(name),
    contextSize: numCtx,
    exactContext: typeof fixedContext === "number",
  });
  noteEngineStart(name, started);
}

export async function deleteModel(name: string): Promise<void> {
  if (typeof window === "undefined") throw new Error(uiFill("modelRemoveFailed", { name }));

  const removed = await window.draggy?.gguf?.deleteModel(bareModelName(name));
  if (!removed) throw new Error(uiFill("modelRemoveFailed", { name }));

  forgetModelInfo(name);
  forgetContextSize(name);
}

/** What a download is doing, as the GGUF engine reports it. */
export type PullPhase = "preparing" | "downloading" | "done";

/** The translation key each phase is shown as, so every screen that downloads a model words it the
 * same way. */
export const PULL_PHASE_KEYS: Record<PullPhase, string> = {
  preparing: "preparingDownload",
  downloading: "downloadingModel",
  done: "verifyingDownload",
};

export interface PullProgress {
  phase: PullPhase;
  /** Bytes transferred so far. */
  completed: number;
  /** Bytes to transfer in total. */
  total: number;
  /** 0 to 100 for the download as a whole. */
  percent: number;
  /** Estimated seconds until the download finishes, or null while there is no speed to go on. */
  remainingSeconds?: number | null;
}

/** One file of a download; a model split into parts has several. */
interface DownloadPart {
  url: string;
  filename: string;
  size?: number;
}

/** Downloads a GGUF model from Hugging Face or direct URL and tracks progress until complete. A model
 * split into parts is fetched part by part and reported as one download. Its parts are held aside and
 * installed together, so after a failure the next try goes on from them and an installed copy still works.
 * Only an abort, which is the user's own Cancel, removes them. */
export async function pullModel(
  reference: string,
  onProgress: (progress: PullProgress) => void,
  signal?: AbortSignal,
): Promise<void> {
  if (typeof window === "undefined" || !window.draggy?.gguf) {
    throw new Error("Downloading a model requires the desktop app.");
  }
  if (signal?.aborted) throw new DOMException("Aborted", "AbortError");

  let parts: DownloadPart[] = [{ url: reference, filename: reference.split("/").pop() || "model.gguf" }];

  if (!reference.startsWith("http://") && !reference.startsWith("https://")) {
    const resolved = await window.draggy.resolveModelUrl?.(reference, { includeDraft: true });
    // A bare name is not a URL: sent on as one, the downloader refuses it with a message about policy.
    if (!resolved?.url) throw new Error(uiFill("hfModelNotFound", { reference }));
    parts = resolved.parts?.length ? resolved.parts : [{ url: resolved.url, filename: resolved.filename }];
  }
  if (signal?.aborted) throw new DOMException("Aborted", "AbortError");

  const combined = parts.length > 1;
  // What the server reports for a part beats the catalogue's figure; a part not reached yet counts
  // as the average of the others, so the total grows and shrinks a little instead of reading zero.
  const sizes = parts.map((part) => part.size ?? 0);
  let finishedParts = 0;
  let current = parts[0];
  let firstSample: { at: number; completed: number } | null = null;
  /** Whether bytes of the current part came in. A part finished in an earlier try is done at once. */
  let moving = false;

  const unsubscribe = window.draggy.gguf.onProgress((progress) => {
    // Downloads run side by side on one channel, and the engine setup reports here too.
    if (progress.label && progress.label !== current.filename) return;
    if (!combined) {
      onProgress({
        phase: progress.phase,
        completed: progress.completed,
        total: progress.total,
        percent: progress.percent,
        remainingSeconds: progress.remainingSeconds,
      });
      return;
    }

    if (progress.phase === "downloading") moving = true;
    if (progress.total > 0) sizes[finishedParts] = progress.total;
    const known = sizes.filter((size) => size > 0);
    const average = known.length ? known.reduce((sum, size) => sum + size, 0) / known.length : 0;
    const totalBytes = Math.round(sizes.reduce((sum, size) => sum + (size > 0 ? size : average), 0));
    const before = sizes.slice(0, finishedParts).reduce((sum, size) => sum + size, 0);
    const completed = before + progress.completed;

    // Speed counts only what this session moved: bytes a resumed download already had are not progress.
    const now = Date.now();
    if (!firstSample && moving && progress.completed > 0) firstSample = { at: now, completed };
    const elapsedSeconds = firstSample ? (now - firstSample.at) / 1000 : 0;
    const speed = firstSample && elapsedSeconds > 0.5 ? (completed - firstSample.completed) / elapsedSeconds : 0;

    onProgress({
      // Only the last part finishing finishes the model.
      phase: progress.phase === "done" && finishedParts < parts.length - 1 ? (moving ? "downloading" : "preparing") : progress.phase,
      completed,
      total: totalBytes,
      percent: totalBytes > 0 ? Number(Math.min(100, (completed / totalBytes) * 100).toFixed(1)) : 0,
      remainingSeconds: speed > 0 ? Math.max(0, Math.round((totalBytes - completed) / speed)) : null,
    });
  });

  try {
    for (const [index, part] of parts.entries()) {
      current = part;
      finishedParts = index;
      moving = false;
      const download = window.draggy.gguf.downloadModel({
        url: part.url,
        filename: part.filename,
        ...(combined ? { hold: true } : {}),
        cid: newCorrelationId(),
      });
      const result = signal
        ? await Promise.race([
            download,
            new Promise<never>((_, reject) => {
              signal.addEventListener("abort", () => reject(new DOMException("Aborted", "AbortError")), { once: true });
            }),
          ])
        : await download;

      if (result?.cancelled) throw new DOMException("Aborted", "AbortError");
      if (!result?.success) throw new Error(uiFill("modelPartDownloadFailed", { part: part.filename }));
    }
    if (signal?.aborted) throw new DOMException("Aborted", "AbortError");
    if (combined) await window.draggy.gguf.installModel(parts.map((part) => part.filename));
  } catch (error) {
    // Clears what was downloaded, also by an earlier try; an installed copy stays.
    if (signal?.aborted) {
      for (const part of parts) {
        window.draggy?.gguf?.cancelDownload?.(part.filename)?.catch(swallowed("app", "the main process already logged this call"));
      }
    }
    throw error;
  } finally {
    unsubscribe?.();
  }
}
