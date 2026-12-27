// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { act, cleanup, render } from "@testing-library/react";
import CodeLayer, { SHORT_CODE_CHARS } from "../canvas/CodeLayer";
import "../canvas/colourWorker";
import type { ColourReply, ColourRequest } from "../canvas/colourReader";
import { SYNTAX_THEME } from "../chat/syntaxTheme";
import { logSwallow } from "../logger";

vi.mock("../logger", async (original) => ({ ...(await original<typeof import("../logger")>()), logSwallow: vi.fn() }));

/** The coloured text behind the code editor's field. Long files are read in a worker, which the tests answer for. */

class FakeWorker {
  static all: FakeWorker[] = [];
  requests: ColourRequest[] = [];
  terminated = false;
  onmessage: ((event: { data: ColourReply }) => void) | null = null;
  onerror: ((event: { message: string }) => void) | null = null;
  constructor() {
    FakeWorker.all.push(this);
  }
  postMessage(request: ColourRequest) {
    this.requests.push(request);
  }
  terminate() {
    this.terminated = true;
  }
  /** Has the real worker's code answer the latest request. */
  async answer() {
    const reply = vi.spyOn(self, "postMessage").mockImplementation(() => undefined);
    self.onmessage?.(new MessageEvent("message", { data: this.requests.at(-1) }));
    const [data] = reply.mock.lastCall as unknown as [ColourReply];
    reply.mockRestore();
    await act(async () => this.onmessage?.({ data }));
  }
}

beforeEach(() => {
  FakeWorker.all = [];
  vi.stubGlobal("Worker", FakeWorker);
});

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
  vi.mocked(logSwallow).mockClear();
});

const filler = (chars: number) => "let filler = 1;\n".repeat(Math.ceil(chars / 16) + 1);
const LONG = filler(SHORT_CODE_CHARS);

const show = async (text: string, language: string | null = "typescript") => {
  const view = render(<CodeLayer text={text} language={language} />);
  await act(async () => void (await import("refractor/all")));
  const change = async (next: string) => act(async () => view.rerender(<CodeLayer text={next} language={language} />));
  return { ...view, change };
};

const lineNumbers = () => [...document.querySelectorAll("[data-line-number]")].map((node) => node.textContent);
const shownText = () =>
  [...document.querySelectorAll("[data-line-number]")]
    .map((node) => node.parentElement!.textContent!.slice(node.textContent!.length).replace("\u200b", ""))
    .join("\n");
const colourOf = (word: string) =>
  [...document.querySelectorAll<HTMLElement>("span[style]")].find((node) => node.textContent?.includes(word))?.style.color ?? "";
const COMMENT = SYNTAX_THEME.comment.color as string;
const KEYWORD = SYNTAX_THEME.keyword.color as string;

describe("a short file", () => {
  it("has the right colour in the same frame as the letter", async () => {
    const { rerender } = await show("cons a = 1;");
    expect(colourOf("cons")).not.toBe(KEYWORD);

    act(() => rerender(<CodeLayer text="const a = 1;" language="typescript" />));

    expect(colourOf("const")).toBe(KEYWORD);
    expect(FakeWorker.all).toHaveLength(0);
  });

  it("numbers every line and keeps empty ones", async () => {
    const text = "a\n\n".repeat(60);
    await show(text);
    expect(lineNumbers()).toEqual(Array.from({ length: 121 }, (_, index) => String(index + 1)));
    expect(shownText()).toBe(text);
    // An empty line without anything in it would have no height, and the field's lines would run away from it.
    expect([...document.querySelectorAll("[data-line-number]")].every((node) => node.nextSibling?.textContent)).toBe(true);
  });

  it("does not slant letters of other fonts, which would be wider than in the field", async () => {
    await show("// plain\n// שלום\n");
    const slants = [...document.querySelectorAll<HTMLElement>("span[style]")].map((node) => node.style.fontStyle);
    expect(slants).toEqual(["italic", "normal"]);
  });
});

describe("a long file", () => {
  it("colours a comment that starts far above", async () => {
    await show(`/*\n${LONG}inside\n*/`);
    expect(colourOf("inside")).toBe("");
    await FakeWorker.all[0].answer();
    expect(colourOf("inside")).toBe(COMMENT);
  });

  it("shows a letter at once and keeps the colours until the new ones are read", async () => {
    const { change } = await show(`${LONG}const a = 1;`);
    await FakeWorker.all[0].answer();
    await change(`${LONG}constx a = 1;`);

    expect(shownText()).toBe(`${LONG}constx a = 1;`);
    expect(colourOf("const")).toBe(KEYWORD);
    await FakeWorker.all[0].answer();
    expect(colourOf("constx")).not.toBe(KEYWORD);
  });

  it("has one text read and at most the newest waiting", async () => {
    const { change } = await show(`${LONG}a`);
    for (const end of ["ab", "abc", "abcd"]) await change(LONG + end);
    const [worker] = FakeWorker.all;
    expect(worker.requests.map((request) => request.text)).toEqual([`${LONG}a`]);

    await worker.answer();
    expect(worker.requests.map((request) => request.text)).toEqual([`${LONG}a`, `${LONG}abcd`]);
    await worker.answer();
    expect(worker.requests).toHaveLength(2);
    expect(FakeWorker.all).toHaveLength(1);
  });

  it("puts colours of an older text on the letters they were read for", async () => {
    const { change } = await show(`${LONG}const a = 1;`);
    await change(`${LONG}\n\nconst a = 1;`);
    await FakeWorker.all[0].answer();

    expect(shownText()).toBe(`${LONG}\n\nconst a = 1;`);
    expect(colourOf("const")).toBe(KEYWORD);
  });

  it("ends the worker when the editor closes", async () => {
    const { unmount } = await show(LONG);
    unmount();
    expect(FakeWorker.all[0].terminated).toBe(true);
  });

  it("stays readable when the worker is refused", async () => {
    vi.stubGlobal(
      "Worker",
      class {
        constructor() {
          throw new Error("not allowed");
        }
      },
    );
    const { change } = await show(`${LONG}a`);
    await change(`${LONG}ab`);

    expect(shownText()).toBe(`${LONG}ab`);
    expect(logSwallow).toHaveBeenCalledTimes(1);
  });

  it("keeps its colours when the worker breaks, and does not start another", async () => {
    const { change } = await show(`${LONG}const a = 1;`);
    const [worker] = FakeWorker.all;
    await worker.answer();
    await act(async () => {
      worker.onerror?.({ message: "broken" });
    });
    await change(`${LONG}const ab = 1;`);

    expect(shownText()).toBe(`${LONG}const ab = 1;`);
    expect(colourOf("const")).toBe(KEYWORD);
    expect(FakeWorker.all).toHaveLength(1);
    expect(logSwallow).toHaveBeenCalledTimes(1);
  });

  it("starts no worker for a text without a language", async () => {
    await show(LONG, null);
    expect(FakeWorker.all).toHaveLength(0);
    expect(lineNumbers()).toHaveLength(LONG.split("\n").length);
  });
});

describe("a file with a very long line", () => {
  const coloured = () => document.querySelectorAll("span[style]").length > 0;
  const lineOf = (length: number) => `const a = "${"x".repeat(length - 13)}";`;

  it("is coloured up to 10,000 characters in a line, and plain above", async () => {
    await show(`${lineOf(10_000)}\nconst b = 1;`);
    expect(coloured()).toBe(true);
    cleanup();

    await show(`${lineOf(10_001)}\nconst b = 1;`);
    expect(coloured()).toBe(false);
    expect(shownText()).toBe(`${lineOf(10_001)}\nconst b = 1;`);
  });

  it("starts no worker, also when the long line is the last one", async () => {
    await show(LONG + lineOf(10_001));
    expect(FakeWorker.all).toHaveLength(0);
  });

  it.each([
    ["short", ""],
    ["long", LONG],
  ])("loses its colours when a line of a %s file grows too long and gets them back when it shrinks", async (_, before) => {
    const { change } = await show(before + lineOf(10_000));
    await FakeWorker.all[0]?.answer();
    expect(coloured()).toBe(true);

    await change(before + lineOf(10_001));
    expect(coloured()).toBe(false);
    expect(FakeWorker.all.every((worker) => worker.terminated)).toBe(true);

    await change(before + lineOf(10_000));
    const latest = FakeWorker.all.at(-1);
    expect(latest?.terminated ?? false).toBe(false);
    await latest?.answer();
    expect(colourOf("const")).toBe(KEYWORD);
  });
});
