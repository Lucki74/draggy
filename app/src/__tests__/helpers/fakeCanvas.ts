import { vi } from "vitest";

/** jsdom has no canvas. This one keeps what is painted on it, so a test sees what a person sees without WebGL. */

interface Picture {
  data: Uint8ClampedArray;
  width: number;
  height: number;
}

export type Pixel = [red: number, green: number, blue: number, alpha: number];

const pictures = new WeakMap<HTMLCanvasElement, Picture>();

export function fakeCanvas(): void {
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(function (this: HTMLCanvasElement, kind: string) {
    if (kind !== "2d") return null;
    return {
      createImageData: (width: number, height: number): Picture => ({ width, height, data: new Uint8ClampedArray(width * height * 4) }),
      putImageData: (picture: Picture) => pictures.set(this, { ...picture, data: picture.data.slice() }),
      clearRect: () => pictures.delete(this),
      // The painter only ever draws a whole picture over the whole canvas.
      drawImage: (from: HTMLCanvasElement) => pictures.set(this, pictures.get(from) as Picture),
    };
  } as unknown as HTMLCanvasElement["getContext"]);
}

/** The colour at a place of the picture, given in shares of its width and height. Clear where nothing was painted. */
export function pixelAt(canvas: HTMLCanvasElement, across: number, down: number): Pixel {
  const picture = pictures.get(canvas);
  if (!picture) return [0, 0, 0, 0];
  const start = (Math.floor(down * picture.height) * picture.width + Math.floor(across * picture.width)) * 4;
  return [...picture.data.slice(start, start + 4)] as Pixel;
}

/** How much of the picture has a colour, and between which shares of its height and width. */
export function paintedPart(canvas: HTMLCanvasElement, matches: (pixel: Pixel) => boolean = ([, , , alpha]) => alpha > 0) {
  const { width, height, data } = pictures.get(canvas) ?? { width: 1, height: 1, data: [0, 0, 0, 0] };
  const part = { share: 0, top: 1, bottom: 0, left: 1, right: 0 };
  for (let y = 0; y < height; y += 1) {
    for (let x = 0; x < width; x += 1) {
      const start = (y * width + x) * 4;
      if (!matches([data[start], data[start + 1], data[start + 2], data[start + 3]])) continue;
      part.share += 1 / (width * height);
      part.top = Math.min(part.top, y / height);
      part.bottom = Math.max(part.bottom, y / height);
      part.left = Math.min(part.left, x / width);
      part.right = Math.max(part.right, x / width);
    }
  }
  return part;
}
