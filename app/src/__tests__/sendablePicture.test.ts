// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { sendablePicture } from "../chat/sendablePicture";

// Cloud services and local engines all take JPEG, PNG and GIF. Any other picture is drawn again before it is attached.

const PNG = "\x89PNG\r\n\x1a\n";
const bytes = (text: string) => Uint8Array.from(text, (char) => char.charCodeAt(0));
const file = (name: string, content: string, type = "") => new File([bytes(content)], name, { type });

/** What the web view makes of the file: its size, and whether it can read it at all. */
const picture = { width: 400, height: 200, readable: true };
const strokes: string[] = [];
const shown = vi.fn((_file: Blob) => "blob:picture");
const drawn: { width: number; height: number; type: string }[] = [];

beforeEach(() => {
  Object.assign(picture, { width: 400, height: 200, readable: true });
  drawn.length = strokes.length = 0;
  vi.stubGlobal("URL", Object.assign(URL, { createObjectURL: shown, revokeObjectURL: vi.fn() }));
  vi.stubGlobal("Image", class {
    naturalWidth = picture.width;
    naturalHeight = picture.height;
    decode = async () => {
      if (!picture.readable) throw new Error("The source image cannot be decoded.");
    };
  });
  const pen = {
    fillStyle: "",
    fillRect(this: { fillStyle: string }, ...at: number[]) {
      strokes.push(`${this.fillStyle} ${at.join(" ")}`);
    },
    drawImage: () => strokes.push("picture"),
  };
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue(pen as unknown as null);
  vi.spyOn(HTMLCanvasElement.prototype, "toDataURL").mockImplementation(function (this: HTMLCanvasElement, type = "image/png") {
    drawn.push({ width: this.width, height: this.height, type });
    return `data:${type};base64,drawn`;
  });
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("a picture every model takes", () => {
  it("is attached as it is", async () => {
    expect(await sendablePicture(file("shot.png", PNG, "image/png"))).toEqual({ name: "shot.png", type: "image/png", content: `data:image/png;base64,${btoa(PNG)}` });
    expect(drawn).toEqual([]);
  });

  it("gets the type of its bytes when its name says another", async () => {
    const sent = await sendablePicture(file("photo.png", "\xff\xd8\xff\xe0", "image/png"));
    expect(sent).toMatchObject({ name: "photo.png", type: "image/jpeg", content: expect.stringMatching(/^data:image\/jpeg;base64,/) });
  });
});

describe("a picture in another format", () => {
  it("is drawn as a JPEG when it is a photo, and as a PNG otherwise", async () => {
    for (const [name, saved, type] of [
      ["beach.heic", "beach.jpg", "image/jpeg"],
      ["my.beach.AVIF", "my.beach.jpg", "image/jpeg"],
      ["saved.webp", "saved.jpg", "image/jpeg"],
      ["scan.tiff", "scan.png", "image/png"],
      ["old.bmp", "old.png", "image/png"],
      ["app.ico", "app.png", "image/png"],
    ]) {
      const content = { "old.bmp": "BM\0\0", "saved.webp": "RIFF\x24\0\0\0WEBP" }[name] ?? "\0\0\0\x1cftyp";
      expect(await sendablePicture(file(name, content)), name).toEqual({ name: saved, type, content: `data:${type};base64,drawn` });
    }
  });

  it("is drawn as a JPEG too when a photo carries the ending of another format", async () => {
    for (const [name, content] of [["photo.png", "RIFF\x24\0\0\0WEBP"], ["IMG_1.jpg", "\0\0\0\x1cftypheic"], ["photo", "RIFF\x24\0\0\0WEBP"]]) {
      expect(await sendablePicture(file(name, content)), name).toEqual({
        name: `${name.split(".")[0]}.jpg`,
        type: "image/jpeg",
        content: "data:image/jpeg;base64,drawn",
      });
    }
  });

  it("lies on white, since black lines on nothing would be black on black for a model", async () => {
    await sendablePicture(file("plan.svg", "<svg/>", "image/svg+xml"));
    expect(strokes).toEqual(["#fff 0 0 1024 512", "picture"]);
  });

  it("is shown to the web view as an SVG, which it knows by its type alone", async () => {
    await sendablePicture(file("plan.svg", "<svg/>"));
    expect(shown.mock.lastCall?.[0].type).toBe("image/svg+xml");
  });

  it("is made smaller when it is very large, and a drawing larger when it is small", async () => {
    Object.assign(picture, { width: 8192, height: 4096 });
    await sendablePicture(file("scan.tiff", "II*\0"));
    Object.assign(picture, { width: 24, height: 12 });
    await sendablePicture(file("icon.svg", "<svg/>", "image/svg+xml"));
    await sendablePicture(file("app.ico", "\0\0\x01\0"));
    expect(drawn.map(({ width, height }) => [width, height])).toEqual([[2048, 1024], [1024, 512], [24, 12]]);
  });
});

describe("a file that is no picture here", () => {
  it("is not attached, whatever it is called", async () => {
    picture.readable = false;
    expect(await sendablePicture(file("photo.heic", "\0\0\0\x1cftyp"))).toBeNull();
    expect(await sendablePicture(file("empty.png", ""))).toBeNull();
  });
});
