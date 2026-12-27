/** How tall each drawing was, so a row that is built again does not jump. */
const heights = new Map<string, number>();
const HEIGHTS_KEPT = 100;

export const heightOf = (page: string): number | undefined => heights.get(page);

export function rememberHeight(page: string, height: number): void {
  heights.delete(page);
  heights.set(page, height);
  if (heights.size > HEIGHTS_KEPT) heights.delete(heights.keys().next().value!);
}
