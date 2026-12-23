import { describe, expect, it } from "vitest";
import { isOwnVoice, wordsAround } from "../voice/ownVoice";

const reply = "First, look at the test runner, because it starts a new process for every single file.";

describe("telling the assistant's own voice from the user's", () => {
  it("knows a stretch of the reply, misheard or with a word missing", () => {
    for (const heard of ["Because it's starting.", "first.", "look at the test runner", "starts a process for every single file", "the test runner because it start"]) {
      expect(isOwnVoice(heard, reply), heard).toBe(true);
    }
  });

  it("does not mistake the user for it, even about the same things", () => {
    for (const heard of ["stop", "wait, what test runner?", "no, start with the network", "why for every file?", "single", ""]) {
      expect(isOwnVoice(heard, wordsAround("First, look at the test runner, because it", "starts a new process", 1)), heard).toBe(false);
    }
  });

  it("looks only where the reply stopped", () => {
    expect(wordsAround("one two three four five six seven eight nine ten", "eleven twelve thirteen fourteen", 1)).toBe(
      "four five six seven eight nine ten eleven twelve thirteen",
    );
    expect(wordsAround("", "Okay.", 0.5)).toBe("okay");
  });
});
