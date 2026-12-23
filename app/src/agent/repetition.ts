// Detects runaway token loops and degenerate repetitive phrases in model streams.
export interface RepetitionResult {
  hasLoop: boolean;
  pattern?: string;
  repeatCount?: number;
  trimmedText: string;
}

const REDACTED_MARKER = /==\s*\[REDACTED\]\s*==/gi;
// Whitespace is allowed so a spaced separator such as `| :--- | :--- |` or an ASCII/Unicode box diagram counts as structure, not as a loop.
const REPEATED_CHAR_LINE = /^[\s\-=~*#_`|/\\.,;:{}()[\]<>+\u2500-\u257F\u2580-\u259F\u25A0-\u25FF\u2190-\u21FF\u27F0-\u27FF\u2900-\u297F\u2B00-\u2BFF]+$/;
// A comparison table or diagram repeats its cells/dividers legitimately, so a row must repeat far more before it is a loop.
const TABLE_ROW_MIN_REPEATS = 20;

/** How much of the end is split into lines at first. A loop that reaches past it is read again with four times as much. */
const LINE_WINDOW = 4096;

/** Finds a line, or a block of two or three lines, that repeats at the end of the text. */
function findLineLoop(text: string, windowSize: number): RepetitionResult | null {
  // The window starts right after a line break, so its first line is always whole.
  const start = text.length <= windowSize ? 0 : text.indexOf("\n", text.length - windowSize) + 1;
  if (start === 0 && text.length > windowSize) return findLineLoop(text, windowSize * 4);
  const widen = () => findLineLoop(text, windowSize * 4);
  const isWhole = start === 0;

  const lines = text.slice(start).split("\n");
  let endIdx = lines.length - 1;
  while (endIdx >= 0 && !lines[endIdx].trim()) {
    endIdx--;
  }
  if (endIdx < 2) return isWhole ? null : widen();

  const cutAfter = (lastKept: number) => (text.slice(0, start) + lines.slice(0, lastKept + 1).join("\n")).trimEnd();

  const lastLine = lines[endIdx].trim();
  if (lastLine.length >= 4 && !REPEATED_CHAR_LINE.test(lastLine)) {
    let count = 0;
    let scanIdx = endIdx;
    while (scanIdx >= 0) {
      const current = lines[scanIdx].trim();
      if (current === lastLine) {
        count++;
        scanIdx--;
      } else if (current === "") {
        scanIdx--;
      } else {
        break;
      }
    }
    if (scanIdx < 0 && !isWhole) return widen();

    if (count >= 3) {
      return { hasLoop: true, pattern: lastLine, repeatCount: count, trimmedText: cutAfter(scanIdx + 1) };
    }
  }

  // Multi-line block repetition loops (e.g. repeated question/answer or table rows).
  for (const blockSize of [2, 3]) {
    if (endIdx + 1 < blockSize * 3) {
      if (!isWhole) return widen();
      continue;
    }
    const rawBlockLines = lines.slice(endIdx - blockSize + 1, endIdx + 1);
    // If every line in the block is structural (e.g. alternating diagram borders/spacers), it is not a runaway loop.
    if (rawBlockLines.every((l) => REPEATED_CHAR_LINE.test(l.trim()))) {
      continue;
    }
    const block = rawBlockLines.map((l) => l.trim()).join("\n");
    if (block.length < 8) continue;

    let blockCount = 1;
    let checkIdx = endIdx - blockSize;
    while (checkIdx - blockSize + 1 >= 0) {
      const prevBlock = lines.slice(checkIdx - blockSize + 1, checkIdx + 1).map((l) => l.trim()).join("\n");
      if (prevBlock !== block) break;
      blockCount++;
      checkIdx -= blockSize;
    }
    if (checkIdx - blockSize + 1 < 0 && !isWhole) return widen();
    if (blockCount >= 3) {
      return {
        hasLoop: true,
        pattern: block,
        repeatCount: blockCount,
        trimmedText: cutAfter(endIdx - (blockCount - 1) * blockSize),
      };
    }
  }
  return null;
}

/** Scans the end of a stream for degenerate repetition and returns the cleaned text. It runs on every token, so
 * `added`, the part that is new since the last call, lets it skip what the earlier calls already ruled out. */
export function detectRepetition(text: string, added = text): RepetitionResult {
  if (!text || text.length < 20) {
    return { hasLoop: false, trimmedText: text };
  }

  // Refusal or redaction loops where a model repeatedly emits safety placeholders.
  const redactedMatches = added.includes("=") ? [...text.matchAll(REDACTED_MARKER)] : [];
  if (redactedMatches.length >= 2) {
    const firstIdx = redactedMatches[0].index ?? 0;
    const trimmed = text.slice(0, firstIdx).trimEnd();
    return {
      hasLoop: true,
      pattern: "== [REDACTED] ==",
      repeatCount: redactedMatches.length,
      trimmedText: trimmed || text.slice(0, redactedMatches[1].index ?? 0).trimEnd(),
    };
  }

  const lineLoop = findLineLoop(text, LINE_WINDOW);
  if (lineLoop) return lineLoop;

  // Trailing phrase repetition loop within the most recent window.
  const windowSize = Math.min(text.length, 1000);
  const tail = text.slice(-windowSize);
  const lastLine = text.slice(text.lastIndexOf("\n") + 1).trimStart();
  const isTableOrDiagram =
    lastLine.startsWith("|") ||
    lastLine.startsWith("+") ||
    /^[\u2500-\u257F\u2580-\u259F]/.test(lastLine);
  const minRepeats = isTableOrDiagram ? TABLE_ROW_MIN_REPEATS : 3;

  // With spaces ignored a loop ends in two equal halves, which is far cheaper to rule out than a regex per length.
  const solid = tail.replace(/\s+/g, "");
  let solidLength = 0;

  for (let len = 1; len <= 120; len++) {
    if (tail.length < len * minRepeats) break;
    if (solidLength < solid.length && tail[tail.length - len] === solid[solid.length - 1 - solidLength]) solidLength++;
    if (len < 4 || solid[solid.length - 1 - solidLength] !== solid[solid.length - 1]) continue;
    if (!solid.endsWith(solid.slice(-solidLength), solid.length - solidLength)) continue;

    const candidate = tail.slice(-len);
    const trimmedCandidate = candidate.trim();

    if (trimmedCandidate.length < 3 || REPEATED_CHAR_LINE.test(trimmedCandidate)) {
      continue;
    }

    const escaped = candidate.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const regex = new RegExp(`(?:${escaped}\\s*){${minRepeats},}$`);
    const match = tail.match(regex);
    if (match && match.index !== undefined) {
      const matchStartInTail = match.index;
      const fullMatchStart = text.length - windowSize + matchStartInTail;
      const trimmed = text.slice(0, fullMatchStart) + candidate;
      return {
        hasLoop: true,
        pattern: trimmedCandidate,
        repeatCount: 3,
        trimmedText: trimmed.trimEnd(),
      };
    }
  }

  return { hasLoop: false, trimmedText: text };
}
