import type { SystemSpecs } from "../types";
import { getRecommendedModel, ggufLadder, rungFits, type ModelRecommendation, type RuntimeTarget } from "../modelRecommendations";
import { selectableModels } from "../modelKinds";
import { describeInstalled, pullModel } from "../llama";
import { engineInstallKey } from "../ai/engineErrors";
import { isRemote } from "../ai/providers";
import { describeFit, describeMemoryLoad, type ModelFit } from "../vram";
import { logSwallow } from "../logger";

/** The start of a new install, shared by the splash, the setup's Skip and its Ready screen. Each
 * step takes the bridge, so it runs the same wherever it is called from. */

type Api = NonNullable<Window["draggy"]>;

export type BootBridge = Partial<
  Pick<Api, "getSystemSpecs" | "checkInternet" | "checkDiskSpace" | "resolveModelUrl">
> & { gguf?: Api["gguf"] };

export interface BootProgress {
  percent: number;
  completed: number;
  total: number;
  label: string;
  /** Seconds left when the downloader can tell; the engine's own setup never can. */
  remainingSeconds?: number | null;
}

/** Null clears the bar, as the splash does once the engine is in place. */
export type ProgressFn = (progress: BootProgress | null) => void;

/** Receives translation keys, so each screen words them in its own language. */
export type StatusFn = (key: string) => void;

/** A failure worth a sentence: a translation key, what it was about, and whether it is the disk. */
export class BootError extends Error {
  readonly key: string;
  readonly detail?: string;
  readonly disk: boolean;

  constructor(key: string, detail?: string, disk = false) {
    super(detail ? `${key}: ${detail}` : key);
    this.name = "BootError";
    this.key = key;
    this.detail = detail;
    this.disk = disk;
  }
}

/** What the splash prints for a failure: the key's sentence, the detail after it, or the error's own words. */
export function bootErrorText(error: unknown, t: (key: string) => string): string {
  if (error instanceof BootError) return error.detail !== undefined ? `${t(error.key)}: ${error.detail}` : t(error.key);
  return error instanceof Error ? error.message : t("initializationFailed");
}

export interface EngineResult {
  ready: boolean;
  /** True when it had to be set up during this call. */
  installed: boolean;
  /** Why it could not be set up, as the installer names it. */
  cause?: string;
}

export async function ensureEngine(
  api: BootBridge,
  onProgress: ProgressFn,
  onStatus?: StatusFn,
): Promise<EngineResult> {
  let status = await api.gguf?.status();
  if (status?.hasBinary && status?.ready) return { ready: true, installed: false };

  onStatus?.("installingService");
  onProgress({ percent: 0, completed: 0, total: 100, label: "AI Engine" });
  const setup = await api.gguf?.setupEngine?.();

  status = await api.gguf?.status();
  if (!status?.hasBinary || !status?.ready) return { ready: false, installed: false, cause: setup?.cause };
  onProgress(null);
  return { ready: true, installed: true };
}

/** The saved model if it is on disk, else the first one that can chat. An embedding model cannot answer anything. */
export async function adoptInstalled(api: BootBridge, preferred: string): Promise<string | null> {
  const listing = await Promise.resolve()
    .then(() => api.gguf?.listModels())
    .catch((error: unknown) => {
      logSwallow("boot", error, "model list unreadable: no model adopted");
      return [];
    });
  const installed = describeInstalled(listing);
  const chat = selectableModels(installed);
  if (preferred && chat.some((entry) => entry.name === preferred)) return preferred;
  return chat[0]?.name ?? null;
}

/** Free space as the splash has always read it: small numbers are gigabytes, and zero means unknown. */
export function normalizeFreeBytes(freeSpace: unknown): number {
  if (typeof freeSpace !== "number" || freeSpace <= 0) return 0;
  return freeSpace < 100_000 ? freeSpace * 1024 ** 3 : freeSpace;
}

/** Room for the download and what it unpacks next to it. Unknown free space never refuses. */
export function fitsOnDisk(freeBytes: number, sizeBytes: number): boolean {
  return freeBytes === 0 || freeBytes >= sizeBytes * 1.5;
}

export interface DownloadOption {
  reference: string;
  label: string;
  params: string;
  sizeBytes: number;
  fit: ModelFit;
  fitsOnDisk: boolean;
}

export interface FirstDownloadPlan {
  specs: SystemSpecs | null;
  recommended: DownloadOption;
  lighter?: DownloadOption;
  freeBytes: number;
}

function optionFor(rung: ModelRecommendation, specs: SystemSpecs | null, freeBytes: number): DownloadOption {
  const sizeBytes = Math.round(rung.sizeGB * 1e9);
  // What the model takes in memory, which is less than the download when part of the file stays on disk.
  const modelBytes = (rung.weightsGB + rung.projectorGB) * 1e9;
  const input = { modelBytes, vramGB: specs?.vram || 0, ramGB: specs?.ram, unifiedMemory: specs?.unifiedMemory };
  const fit = describeFit(input);
  return {
    reference: rung.model,
    label: rung.label,
    params: rung.params,
    sizeBytes,
    // An MoE runs from card and RAM together, so the card alone would call most of them red.
    fit: rung.kind === "moe" ? { ...fit, tone: describeMemoryLoad(input).tone } : fit,
    fitsOnDisk: fitsOnDisk(freeBytes, sizeBytes),
  };
}

/** A quick start weighs at most this share of the recommended download. */
const LIGHTER_SHARE = 0.5;

/** The best model for the machine, and the best one that also fits and downloads in half the time or less. */
export function planFromSpecs(specs: SystemSpecs | null, freeBytes: number): FirstDownloadPlan {
  const vram = specs?.vram || 0;
  const machine: RuntimeTarget = { platform: specs?.platform, arch: specs?.arch, ram: specs?.ram, cpuModel: specs?.cpu };
  const reference = getRecommendedModel(vram, machine);
  const best = ggufLadder.find((rung) => rung.model === reference) ?? ggufLadder[0];
  const small = ggufLadder.findLast(
    (rung) => !rung.pending && rung.sizeGB <= best.sizeGB * LIGHTER_SHARE && rungFits(rung, vram, machine),
  );

  return {
    specs,
    recommended: optionFor(best, specs, freeBytes),
    lighter: small ? optionFor(small, specs, freeBytes) : undefined,
    freeBytes,
  };
}

export async function planFirstDownload(api: BootBridge): Promise<FirstDownloadPlan> {
  const specs = (await api.getSystemSpecs?.()) ?? null;
  const freeBytes = normalizeFreeBytes(await api.checkDiskSpace?.());
  return planFromSpecs(specs, freeBytes);
}

type Resolved = NonNullable<Awaited<ReturnType<Api["resolveModelUrl"]>>>;

async function transfer(
  reference: string,
  resolved: Resolved,
  onProgress: ProgressFn,
  signal?: AbortSignal,
): Promise<string> {
  try {
    await pullModel(
      reference,
      (progress) =>
        onProgress({
          percent: progress.percent,
          completed: progress.completed,
          total: progress.total,
          label: resolved.filename,
          remainingSeconds: progress.remainingSeconds,
        }),
      signal,
    );
  } catch (err: unknown) {
    if (err instanceof DOMException && err.name === "AbortError") throw err;
    throw new BootError("downloadFailed", err instanceof Error ? err.message : "");
  }
  return resolved.filename;
}

/** Resolves to the file the model was saved as, which is what settings remember it by. */
export async function downloadModel(
  api: BootBridge,
  reference: string,
  onProgress: ProgressFn,
  signal?: AbortSignal,
): Promise<string> {
  const resolved = await api.resolveModelUrl?.(reference);
  if (!resolved?.url) throw new BootError("downloadFailed", reference);
  onProgress({ percent: 0, completed: 0, total: resolved.size ?? 0, label: resolved.filename });
  return transfer(reference, resolved, onProgress, signal);
}

const settle = () => new Promise((resolve) => setTimeout(resolve, 700));

/** Today's first launch in one call: engine, the installed model, else the recommended one downloaded. */
export async function autoSetup(
  api: BootBridge,
  preferred: string,
  onStatus: StatusFn,
  onProgress: ProgressFn,
): Promise<string> {
  onStatus("checkingService");
  // Installed even for a provider's model: the Library's embeddings still run on the local engine.
  const engine = await ensureEngine(api, onProgress, onStatus);
  if (!engine.ready) throw new BootError(engineInstallKey(engine.cause));

  // A provider's model is its provider's to check, so no local file is adopted or downloaded in its place.
  if (isRemote(preferred)) {
    onStatus("systemCheckComplete");
    await settle();
    return preferred;
  }

  onStatus("verifyingAssets");
  const installed = await adoptInstalled(api, preferred);
  if (installed) {
    onStatus("startingService");
    onStatus("systemCheckComplete");
    await settle();
    return installed;
  }

  onStatus("checkingHardware");
  const specs = await api.getSystemSpecs?.();

  onStatus("checkingInternet");
  if (!(await api.checkInternet?.())) throw new BootError("noInternetConnection");

  onStatus("checkingDisk");
  const freeBytes = normalizeFreeBytes(await api.checkDiskSpace?.());
  // Nobody is asked here, so a disk too full for the best model gets the lighter one instead of an error.
  const plan = planFromSpecs(specs ?? null, freeBytes);
  const target = [plan.recommended, plan.lighter].find((option) => option?.fitsOnDisk);
  if (!target) throw new BootError("notEnoughSpace", undefined, true);

  onStatus("preparingDownload");
  const resolved = await api.resolveModelUrl?.(target.reference);
  if (!resolved?.url) throw new BootError("downloadFailed", target.label);
  onProgress({ percent: 0, completed: 0, total: resolved.size ?? target.sizeBytes, label: resolved.filename });

  onStatus("downloadingModel");
  const filename = await transfer(target.reference, resolved, onProgress);

  onStatus("installingService");
  onStatus("systemCheckComplete");
  await settle();
  return filename;
}
