/// <reference lib="webworker" />
import { refractor } from "refractor/all";
import { highlightLines, type Highlighter, type Segment } from "../diff/highlightLines";
import type { ColourReply, ColourRequest } from "./colourReader";

/** Reads the colours of a long file off the main thread, always from its first line, since a comment or a
 * template string may start far above the lines in view. */

let lines: Segment[][] = [];

self.onmessage = ({ data }: MessageEvent<ColourRequest>) => {
  const highlighter = refractor as unknown as Highlighter;
  if (data.text !== null) {
    lines = highlighter.registered(data.language) ? highlightLines(highlighter, data.language, data.text.split("\n")) : [];
  }
  const reply: ColourReply = lines.length > 0 ? data.parts.map(({ id, from, to }) => [id, lines.slice(from, to)]) : [];
  self.postMessage(reply);
};
