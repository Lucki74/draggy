import { describe, expect, it } from "vitest";
import {
  cutWords,
  encodeFloat32Base64,
  formatInterruptedAssistantTurn,
  pcmToFloat32,
  splitSpoken,
  wireTurns,
} from "../voice/nativeVoice";

/** What the user heard of a reply they talked over, as words and as the model reads it. */

describe("cutWords", () => {
  const ten = "one two three four five six seven eight nine ten";

  it("keeps only words heard whole", () => {
    expect(cutWords(ten, 0.39)).toBe("one two three …");
    expect(cutWords(ten, 0.4)).toBe("one two three four …");
  });

  it("can be no words at all", () => {
    expect(cutWords(ten, 0.09)).toBe("…");
    expect(cutWords(ten, 0)).toBe("…");
    expect(cutWords(ten, -1)).toBe("…");
  });

  it("is the whole text once all of it was heard, and never more", () => {
    expect(cutWords(ten, 1)).toBe(ten);
    expect(cutWords(ten, 3)).toBe(ten);
  });

  it("does not count the mark of an earlier cut as a word", () => {
    expect(cutWords("one two three four …", 0.5)).toBe("one two …");
  });
});

describe("splitSpoken", () => {
  const text = "  First,  the build runs.\nThen the tests. ";

  it("cuts the text as it was written, spacing and all", () => {
    expect(splitSpoken(text, "First, the build …")).toEqual({
      spoken: "First,  the build",
      unspoken: "runs.\nThen the tests.",
    });
  });

  it("gives everything to one side at either end", () => {
    expect(splitSpoken(text, "…")).toEqual({ spoken: "", unspoken: text.trim() });
    expect(splitSpoken(text, "First, the build runs. Then the tests.")).toEqual({ spoken: text.trim(), unspoken: "" });
  });
});

describe("an interrupted reply in the prompt", () => {
  it("says what was heard, until when, and what was not", () => {
    expect(formatInterruptedAssistantTurn({ text: "The build runs", interruptedAtS: 2.43, unspoken: "then the tests." })).toBe(
      '[Spoken before user interrupted at 2.4s]: "The build runs"\n[Unspoken / cut off]: "then the tests."',
    );
  });

  it("claims nothing was heard when nothing was", () => {
    expect(formatInterruptedAssistantTurn({ text: "", interruptedAtS: 0.1, unspoken: "The build runs." })).toBe(
      '[Interrupted before any words were heard; unspoken]: "The build runs."',
    );
  });

  it("keeps the plain note for voices that cannot say where they were cut", () => {
    expect(
      wireTurns([
        { id: 1, role: "user", text: "Hi" },
        { id: 2, role: "assistant", text: "Hello the", cut: true },
        { id: 3, role: "assistant", text: "Whole." },
      ]),
    ).toEqual([
      { role: "user", content: "Hi" },
      { role: "assistant", content: "Hello the [cut off here, the user started speaking]" },
      { role: "assistant", content: "Whole." },
    ]);
  });
});

describe("audio on the wire", () => {
  const decode = (base64: string) => {
    const bytes = Uint8Array.from(atob(base64), (letter) => letter.charCodeAt(0));
    return new Float32Array(bytes.buffer);
  };

  it("carries a microphone frame exactly", () => {
    const frame = Float32Array.from({ length: 512 }, (_, i) => Math.sin(i / 7) * 0.9);
    expect(decode(encodeFloat32Base64(frame))).toEqual(frame);
  });

  it("sends only the view it was given, and copes with long audio", () => {
    const long = Float32Array.from({ length: 40000 }, (_, i) => i / 40000);
    expect(decode(encodeFloat32Base64(long.subarray(10, 30010)))).toEqual(long.slice(10, 30010));
    expect(encodeFloat32Base64(new Float32Array())).toBe("");
  });

  it("reads 16-bit samples as floats", () => {
    expect([...pcmToFloat32([0, 16384, -32768])]).toEqual([0, 0.5, -1]);
  });
});
