/** A batch draws every prompt with every style and seed, so the pictures can be told apart in a grid. */

export const BATCH_LIMIT = 16;

const lines = (text: string) => [...new Set(text.split("\n").map((line) => line.trim()).filter(Boolean))];

export interface BatchPlan {
  /** One row per prompt and style. */
  rows: { prompt: string; style: string }[];
  /** One column per seed, shared by every row so the rows compare fairly. */
  seeds: number[];
}

/** Null when there is no prompt or a seed is not a whole number. */
export function planBatch(prompts: string, styles: string, seeds: string, random = () => Math.floor(Math.random() * 2 ** 31)): BatchPlan | null {
  const words = seeds.split(/[\s,]+/).filter(Boolean);
  if (words.some((word) => !/^\d+$/.test(word) || !Number.isSafeInteger(Number(word)))) return null;
  const wanted = [...new Set(words.map(Number))];
  const styleList = lines(styles);
  const rows = lines(prompts).flatMap((prompt) => (styleList.length ? styleList : [""]).map((style) => ({ prompt, style })));
  if (!rows.length) return null;
  return { rows, seeds: wanted.length ? wanted : [random()] };
}

export const cellPrompt = (row: BatchPlan["rows"][number]) => (row.style ? `${row.prompt}, ${row.style}` : row.prompt);
