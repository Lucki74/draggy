import { afterEach, describe, expect, it, vi } from "vitest";
import { copyPendingText, copyText, createFileProgressTracker, decodeText, fromBase64, isBinary, plainPreview, setCopyHandler, toBase64 } from "../utils";

describe("tracking a multi-file download", () => {
  it("reports a simple single-file download plainly", () => {
    const track = createFileProgressTracker();

    track({ file: "model.onnx", loaded: 0, total: 1000 });
    const percent = track({ file: "model.onnx", loaded: 250, total: 1000 });

    expect(percent).toBeCloseTo(25);
  });

  it("does not fall back to zero when a second file starts", () => {
    const track = createFileProgressTracker();

    // A small tokenizer file finishes first.
    track({ file: "tokenizer.json", loaded: 0, total: 100 });
    track({ file: "tokenizer.json", loaded: 100, total: 100 });

    // The real weights file then starts from nothing. Per-file arithmetic
    // would report 0% of a download that is already partly done.
    const percent = track({ file: "model.onnx", loaded: 0, total: 900 });

    expect(percent).toBeGreaterThan(0);
    expect(percent).toBeCloseTo(10); // 100 of (100 + 900) bytes
  });

  it("measures the whole job as later files land", () => {
    const track = createFileProgressTracker();

    track({ file: "tokenizer.json", loaded: 100, total: 100 });
    track({ file: "model.onnx", loaded: 0, total: 900 });
    const percent = track({ file: "model.onnx", loaded: 900, total: 900 });

    expect(percent).toBeCloseTo(100);
  });

  it("counts a file once, however many times it is reported", () => {
    const track = createFileProgressTracker();

    track({ file: "model.onnx", loaded: 100, total: 1000 });
    track({ file: "model.onnx", loaded: 500, total: 1000 });
    const percent = track({ file: "model.onnx", loaded: 900, total: 1000 });

    expect(percent).toBeCloseTo(90);
  });

  it("never lets the figure run backwards while the job stays the same size", () => {
    const track = createFileProgressTracker();

    track({ file: "model.onnx", loaded: 800, total: 1000 });
    // An out-of-order or repeated event reporting less progress than before.
    const percent = track({ file: "model.onnx", loaded: 100, total: 1000 });

    expect(percent).toBeCloseTo(80);
  });

  it("ignores an event with no size to measure", () => {
    const track = createFileProgressTracker();

    track({ file: "model.onnx", loaded: 400, total: 1000 });
    const percent = track({ file: "model.onnx", loaded: 0, total: 0 });

    expect(percent).toBeCloseTo(40);
    expect(Number.isNaN(percent)).toBe(false);
  });

  it("starts at zero and never goes negative", () => {
    const track = createFileProgressTracker();

    expect(track({ file: "", loaded: 0, total: 0 })).toBe(0);
  });
});

describe("a reply as a one-line preview", () => {
  it("drops markdown markers but keeps the words", () => {
    expect(plainPreview("For AI, focus on:\n\n**VRAM**\n- At least 8 GB\n> quoted")).toBe(
      "For AI, focus on: VRAM At least 8 GB quoted",
    );
  });

  it("drops code blocks and headings", () => {
    expect(plainPreview("## Setup\n```bash\nnpm install\n```\nRun `npm test`.")).toBe(
      "Setup Run npm test.",
    );
  });

  it("leaves ordinary underscores inside words alone", () => {
    expect(plainPreview("use snake_case names")).toBe("use snake_case names");
  });
});

describe("copying text", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("says it copied only once the clipboard took the text", async () => {
    const writeText = vi.fn(async () => undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });

    await expect(copyText("npm test")).resolves.toBe(true);
    expect(writeText).toHaveBeenCalledWith("npm test");
  });

  it("says so when the clipboard refuses, so no button shows Copied", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    const refused = new Error("Write permission denied.");
    vi.stubGlobal("navigator", { clipboard: { writeText: async () => Promise.reject(refused) } });

    await expect(copyText("npm test")).resolves.toBe(false);
  });

  it("does not throw without a clipboard at all", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.stubGlobal("navigator", {});

    await expect(copyText("npm test")).resolves.toBe(false);
  });
});

describe("copying text that is still on its way", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    vi.restoreAllMocks();
  });

  it("starts the clipboard write before the text arrives, as WebKit needs", async () => {
    let arrive: (text: string) => void = () => {};
    const text = new Promise<string>((resolve) => (arrive = resolve));
    const write = vi.fn(async (items: { types: Record<string, Promise<Blob>> }[]) => {
      await items[0].types["text/plain"];
    });
    vi.stubGlobal("ClipboardItem", class {
      types: Record<string, Promise<Blob>>;
      constructor(types: Record<string, Promise<Blob>>) {
        this.types = types;
      }
    });
    vi.stubGlobal("navigator", { clipboard: { write, writeText: vi.fn() } });

    const copied = copyPendingText(text);
    expect(write).toHaveBeenCalledTimes(1);
    arrive('{"id":"c1"}');
    await expect(copied).resolves.toBe(true);
    const blob = await write.mock.calls[0][0][0].types["text/plain"];
    await expect(blob.text()).resolves.toBe('{"id":"c1"}');
  });

  it("falls back to writing the text once it arrives where ClipboardItem is missing", async () => {
    const writeText = vi.fn(async () => undefined);
    vi.stubGlobal("ClipboardItem", undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText } });

    await expect(copyPendingText(Promise.resolve("# Title"))).resolves.toBe(true);
    expect(writeText).toHaveBeenCalledWith("# Title");
  });

  it("writes the text once it arrives when the ClipboardItem write is refused", async () => {
    const writeText = vi.fn(async () => undefined);
    const write = vi.fn(async () => {
      throw new DOMException("Not allowed", "NotAllowedError");
    });
    vi.stubGlobal("ClipboardItem", class {});
    vi.stubGlobal("navigator", { clipboard: { write, writeText } });

    await expect(copyPendingText(Promise.resolve("# Title"))).resolves.toBe(true);
    expect(write).toHaveBeenCalledTimes(1);
    expect(writeText).toHaveBeenCalledWith("# Title");
  });

  it("writes the text once it arrives when ClipboardItem cannot be built", async () => {
    const writeText = vi.fn(async () => undefined);
    vi.stubGlobal("ClipboardItem", class {
      constructor() {
        throw new TypeError("Unsupported type");
      }
    });
    vi.stubGlobal("navigator", { clipboard: { write: vi.fn(), writeText } });

    await expect(copyPendingText(Promise.resolve("<p>hi</p>"))).resolves.toBe(true);
    expect(writeText).toHaveBeenCalledWith("<p>hi</p>");
  });

  it("says so without an unhandled rejection where there is no clipboard", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    const unhandled = vi.fn();
    process.on("unhandledRejection", unhandled);
    vi.stubGlobal("ClipboardItem", class {
      constructor() {
        throw new TypeError("Unsupported type");
      }
    });
    vi.stubGlobal("navigator", {});
    try {
      await expect(copyPendingText(Promise.reject(new Error("That chat is not saved yet.")))).resolves.toBe(false);
      await new Promise((resolve) => setTimeout(resolve, 0));
      expect(unhandled).not.toHaveBeenCalled();
    } finally {
      process.off("unhandledRejection", unhandled);
    }
  });

  it("says so when the text never arrives", async () => {
    vi.spyOn(console, "warn").mockImplementation(() => {});
    vi.stubGlobal("ClipboardItem", undefined);
    vi.stubGlobal("navigator", { clipboard: { writeText: vi.fn() } });

    await expect(copyPendingText(Promise.reject(new Error("That chat is not saved yet.")))).resolves.toBe(false);
  });
});

describe("telling binary data from text", () => {
  it("keeps long messages in Russian and Chinese as text", () => {
    expect(isBinary("это заказы за прошлый месяц. какой товар возвращали чаще всего и была ли неделя?")).toBe(false);
    expect(isBinary("这是上个月的订单。哪个产品退货最多，有没有哪一周退货突然增加了？请列出具体的数字和日期。")).toBe(false);
  });

  it("flags control characters and replacement characters", () => {
    expect(isBinary("PK archive")).toBe(true);
    expect(isBinary("broken � bytes")).toBe(true);
  });
});

describe("reading an attached text file", () => {
  const text = "Quarter,Total\nQ1,Ünïcode";
  const utf16 = (bigEndian: boolean) => {
    const bytes = bigEndian ? [0xfe, 0xff] : [0xff, 0xfe];
    for (let i = 0; i < text.length; i += 1) {
      const unit = text.charCodeAt(i);
      bytes.push(...(bigEndian ? [unit >> 8, unit & 0xff] : [unit & 0xff, unit >> 8]));
    }
    return new Uint8Array(bytes);
  };

  it("reads UTF-16 with a byte order mark as text", () => {
    expect(decodeText(utf16(false))).toBe(text);
    expect(decodeText(utf16(true))).toBe(text);
    expect(isBinary(decodeText(utf16(false)))).toBe(false);
  });

  it("reads UTF-8 with or without its mark", () => {
    const plain = new TextEncoder().encode(text);
    expect(decodeText(plain)).toBe(text);
    expect(decodeText(new Uint8Array([0xef, 0xbb, 0xbf, ...plain]))).toBe(text);
  });
});

it("keeps every byte of a file on its way through Base64", () => {
  const bytes = Uint8Array.from({ length: 9000 }, (_, at) => at % 256);
  expect(fromBase64(toBase64(bytes))).toEqual(bytes);
});

describe("copying where the page may not write to the clipboard", () => {
  afterEach(() => setCopyHandler(null));

  it("hands the text over, and says when that failed", async () => {
    const handler = vi.fn(async (_text: string) => undefined as void);
    setCopyHandler(handler);
    expect(await copyText("npm install", "<b>npm install</b>")).toBe(true);
    expect(handler).toHaveBeenCalledWith("npm install");
    handler.mockRejectedValueOnce(new Error("refused"));
    expect(await copyText("again")).toBe(false);
  });
});
