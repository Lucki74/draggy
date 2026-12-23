import { describe, expect, it } from "vitest";
import { isOwnVoice, soundsLikeOwnVoice, wordsAround } from "../voice/ownVoice";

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

  it("lets one word that turns the meaning round decide", () => {
    for (const [heard, spoken] of [
      ["don't run the tests now", "I'll run the tests now and then"],
      ["you can't delete the old branch", "so you can delete the old branch"],
      ["no the build takes two minutes", "The build takes two minutes."],
      ["the build never takes two minutes", "The build takes two minutes."],
      ["stop the build", "The build takes two minutes."],
      ["which tests", "Then the tests run."],
    ]) {
      expect(isOwnVoice(heard, spoken), heard).toBe(false);
    }
    // Said by the reply itself, they are as good as any other word.
    expect(isOwnVoice("don't stop the build", "Please don't stop the build yet.")).toBe(true);
  });

  it("knows it by its sound when it was heard badly", () => {
    const start = "Look at the test runner first, because it starts a new process. The tests come second.";
    for (const heard of ["At the test run.", "The task.", "That's a new process.", "Starts in..."]) {
      expect(isOwnVoice(heard, start), heard).toBe(false);
      expect(soundsLikeOwnVoice(heard, start), heard).toBe(true);
    }
    for (const heard of ["stop the test", "what about linting", "what tests?", "the linter", "yes", "why?", ""]) {
      expect(soundsLikeOwnVoice(heard, start), heard).toBe(false);
    }
  });

  it("looks only where the reply stopped", () => {
    expect(wordsAround("one two three four five six seven eight nine ten", "eleven twelve thirteen fourteen", 1)).toBe(
      "four five six seven eight nine ten eleven twelve thirteen",
    );
    expect(wordsAround("", "Okay.", 0.5)).toBe("okay");
  });
});
