/** The model that turns a file into vectors. Every rung reads English, French, Spanish
 * and Russian. `embed_server.rs` lists the same models, and the words EmbeddingGemma 2 expects before a text. */

export interface EmbedTier {
  /** Least VRAM, in gigabytes, that this rung is meant for. */
  vram: number;
  /** The family name a file on disk starts with, so any build of it counts as installed. */
  model: string;
  /** What the downloader resolves: a Hugging Face repository and the quantisation to fetch. */
  reference: string;
  label: string;
  params: string;
  /** What the first run has to download, in gigabytes. */
  downloadGB: number;
}

export const EMBED_TIERS: readonly EmbedTier[] = [
  // Machines with no usable graphics memory embed on the processor, where the smallest one is the quickest.
  { vram: 0, model: "bekko-embedding-v1-a8m", reference: "hotchpotch/bekko-embedding-v1-a8m-GGUF:Q8_0", label: "Bekko Embedding A8M", params: "106M", downloadGB: 0.119 },
  // Better at code, and still quick on a small card.
  { vram: 2, model: "bekko-embedding-v1-a25m", reference: "hotchpotch/bekko-embedding-v1-a25m-GGUF:Q8_0", label: "Bekko Embedding A25M", params: "123M", downloadGB: 0.137 },
  { vram: 6, model: "embeddinggemma-2", reference: "ggml-org/embeddinggemma-2-GGUF:Q8_0", label: "EmbeddingGemma 2", params: "271M", downloadGB: 0.31 },
];

export function tierForEmbed(vram: number): EmbedTier {
  const affordable = EMBED_TIERS.filter(
    (tier) => Number.isFinite(vram) && vram >= tier.vram,
  );
  return affordable[affordable.length - 1] ?? EMBED_TIERS[0];
}

export function tierOfEmbed(model: string): EmbedTier | null {
  return EMBED_TIERS.find((tier) => tier.model === model || tier.reference === model) ?? null;
}

/** Whether a download is an embedding model. The Library tab shares its download state with the
 * Models tab, so it needs this to ignore chat models. */
export function isEmbedModel(modelName: string, override?: string): boolean {
  if (override && modelName.trim().toLowerCase() === override.trim().toLowerCase()) return true;
  if (tierOfEmbed(modelName) !== null) return true;
  return /(?:embed|bge-|minilm|gte-)/i.test(modelName);
}

/** Whether something on disk counts as the model wanted. A re-quantised build is the same model
 * here, and treating it as a miss re-downloads the weights. */
export function installedMatch(wanted: string, installed: readonly string[]): string | null {
  const target = wanted.trim().toLowerCase();
  if (!target) return null;

  const stem = (name: string) => name.trim().toLowerCase().replace(/\.gguf$/, "");
  const exact = installed.find((name) => name.trim().toLowerCase() === target || stem(name) === target);
  if (exact) return exact;

  return installed.find((name) => stem(name).startsWith(target)) ?? null;
}

export interface EmbedPlan {
  /** The model indexing will run with, once it is on the machine. */
  model: string;
  /** Set when this rung was picked from the hardware rather than by the user. */
  tier: EmbedTier | null;
  source: "chosen" | "sized";
  /** The download that has to happen before indexing can start, if any. */
  download: EmbedTier | null;
}

export interface EmbedPlanInput {
  /** The model the user pinned in the interface. Empty means automatic. */
  override?: string;
  installed: readonly string[];
  vram: number;
}

/** What indexing runs with, and what it must fetch. A pinned model that is gone reverts to
 * automatic: removing it was not a request to download it again. */
export function planEmbedModel(input: EmbedPlanInput): EmbedPlan {
  const pinned = input.override?.trim() ?? "";
  const owned = pinned ? installedMatch(pinned, input.installed) : null;

  if (owned) {
    return { model: owned, tier: tierOfEmbed(pinned), source: "chosen", download: null };
  }

  const tier = tierForEmbed(input.vram);
  const ready = installedMatch(tier.model, input.installed);

  return {
    model: ready ?? tier.model,
    tier,
    source: "sized",
    download: ready ? null : tier,
  };
}
