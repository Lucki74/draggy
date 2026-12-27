import { withImageTokens } from "./AnswerImage";
import { codeRanges } from "./streamReveal";
import type { TrackedImage } from "../images/imageTracker";

/** Which of the chat's pictures a text shows, and which ones a reply made without showing them. */

const PICTURE = /!\[(?:\\.|[^\]\\\n])*\]\(<?(img_\d+)[\s>)]/gi;

/** The IDs of the chat's pictures a text places, with the mark or as Markdown. A mark in code places nothing. */
export function placedPictures(text: string): string[] {
  if (!/img_\d/i.test(text)) return [];
  const source = withImageTokens(text);
  const code = codeRanges(source, false);
  return [...source.matchAll(PICTURE)]
    .filter(({ index }) => !code.some(({ start, end }) => index >= start && index < end))
    .map(([, id]) => id.toLowerCase());
}

const fileOf = (image: TrackedImage) => JSON.stringify([image.location, image.workspaceId, image.path]);

/** The pictures none of the texts shows. One drawn over an earlier one took its file, so the newest stands for both. */
export function picturesLeft(made: TrackedImage[], texts: string[]): TrackedImage[] {
  const left = new Map(made.map((image) => [fileOf(image), image]));
  const placed = new Set(texts.flatMap(placedPictures));
  for (const image of made) if (placed.has(image.id)) left.delete(fileOf(image));
  return [...left.values()];
}
