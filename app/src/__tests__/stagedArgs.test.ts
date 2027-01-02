import { describe, expect, it } from "vitest";
import { STAGE_THRESHOLD, inTurn, splitText, stagedChunks } from "../platform/stagedArgs";

describe("splitText", () => {
  it("rejoins to the original text", () => {
    const text = "x".repeat(1000);
    expect(splitText(text, 300).join("")).toBe(text);
  });

  it("never leaves a lone surrogate at a cut", () => {
    const text = "a\u{1F600}b\u{1F600}c";
    for (let size = 2; size <= text.length; size += 1) {
      for (const part of splitText(text, size)) {
        const first = part.charCodeAt(0);
        const last = part.charCodeAt(part.length - 1);
        expect(first >= 0xdc00 && first <= 0xdfff).toBe(false);
        expect(last >= 0xd800 && last <= 0xdbff).toBe(false);
      }
      expect(splitText(text, size).join("")).toBe(text);
    }
  });
});

describe("stagedChunks", () => {
  it("sends small arguments whole", () => {
    expect(stagedChunks("[1,2]")).toBeNull();
  });

  it("splits a large argument list into pieces under the threshold", () => {
    const json = JSON.stringify(["y".repeat(STAGE_THRESHOLD * 2)]);
    const chunks = stagedChunks(json);
    expect(chunks).not.toBeNull();
    expect(chunks!.length).toBeGreaterThan(1);
    expect(chunks!.join("")).toBe(json);
  });
});

describe("inTurn", () => {
  it("sends many payloads one after another, past one that failed", async () => {
    let open = 0;
    let most = 0;
    const send = (index: number) =>
      inTurn(async () => {
        open += 1;
        most = Math.max(most, open);
        await new Promise((resolve) => setTimeout(resolve, 1));
        open -= 1;
        if (index === 3) throw new Error("refused");
        return index;
      });

    const sent = await Promise.allSettled(Array.from({ length: 12 }, (_, index) => send(index)));

    expect(most).toBe(1);
    expect(sent.flatMap((one) => (one.status === "fulfilled" ? [one.value] : []))).toEqual([0, 1, 2, 4, 5, 6, 7, 8, 9, 10, 11]);
  });
});
