import { displayModelName, quantizationOf } from "../llama";
import type { LibraryModel } from "../types";

/** Words a publisher puts in a model's name once its refusals are taken out. */
const UNRESTRICTED = ["heretic", "abliterated", "uncensored", "unrestricted", "unfiltered"];
/** What may follow the base name in a variant's name without making it another model. */
const TRAILING = new Set([...UNRESTRICTED, "gguf", "i1", "imatrix", "mlx"]);
const FALLBACK_QUANT = "Q4_K_M";

/** Lowercase dash-separated words of a model or repository name, without its folder, file extension
 * and quantization. */
function words(name: string): string[] {
    const leaf = name.split(/[\\/]/).pop() ?? name;
    return displayModelName(leaf)
        .toLowerCase()
        .split(/[-_\s]+/)
        .filter(Boolean);
}

/** The model's name says its refusals were taken out. */
export function isUnrestricted(model: string): boolean {
    return words(model).some((word) => UNRESTRICTED.includes(word));
}

/** The base name a variant is looked for by, or null when it is too short to tell models apart. */
export function baseName(model: string): string | null {
    const base = words(model).filter((word) => !TRAILING.has(word));
    return base.length >= 2 ? base.join("-") : null;
}

/** How far `candidate` is from an unrestricted build of `model`: the number of words in front of the
 * base name, such as a publisher's prefix. Null when it is not one. */
export function variantDistance(model: string, candidate: string): number | null {
    const base = baseName(model)?.split("-");
    if (!base) return null;
    const names = words(candidate);
    if (!names.some((word) => UNRESTRICTED.includes(word))) return null;
    for (let start = 0; start + base.length <= names.length; start++) {
        if (!base.every((word, index) => names[start + index] === word)) continue;
        // Any other word after the base, such as "thinking" or "vl", makes it a different model.
        const rest = names.slice(start + base.length);
        if (rest.every((word) => TRAILING.has(word) || /^v\d+(?:\.\d+)?$/.test(word))) return start;
    }
    return null;
}

/** An installed unrestricted build of `model`, the same quantization first. */
export function installedVariant(model: string, installed: readonly string[]): string | null {
    const quant = quantizationOf(model);
    const matches = installed.filter((name) => name !== model && variantDistance(model, name) !== null);
    return matches.find((name) => quant && quantizationOf(name) === quant) ?? matches[0] ?? null;
}

/** What Hugging Face is searched for. */
export function variantQueries(model: string): string[] {
    const name = displayModelName(model.split(/[\\/]/).pop() ?? model);
    return baseName(model) ? [`${name} heretic`, `${name} abliterated`] : [];
}

export interface VariantPick {
    repo: string;
    quant: string;
    /** What the download is asked for: `repo:quant`. */
    reference: string;
}

/** The repository to download: the nearest name, then the most downloaded, in the model's own
 * quantization when the repository has it. */
export function pickVariant(model: string, results: readonly LibraryModel[]): VariantPick | null {
    let best: { model: LibraryModel; distance: number } | null = null;
    for (const result of results) {
        if (!result.repo) continue;
        const distance = variantDistance(model, result.repo);
        if (distance === null) continue;
        if (!best || distance < best.distance) best = { model: result, distance };
    }
    if (!best?.model.repo) return null;
    const sizes = best.model.sizes;
    const find = (quant: string) => (quant ? sizes.find((size) => size.toUpperCase() === quant) : undefined);
    const quant = find(quantizationOf(model)) ?? find(FALLBACK_QUANT) ?? sizes[0] ?? FALLBACK_QUANT;
    return { repo: best.model.repo, quant, reference: `${best.model.repo}:${quant}` };
}
