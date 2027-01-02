import { describe, expect, it } from "vitest";
import { detectRepetition } from "../agent/repetition";

describe("detectRepetition", () => {
  it("detects and trims safety refusal loop of repeated REDACTED markers", () => {
    const text = [
      "Here is the historical deep-dive into Victorian London.",
      "",
      "== [REDACTED] ==",
      "",
      "== [REDACTED] ==",
      "",
      "== [REDACTED] ==",
    ].join("\n");

    const result = detectRepetition(text);
    expect(result.hasLoop).toBe(true);
    expect(result.pattern).toBe("== [REDACTED] ==");
    expect(result.repeatCount).toBe(3);
    expect(result.trimmedText).toBe("Here is the historical deep-dive into Victorian London.");
  });

  it("leaves a single REDACTED marker alone", () => {
    const text = "Some text with == [REDACTED] == in the middle of a sentence.";
    const result = detectRepetition(text);
    expect(result.hasLoop).toBe(false);
    expect(result.trimmedText).toBe(text);
  });

  it("detects and trims a line that repeats without end", () => {
    const text = "Starting summary.\n" + "The quick brown fox jumps over the lazy dog.\n".repeat(20);

    const result = detectRepetition(text);
    expect(result.hasLoop).toBe(true);
    expect(result.trimmedText).toBe(
      "Starting summary.\nThe quick brown fox jumps over the lazy dog.",
    );
  });

  it("detects and trims multi-line block repetition", () => {
    const text = "Chapter 1\n" + "Item A: Description\nItem B: Description\n".repeat(20);

    const result = detectRepetition(text);
    expect(result.hasLoop).toBe(true);
    expect(result.trimmedText).toBe("Chapter 1\nItem A: Description\nItem B: Description");
  });

  it("detects repeating inline phrases", () => {
    const text = "Analysis complete." + " I agree with that.".repeat(30);
    const result = detectRepetition(text);
    expect(result.hasLoop).toBe(true);
    expect(result.trimmedText).toBe("Analysis complete. I agree with that.");
  });

  it("does not trip on normal nested code blocks or braces", () => {
    const code = [
      "function nested() {",
      "  if (a) {",
      "    if (b) {",
      "      if (c) {",
      "      }",
      "    }",
      "  }",
      "}",
    ].join("\n");

    const result = detectRepetition(code);
    expect(result.hasLoop).toBe(false);
    expect(result.trimmedText).toBe(code);
  });

  /** The length at which a streamed reply is stopped, or null when it is let through to its end. */
  function stoppedAt(text: string): number | null {
    for (let end = 1; end <= text.length; end++) {
      if (detectRepetition(text.slice(0, end), text[end - 1]).hasLoop) return end;
    }
    return null;
  }

  it("lets a page write out every field of a board", () => {
    const board = `<form>\n${'  <input type="text" maxlength="1">\n'.repeat(81)}</form>`;
    expect(stoppedAt(board)).toBeNull();
  });

  it("lets a log in a code block repeat a sentence, and stops the same sentence in prose", () => {
    const lines = "connection refused by the server, trying again\n".repeat(30);
    expect(stoppedAt(`\`\`\`\n${lines}\`\`\``)).toBeNull();
    expect(stoppedAt(lines)).toBeLessThan(600);
  });

  it("lets a file written inside a call repeat a sentence", () => {
    const lines = "connection refused by the server, trying again\n".repeat(30);
    expect(stoppedAt(`<function=create_file><parameter=content>${lines}`)).toBeNull();
  });

  it("does not trip on markdown horizontal rules or dividers", () => {
    const doc = ["# Section 1", "---", "# Section 2", "---", "# Section 3", "---"].join("\n");
    const result = detectRepetition(doc);
    expect(result.hasLoop).toBe(false);
    expect(result.trimmedText).toBe(doc);
  });

  describe("markdown tables", () => {
    const header = "| Feature | Draggy | Continue | Aider | Cursor |";

    it.each([
      ["aligned with spaces", "| :--- | :--- | :--- | :--- | :--- |"],
      ["compact", "|:---|:---|:---|:---|:---|"],
      ["plain dashes with spaces", "| --- | --- | --- | --- | --- |"],
      ["centred", "| :---: | :---: | :---: | :---: | :---: |"],
    ])("does not stop a reply at the separator row (%s)", (_name, separator) => {
      const text = `Summary Comparison Table\n\n${header}\n${separator}`;
      const result = detectRepetition(text);

      expect(result.hasLoop).toBe(false);
      expect(result.trimmedText).toBe(text);
    });

    it("does not stop a reply while a separator is still being written", () => {
      // Every prefix of a streamed table goes through the check, so each one has to pass.
      const text = `${header}\n| :--- | :--- | :--- | :--- | :--- |\n| Local | Yes | Yes | Yes | Yes |`;
      for (let end = 1; end <= text.length; end++) {
        expect(detectRepetition(text.slice(0, end)).hasLoop, JSON.stringify(text.slice(0, end))).toBe(false);
      }
    });

    it("lets cells repeat, since a comparison table is full of them", () => {
      const text = [header, "| --- | --- | --- | --- | --- |", "| Tests | ✓ | ✓ | ✓ | ✓ |", "| Diffs | ✓ | ✓ | ✓ | ✓ |"].join("\n");
      expect(detectRepetition(text).hasLoop).toBe(false);
    });

    it("lets a blank template table keep its empty rows", () => {
      const text = [header, "| --- | --- | --- | --- | --- |", "|   |   |   |   |   |", "|   |   |   |   |   |", "|   |   |   |   |   |"].join("\n");
      expect(detectRepetition(text).hasLoop).toBe(false);
    });

    it("still stops a table row that never ends", () => {
      const text = `${header}\n| --- | --- | --- | --- | --- |\n| ${"same | ".repeat(600)}`;
      expect(detectRepetition(text).hasLoop).toBe(true);
    });

    it("still stops a table whose whole row repeats without end", () => {
      const text = `${header}\n| --- | --- | --- | --- | --- |\n${"| Local first | Yes | No | No | Yes |\n".repeat(120)}`;
      expect(detectRepetition(text).hasLoop).toBe(true);
    });
  });

  it("does not trip on short text", () => {
    const short = "hello world";
    expect(detectRepetition(short)).toEqual({ hasLoop: false, trimmedText: short });
  });

  describe("ascii and unicode diagrams", () => {
    it("does not stop a unicode box drawing diagram while being streamed prefix-by-prefix", () => {
      const text = [
        "1.6 ASCII Architecture Diagram — Recommended Approach: Confluent Cloud",
        "```",
        "┌──────────────────────────────────────────────────────────┐",
        "│                     Client Application                   │",
        "└───────────────────────────┬──────────────────────────────┘",
        "                            │                               ",
        "                            ▼                               ",
        "┌──────────────────────────────────────────────────────────┐",
        "│                      Kafka Cluster                       │",
        "└──────────────────────────────────────────────────────────┘",
        "```",
      ].join("\n");

      for (let i = 1; i <= text.length; i++) {
        const slice = text.slice(0, i);
        const res = detectRepetition(slice);
        expect(res.hasLoop).toBe(false);
      }
    });

    it("does not stop a standard ascii diagram with +, -, | streamed prefix-by-prefix", () => {
      const text = [
        "Architecture Diagram:",
        "+----------------------------------------------------------+",
        "|                     Client Application                   |",
        "|                                                          |",
        "|                                                          |",
        "+---------------------------+------------------------------+",
        "                            |                               ",
        "                            v                               ",
        "+----------------------------------------------------------+",
        "|                      Kafka Cluster                       |",
        "+----------------------------------------------------------+",
      ].join("\n");

      for (let i = 1; i <= text.length; i++) {
        const slice = text.slice(0, i);
        const res = detectRepetition(slice);
        expect(res.hasLoop).toBe(false);
      }
    });

    it("does not trip on repeating structural grid/box blocks", () => {
      const text = [
        "┌───────┬───────┐",
        "│       │       │",
        "├───────┼───────┤",
        "│       │       │",
        "├───────┼───────┤",
        "│       │       │",
        "├───────┼───────┤",
        "│       │       │",
        "└───────┴───────┘",
      ].join("\n");

      expect(detectRepetition(text).hasLoop).toBe(false);
    });

    it("still stops a diagram box line whose non-structural label repeats infinitely", () => {
      const text = `┌───\n│ ${"Looping Label │ ".repeat(260)}`;
      expect(detectRepetition(text).hasLoop).toBe(true);
    });
  });
});
