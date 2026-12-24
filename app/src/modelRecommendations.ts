export interface ModelRecommendation {
  /** A Hugging Face repository and quantisation, which is also what the downloader resolves. */
  model: string;
  label: string;
  params: string;
  /** The whole download, projector included, in gigabytes, checked against the repository. */
  sizeGB: number;
  /** The language weights held in memory. An n-gram table that llama.cpp leaves on disk is not in here. */
  weightsGB: number;
  /** The projector that reads images. It takes its place in memory, but no token reads it. */
  projectorGB: number;
  /** The share of the weights read for each token: all of a dense model, the active experts of an MoE. */
  activeShare: number;
  kind: "dense" | "moe";
  /** Needs a llama.cpp build upstream does not ship yet, so it is never picked. */
  pending: boolean;
}

/** Enough about the machine to pick a ladder, and nothing else. Kept as plain data so the choice
 * can be tested without a Mac or a card. */
export interface RuntimeTarget {
  platform?: string;
  arch?: string;
  ram?: number;
  cpuModel?: string;
  llamaVersion?: string | null;
}

/** The share of RAM a model may use. The rest stays with the system, other apps and Draggy itself. */
export const USABLE_RAM_FRACTION = 0.8;

/** The system needs about this much however little RAM there is, so small machines keep back more than a fifth. */
export const MIN_SYSTEM_RAM_GB = 3.5;

/** Below this the "card" is the slice an integrated GPU borrows, so the model is planned for RAM alone. */
export const SMALLEST_CARD_GB = 2;

/** Unified memory macOS lets the GPU wire, leaving the rest to the system. */
export const USABLE_UNIFIED_RAM_FRACTION = 0.75;

/** Macs up to 36 GB get a smaller share, as `apple_silicon_budget_gb` in the engine has it. */
export const USABLE_SMALL_UNIFIED_FRACTION = 0.67;
export const SMALL_UNIFIED_GB = 36;

/** Apple Silicon chip classes, widest memory bandwidth last. A base or Pro die and a Max or Ultra
 * one sold with the same unified memory do not run the same size model at a usable speed. */
export type ChipClass = "base" | "pro" | "max" | "ultra";

/** Reads "Apple M2 Pro" style strings from os.cpus(). Unknown and non-Apple CPUs default to
 * "base", the class that asks least of the memory it is given. */
export function chipClassOf(cpuModel: string | null | undefined): ChipClass {
  const match = /Apple\s+M\d+\s*(Pro|Max|Ultra)?/i.exec(cpuModel ?? "");
  const variant = match?.[1]?.toLowerCase();
  return variant === "pro" || variant === "max" || variant === "ultra" ? variant : "base";
}

/** Tokens a second a suggestion has to reach. People read about 238 words a minute (Brysbaert 2019), some
 * 5 tokens a second; half as much again leaves room for the thinking that comes before an answer. */
export const MIN_TOKENS_PER_SECOND = 8;

/** Gigabytes of weights read per second, from published llama.cpp runs. RAM: 13.5 tokens/s from a 2.5 GB
 * model on a dual-channel DDR5 laptop. */
export const RAM_GB_PER_SECOND = 34;

/** The slow end of tier_planner.rs's card range, just under the 215 measured on an RTX 4060 Laptop. */
export const CARD_GB_PER_SECOND = 200;

/** Cards of 20 GB or more have wider memory: two thirds of the planner's fast end, so slower ones still get there. */
export const BIG_CARD_GB = 20;
export const BIG_CARD_GB_PER_SECOND = 300;

/** The slowest chip of each class in llama.cpp's own Apple Silicon table (discussion 4167). */
export const UNIFIED_GB_PER_SECOND: Record<ChipClass, number> = { base: 54, pro: 117, max: 209, ultra: 286 };

const dense = (model: string, label: string, params: string, weightsGB: number, projectorGB: number): ModelRecommendation =>
  ({ model, label, params, sizeGB: weightsGB + projectorGB, weightsGB, projectorGB, activeShare: 1, kind: "dense", pending: false });
const moe = (model: string, label: string, params: string, sizeGB: number, weightsGB: number, projectorGB: number, activeShare: number, pending = false): ModelRecommendation =>
  ({ model, label, params, sizeGB, weightsGB, projectorGB, activeShare, kind: "moe", pending });

const QWEN4_ACTIVE = 3 / 35;
const NEMOCHONK_ACTIVE = 6.7 / 95.2;
const DEEPSEEK_ACTIVE = 16 / 552;

/** Ascending by quality, so the best rung that fits is the last one that does. The order follows the Artificial
 * Analysis Progress Index of December 2026, then how closely each quantisation tracks the full weights. */
export const ggufLadder: ModelRecommendation[] = [
  dense("LiquidAI/LFM3-1.7B-GGUF:Q4_K_M",                       "LFM3 1.7B",               "1.7B", 1.1, 0),
  dense("unsloth/Qwen3.5-4B-GGUF:Q4_K_M",                       "Qwen 3.5 4B",             "4B", 2.74, 0.67),
  dense("unsloth/Qwen3.5-9B-GGUF:UD-Q4_K_XL",                   "Qwen 3.5 9B",             "9B", 5.97, 0.92),
  moe("unsloth/Qwen4-35B-A3B-GGUF:UD-IQ1_S",                    "Qwen 4 35B IQ1",          "35B MoE", 22.17, 9.75, 0.9, QWEN4_ACTIVE),
  moe("unsloth/Qwen4-35B-A3B-GGUF:UD-IQ1_M",                    "Qwen 4 35B Q1",           "35B MoE", 23.25, 10.83, 0.9, QWEN4_ACTIVE),
  moe("unsloth/Qwen4-35B-A3B-GGUF:UD-IQ2_XS",                   "Qwen 4 35B Q2",           "35B MoE", 25.37, 12.95, 0.9, QWEN4_ACTIVE),
  moe("unsloth/Qwen4-35B-A3B-GGUF:UD-IQ3_XXS",                  "Qwen 4 35B Q3",           "35B MoE", 29.64, 17.21, 0.9, QWEN4_ACTIVE),
  moe("unsloth/Qwen4-35B-A3B-GGUF:UD-IQ4_XS",                   "Qwen 4 35B IQ4",          "35B MoE", 32.94, 20.52, 0.9, QWEN4_ACTIVE),
  moe("unsloth/Qwen4-35B-A3B-GGUF:UD-Q4_K_XL",                  "Qwen 4 35B",              "35B MoE", 37.14, 24.72, 0.9, QWEN4_ACTIVE),
  moe("unsloth/NemoChonk-Nano-95B-A7B-Preview-GGUF:UD-IQ3_XXS", "NemoChonk Nano 95B IQ3",  "95B MoE", 44.74, 41.4, 3.34, NEMOCHONK_ACTIVE),
  dense("unsloth/Muse-Glimmer-1.5-30B-GGUF:UD-Q3_K_XL",         "Muse Glimmer 1.5 30B Q3", "30B", 14.12, 3.85),
  dense("unsloth/Muse-Glimmer-1.5-30B-GGUF:UD-Q4_K_XL",         "Muse Glimmer 1.5 30B",    "30B", 15.69, 3.85),
  dense("unsloth/Muse-Glimmer-1.5-30B-GGUF:UD-Q5_K_XL",         "Muse Glimmer 1.5 30B Q5", "30B", 21.78, 3.85),
  moe("unsloth/NemoChonk-Nano-95B-A7B-Preview-GGUF:UD-Q3_K_XL", "NemoChonk Nano 95B Q3",   "95B MoE", 53.25, 49.91, 3.34, NEMOCHONK_ACTIVE),
  moe("unsloth/NemoChonk-Nano-95B-A7B-Preview-GGUF:UD-Q4_K_XL", "NemoChonk Nano 95B",      "95B MoE", 56.72, 53.38, 3.34, NEMOCHONK_ACTIVE),
  moe("unsloth/DeepSeek-V4.1-Flash-1214-GGUF:UD-Q2_K_XL",       "DeepSeek V4.1 Flash Q2",  "552B MoE", 335.76, 199.6, 0.97, DEEPSEEK_ACTIVE),
  moe("unsloth/DeepSeek-V4.1-Flash-1214-GGUF:UD-Q4_K_XL",       "DeepSeek V4.1 Flash",     "552B MoE", 507.82, 298, 0.97, DEEPSEEK_ACTIVE),
];

/** Kept as the name the rest of the app knows: there is only the one ladder now, since the GGUF
 * engine cannot load anything else. */
export const modelRecommendations = ggufLadder;
export const mlxLadder: ModelRecommendation[] = ggufLadder;

export function supportsMlx(_target?: RuntimeTarget): boolean {
  return false;
}

export function ladderFor(_target?: RuntimeTarget): ModelRecommendation[] {
  return ggufLadder;
}

/** Model files are counted in billions of bytes, memory in units of 1024 cubed. */
const GB_PER_MEMORY_GB = 1024 ** 3 / 1e9;

/** Where a model can go: the card or a Mac's GPU share first, then RAM, each with the speed it is read at. */
interface MemoryPools {
  cardGB: number;
  cardSpeed: number;
  ramGB: number;
}

/** The card without what the engine keeps free on it: `fit_target_mib` holds back more on Windows, whose
 * desktop shares the card. An unknown system counts as Windows. */
function usableCardGB(card: number, platform: string | undefined): number {
  if (card < SMALLEST_CARD_GB) return 0;
  if (platform === "linux" || platform === "darwin") return card - Math.max(1, card * 0.1);
  return card - Math.max(2, Math.min(card * 0.25, card * 0.15 + 0.8));
}

function memoryPools(vram: number, target: RuntimeTarget): MemoryPools {
  const card = Number.isFinite(vram) && vram > 0 ? vram : 0;
  const ram = target.ram && target.ram > 0 ? target.ram : 0;
  if (target.platform === "darwin" && target.arch === "arm64") {
    // One pool, counted once. The real memory wins over the `vram` copy `getSystemSpecs` reports.
    const unified = ram || card;
    const share = unified > SMALL_UNIFIED_GB ? USABLE_UNIFIED_RAM_FRACTION : USABLE_SMALL_UNIFIED_FRACTION;
    return { cardGB: unified * share, cardSpeed: UNIFIED_GB_PER_SECOND[chipClassOf(target.cpuModel)], ramGB: 0 };
  }
  return {
    cardGB: usableCardGB(card, target.platform),
    cardSpeed: card < BIG_CARD_GB ? CARD_GB_PER_SECOND : BIG_CARD_GB_PER_SECOND,
    ramGB: Math.max(0, Math.min(ram * USABLE_RAM_FRACTION, ram - MIN_SYSTEM_RAM_GB)),
  };
}

/** Context and compute buffers at the window Draggy opens a model with. They grow with the model, then level off. */
function contextGB(rung: ModelRecommendation): number {
  return Math.min(1.5, 0.5 + (rung.weightsGB / GB_PER_MEMORY_GB) * 0.1);
}

/** All the memory a rung needs, card and RAM together. */
export function memoryNeededGB(rung: ModelRecommendation): number {
  return (rung.weightsGB + rung.projectorGB) / GB_PER_MEMORY_GB + contextGB(rung);
}

/** How much of the weights the card holds beside the context and the projector. The rest is read from RAM. */
export function weightsOnCardGB(rung: ModelRecommendation, vram: number, target: RuntimeTarget = {}): number {
  const room = (memoryPools(vram, target).cardGB - contextGB(rung)) * GB_PER_MEMORY_GB - rung.projectorGB;
  return Math.min(rung.weightsGB, Math.max(0, room));
}

/** Memory bandwidth is what limits an answer: each token reads the active weights once, wherever they are. */
export function estimateTokensPerSecond(rung: ModelRecommendation, vram: number, target: RuntimeTarget = {}): number {
  const onCard = weightsOnCardGB(rung, vram, target);
  const { cardSpeed } = memoryPools(vram, target);
  return 1 / (rung.activeShare * (onCard / cardSpeed + (rung.weightsGB - onCard) / RAM_GB_PER_SECOND));
}

/** A rung has to fit card and RAM together, and answer at a usable speed from where its weights end up. */
export function rungFits(rung: ModelRecommendation, vram: number, target: RuntimeTarget = {}): boolean {
  const { cardGB, ramGB } = memoryPools(vram, target);
  return memoryNeededGB(rung) <= cardGB + ramGB && estimateTokensPerSecond(rung, vram, target) >= MIN_TOKENS_PER_SECOND;
}

function recommendedRung(vram: number, target: RuntimeTarget): ModelRecommendation {
  return ggufLadder.findLast((rung) => !rung.pending && rungFits(rung, vram, target)) ?? ggufLadder[0];
}

export function getRecommendedModel(vram: number, target: RuntimeTarget = {}): string {
  return recommendedRung(vram, target).model;
}

export interface RecommendedDownload {
  model: string;
  label: string;
  /** What the downloader resolves into files, split ones included. */
  reference: string;
  /** Roughly what it takes on disk, in bytes, for checking free space before asking anywhere. */
  size: number;
}

/** The rung the machine can carry, as something the downloader understands. */
export function getRecommendedDownload(
  vram: number,
  target: RuntimeTarget = {},
): RecommendedDownload {
  const rung = recommendedRung(vram, target);
  return {
    model: rung.model,
    label: rung.label,
    reference: rung.model,
    size: Math.round(rung.sizeGB * 1e9),
  };
}
