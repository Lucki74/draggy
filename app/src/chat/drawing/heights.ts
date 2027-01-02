/** The most a drawing may take, however much it asks for. */
const MAX_HEIGHT = 6000;

/** What a page that fills whatever height it is given gets. */
export const FILLING_PX = 320;

export const capHeight = (height: number): number => Math.min(height, MAX_HEIGHT);

interface Place {
  height: number;
  /** Shown in full, however tall it is. */
  isWhole: boolean;
  /** How tall its frame was when the page was first laid out. */
  window?: number;
}

/** How each drawing stood in the chat, so a row that is built again does not jump. */
const places = new Map<string, Place>();
const PLACES_KEPT = 100;

export const placeInChat = (page: string): Place => places.get(page) ?? { height: 0, isWhole: false };

export function rememberPlace(page: string, change: Partial<Place>): void {
  const place = { ...placeInChat(page), ...change };
  places.delete(page);
  places.set(page, place);
  if (places.size > PLACES_KEPT) places.delete(places.keys().next().value!);
}
