import { describe, expect, it } from "vitest";
import { blanksOf, fillBlanks, insertPrompt, promptName, sanitizeSavedPrompts } from "../chat/savedPrompts";
import { matchSlashCommands } from "../chat/slashCommands";

describe("saved prompts", () => {
  const body = 'Review {file name} for {concern}. Keep {concern} short. Shape: {"a": 1} and { b }';

  it("finds each blank once and leaves code braces alone", () => {
    expect(blanksOf(body)).toEqual(["file name", "concern"]);
  });

  it("fills every use of a blank", () => {
    expect(fillBlanks(body, { "file name": "a.ts", concern: "races" })).toBe('Review a.ts for races. Keep races short. Shape: {"a": 1} and { b }');
  });

  it("replaces the typed command", () => {
    expect(insertPrompt("please /re now", { start: 7, end: 10 }, "review")).toEqual({ text: "please review now", caret: 13 });
    expect(insertPrompt("", null, "review").text).toBe("review");
  });

  it("is listed in the slash menu unless the name is a command", () => {
    const prompts = [
      { name: "review", body: "Review {file}" },
      { name: "new", body: "x" },
    ];
    expect(matchSlashCommands("/rev", { prompts }).map((one) => one.id)).toEqual(["review"]);
    expect(matchSlashCommands("/new", { prompts })).toHaveLength(1);
  });

  it("drops broken entries from a settings file", () => {
    expect(promptName("  Code Review! ")).toBe("code-review");
    expect(sanitizeSavedPrompts([null, { name: "A b", body: "x" }, { name: "a-b", body: "y" }, { name: "c" }])).toEqual([{ name: "a-b", body: "x" }]);
  });
});
