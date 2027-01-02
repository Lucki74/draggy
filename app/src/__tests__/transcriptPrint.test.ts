// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { chatToHtml, chatToMarkdown } from "../chat/transcriptExport";

const PICTURE = "data:image/png;base64,AAAA";
const chat = {
  id: "c",
  title: "A chat",
  messages: [
    {
      id: "q",
      role: "user" as const,
      content: "Look",
      attachments: [
        { name: 'my "park".png', type: "image/png", content: PICTURE },
        { name: "notes.txt", type: "text/plain", content: "Water" },
      ],
    },
    { id: "a", role: "assistant" as const, content: "| Tree | Year |\n| --- | --- |\n| Oak | 2027 |\n\n```\nwater()\n```" },
  ],
  updatedAt: 0,
  isGenerating: false,
};
const page = chatToHtml(chat);

function overflow(html: string): string[] {
  document.documentElement.innerHTML = html;
  return ["main", ".prose table", ".prose pre"].map((box) => getComputedStyle(document.querySelector(box) as Element).overflowX);
}

afterEach(() => {
  document.documentElement.innerHTML = "";
});

describe("an exported chat on paper", () => {
  // WebKit cuts a box that scrolls at the page's edge, through the middle of a line.
  it("lets tables and code scroll on screen and never in print", () => {
    expect(overflow(page)).toEqual(["hidden", "auto", "auto"]);
    // The test DOM only applies screen styles, so the print ones are handed to it as those.
    expect(overflow(page.replace("@media print", "@media screen"))).toEqual(["visible", "visible", "visible"]);
  });

  it("shows an attached picture and names every attached file", () => {
    document.documentElement.innerHTML = page;
    const pictures = [...document.querySelectorAll("img")];
    expect(pictures.map((picture) => [picture.getAttribute("src"), picture.alt])).toEqual([[PICTURE, 'my "park".png']]);
    expect(document.querySelector(".note")?.textContent).toBe('Attached: my "park".png, notes.txt');
    expect(chatToMarkdown(chat)).not.toContain("base64");
  });
});
