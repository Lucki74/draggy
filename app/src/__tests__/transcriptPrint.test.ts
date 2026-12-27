// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { chatToHtml } from "../chat/transcriptExport";

const page = chatToHtml({
  id: "c",
  title: "A chat",
  messages: [{ id: "m", role: "assistant", content: "| Tree | Year |\n| --- | --- |\n| Oak | 2027 |\n\n```\nwater()\n```" }],
  updatedAt: 0,
  isGenerating: false,
});

function overflow(html: string): string[] {
  document.documentElement.innerHTML = html;
  return [".prose table", ".prose pre"].map((box) => getComputedStyle(document.querySelector(box) as Element).overflowX);
}

afterEach(() => {
  document.documentElement.innerHTML = "";
});

describe("an exported chat on paper", () => {
  // WebKit cuts a box that scrolls at the page's edge, through the middle of a line.
  it("lets tables and code scroll on screen and never in print", () => {
    expect(overflow(page)).toEqual(["auto", "auto"]);
    // The test DOM only applies screen styles, so the print ones are handed to it as those.
    expect(overflow(page.replace("@media print", "@media screen"))).toEqual(["visible", "visible"]);
  });
});
