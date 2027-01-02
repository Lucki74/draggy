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

  it("keeps a short message on one sheet and lets a long one, and its code, go on over the next", () => {
    const breaks = (content: string) => {
      const answer = { id: "a", role: "assistant" as const, content };
      document.documentElement.innerHTML = chatToHtml({ ...chat, messages: [answer] }).replace("@media print", "@media screen");
      const styleOf = (part: string) => getComputedStyle(document.querySelector(part) as Element);
      return { answer: styleOf(".ev").breakInside, code: styleOf(".prose pre").breakInside, layout: styleOf(".ev").display };
    };
    const code = "\n\n```\nwater()\n```";
    // WebKit moves a grid whole, whatever its style says.
    expect(breaks(`Water it daily.${code}`)).toEqual({ answer: "avoid", code: "auto", layout: "block" });
    for (const long of ["Water it daily. ".repeat(60), "- Water it\n".repeat(20)]) {
      expect(breaks(long + code)).toEqual({ answer: "auto", code: "auto", layout: "block" });
    }
  });

  it("ends with the last message, as the date alone could take one more sheet", () => {
    const metrics = { model: "oak", promptTokens: 9, responseTokens: 9, tokensPerSecond: 9, timeToFirstTokenMs: 9, promptMs: 9, responseMs: 9, loadMs: 9, totalMs: 9, contextWindow: 9, gpuPercent: 9 };
    const html = chatToHtml({ ...chat, messages: [{ id: "a", role: "assistant", content: "Water it daily.", metrics }] });
    const ending = (media: string) => {
      document.documentElement.innerHTML = html.replace("@media print", `@media ${media}`);
      const styleOf = (part: string) => getComputedStyle(document.querySelector(part) as Element);
      return { date: styleOf("footer").position, room: styleOf(".ev:last-child .ct").paddingBottom, metrics: styleOf(".metrics").display };
    };
    expect(ending("print")).toEqual({ date: "static", room: "20px", metrics: "block" });
    expect(ending("screen")).toEqual({ date: "absolute", room: "0px", metrics: "none" });
    (document.querySelector(".metrics") as HTMLDetailsElement).open = true;
    expect(getComputedStyle(document.querySelector(".metrics") as Element).display).toBe("block");
  });

  it("shows an attached picture and names every attached file", () => {
    document.documentElement.innerHTML = page;
    const pictures = [...document.querySelectorAll("img")];
    expect(pictures.map((picture) => [picture.getAttribute("src"), picture.alt])).toEqual([[PICTURE, 'my "park".png']]);
    expect(document.querySelector(".note")?.textContent).toBe('Attached: my "park".png, notes.txt');
    expect(chatToMarkdown(chat)).not.toContain("base64");
  });
});
