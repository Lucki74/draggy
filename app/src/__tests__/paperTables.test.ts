// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { layOut } from "../chat/paperTables";
import { chatToHtml } from "../chat/transcriptExport";

const USUAL = 13.8;
const SMALLEST = 9.4;
const ROOM = 540;
const PAGE = 630;

const sumOf = (widths: number[]) => widths.reduce((sum, width) => sum + width, 0);
const columnsOf = (count: number, least: number, whole = least) => Array.from({ length: count }, () => ({ least, whole }));

/** Draws an exported chat with one table. The test DOM only applies screen styles, so print ones are handed to it as those. */
function draw(rows: string[][], media: "print" | "screen" = "print", role: "assistant" | "user" = "assistant") {
  const [head, ...body] = rows.map((cells) => `| ${cells.join(" | ")} |`);
  const content = [head, `|${" --- |".repeat(rows[0].length)}`, ...body].join("\n");
  const page = chatToHtml({ id: "c", title: "A chat", messages: [{ id: "m", role, content }], updatedAt: 0, isGenerating: false });
  document.documentElement.innerHTML = media === "print" ? page.replaceAll("@media screen", "@media speech").replace("@media print", "@media screen") : page;
  return document.querySelector<HTMLElement>(".prose table") as HTMLElement;
}

const letters = (table: HTMLElement) => parseFloat(table.style.getPropertyValue("--letters"));
const shares = (table: HTMLElement) => [...table.querySelectorAll("col")].map((column) => parseFloat(column.style.getPropertyValue("--share")));
/** The pieces that a cell can be broken into without tearing a word. */
const pieces = (cell: Element) => cell.innerHTML.replace(/<\/?(?:code|span|a)[^>]*>/g, "").split(/<wbr>/);

afterEach(() => {
  document.documentElement.innerHTML = "";
});

describe("the letters of a table on paper", () => {
  it("keep their usual size while every word fits", () => {
    expect(layOut(columnsOf(2, 8, 200), ROOM, PAGE)).toMatchObject({ letters: USUAL, isWide: false });
    expect(layOut(columnsOf(6, 6, 12), ROOM, PAGE).letters).toBe(USUAL);
  });

  it("get smaller only as far as the longest words ask for", () => {
    const sizes = [7, 8, 9, 10].map((least) => layOut(columnsOf(6, least), ROOM, PAGE).letters);
    expect(sizes).toEqual([...sizes].sort((a, b) => b - a));
    expect(new Set(sizes).size).toBeGreaterThan(2);
    expect(Math.min(...sizes)).toBeGreaterThanOrEqual(SMALLEST);
  });

  it("leave every word the width it needs when the table fits", () => {
    for (const least of [4, 7, 9]) {
      const { letters: size, padding, widths } = layOut(columnsOf(6, least, 30), ROOM, PAGE);
      for (const width of widths) expect(width).toBeGreaterThanOrEqual(least * size + 2 * padding);
      expect(sumOf(widths)).toBeLessThanOrEqual(PAGE);
    }
  });
});

describe("a table that cannot fit", () => {
  const columns = [...columnsOf(6, 6), ...columnsOf(3, 14)];
  const { letters: size, padding, widths } = layOut(columns, ROOM, PAGE);

  it("fills the page and no more, with the smallest letters", () => {
    expect(size).toBe(SMALLEST);
    expect(sumOf(widths)).toBeCloseTo(PAGE);
  });

  it("breaks the longest words and keeps all others whole", () => {
    const isWhole = widths.map((width, position) => width >= columns[position].least * size + 2 * padding);
    expect(isWhole).toEqual([...Array<boolean>(6).fill(true), ...Array<boolean>(3).fill(false)]);
  });

  it("stays on the page with any number of columns", () => {
    for (const count of [12, 30, 80]) expect(sumOf(layOut(columnsOf(count, 12), ROOM, PAGE).widths)).toBeCloseTo(PAGE);
  });
});

describe("the columns of a table on paper", () => {
  it("share the page by their text", () => {
    const table = draw([["Approach", "Meaning"], ["Keep both", "Every conflict needs a rule, and people expect one. ".repeat(6)]]);
    expect(letters(table)).toBe(USUAL);
    expect(sumOf(shares(table))).toBeCloseTo(100, 0);
    expect(shares(table)[0]).toBeLessThan(25);
    expect(getComputedStyle(table).tableLayout).toBe("fixed");
  });

  it("have room for a year each, with ten of them", () => {
    const table = draw([Array<string>(10).fill("Year"), Array<string>(10).fill("2027")]);
    expect(Math.min(...shares(table)) * 0.01 * PAGE).toBeGreaterThan(4 * 0.66 * letters(table));
  });

  it("go across the times at the left only in an answer", () => {
    const row = Array<string>(6).fill("Synchronization");
    expect(draw([row, row]).className).toBe("wide");
    expect(draw([row, row], "print", "user").className).toBe("");
  });
});

describe("the rows of a table on paper", () => {
  const sentence = "Every conflict needs a rule, and people expect one. ";

  it("have the widths of the columns where each is drawn by itself", () => {
    const table = draw([["Approach", "Meaning"], ["Keep both", sentence]]);
    const columns = table.style.getPropertyValue("--columns").split(" ");
    expect(columns).toEqual(shares(table).map((share) => `${share.toFixed(2)}fr`));
  });

  it("may be split only when one would fill half a page", () => {
    expect(draw([["Approach", "Meaning"], ["Keep both", sentence.repeat(12)]]).classList).not.toContain("tall");
    expect(draw([["Approach", "Meaning"], ["Keep both", sentence.repeat(60)]]).classList).toContain("tall");
  });
});

describe("a name in a printed table", () => {
  const cell = (text: string) => draw([["Name"], [text]]).querySelector("td") as Element;

  it("breaks after its signs", () => {
    expect(pieces(cell("Apache-2.0"))).toEqual(["Apache-", "2.0"]);
    expect(pieces(cell("`src/checkout/createPayment.ts`"))).toEqual(["src/", "checkout/", "create", "Payment.", "ts"]);
    expect(pieces(cell("https://docs.example.org/orders?sort=date")).slice(0, 3)).toEqual(["https://", "docs.", "example."]);
  });

  it("stays whole as a date, a number, a word or a short name in code", () => {
    for (const text of ["2027-01-02", "30.000,50", "Verwaltungsvorschrift", "`useState()`", "Node.js"]) expect(pieces(cell(text))).toHaveLength(1);
  });
});

it("leaves a table on screen as it was", () => {
  const table = draw([Array<string>(12).fill("Documentation"), Array<string>(12).fill("Apache-2.0")], "screen");
  const { display, overflowX, tableLayout, width, fontSize } = getComputedStyle(table);
  expect({ display, overflowX, tableLayout, width }).toEqual({ display: "block", overflowX: "auto", tableLayout: "auto", width: "auto" });
  expect(parseFloat(fontSize)).toBeCloseTo(USUAL);
  expect(getComputedStyle(table.querySelector("wbr") as Element).display).toBe("none");
  expect(getComputedStyle(table.querySelector("col") as Element).width).toBe("auto");
  expect(table.querySelector("td")?.textContent).toBe("Apache-2.0");
});
