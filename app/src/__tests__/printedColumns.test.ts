// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { chatToHtml } from "../chat/transcriptExport";

/** The least width in pixels of a cell in a table with this many columns. */
function cellWidth(columns: number, media: "print" | "screen"): number {
  const row = (cell: string) => `|${` ${cell} |`.repeat(columns)}`;
  const content = [row("Year"), row("---"), row("2027")].join("\n");
  const page = chatToHtml({ id: "c", title: "A chat", messages: [{ id: "m", role: "assistant", content }], updatedAt: 0, isGenerating: false });
  // The test DOM only applies screen styles, so the print ones are handed to it as those.
  document.documentElement.innerHTML = media === "print" ? page.replace("@media print", "@media screen") : page;
  return parseFloat(getComputedStyle(document.querySelector(".prose td") as Element).minWidth) || 0;
}

afterEach(() => {
  document.documentElement.innerHTML = "";
});

describe("the columns of a printed table", () => {
  it("have room for a year, up to ten of them", () => {
    expect(cellWidth(10, "print")).toBeGreaterThan(50);
    expect(cellWidth(11, "print")).toBe(0);
  });

  it("stay as they are on screen", () => {
    expect(cellWidth(10, "screen")).toBe(0);
  });
});
