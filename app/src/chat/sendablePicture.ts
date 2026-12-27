import { imageTypeOf } from "../ai/llamaStream";
import { logSwallow } from "../logger";
import type { Attachment } from "../types";
import { extensionOf } from "./attachments";

/** Pictures as cloud services and local engines take them: JPEG, PNG or GIF. Any other is drawn again as one of those. */

// Not WebP: llama-server only reads it where ffmpeg is installed, and refuses the whole message otherwise.
const TAKEN = ["image/jpeg", "image/png", "image/gif"];
/** Drawings and scans, whose edges and letters JPEG would blur. The rest are photos whatever they are called, and huge as PNG. */
const EXACT = ["bmp", "ico", "cur", "tiff", "tif", "svg"];
const LONGEST_SIDE = 2048;
/** A drawing is made at least this large, so its text can be read. */
const LEAST_DRAWING_SIDE = 1024;
const QUALITY = 0.9;

const dataUrlOf = (file: Blob) =>
  new Promise<string>((resolve, reject) => {
    const reader = new FileReader();
    reader.onload = () => resolve(String(reader.result));
    reader.onerror = () => reject(new Error("Could not read file"));
    reader.readAsDataURL(file);
  });

/** Loads a picture as an <img>, the one way that also takes an SVG. Nothing in one can run there. */
async function load(address: string): Promise<HTMLImageElement> {
  const picture = new Image();
  picture.src = address;
  await picture.decode();
  return picture;
}

function redraw(picture: HTMLImageElement, extension: string): string {
  const isDrawing = extension === "svg";
  // An SVG may name no size of its own.
  const [wide, high] = [picture.naturalWidth || LEAST_DRAWING_SIDE, picture.naturalHeight || LEAST_DRAWING_SIDE];
  const longest = Math.max(wide, high);
  const scale = Math.min(LONGEST_SIDE, isDrawing ? Math.max(longest, LEAST_DRAWING_SIDE) : longest) / longest;
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, Math.round(wide * scale));
  canvas.height = Math.max(1, Math.round(high * scale));
  const pen = canvas.getContext("2d");
  if (!pen) throw new Error("no canvas");
  // JPEG has no transparency, and a model that ignores it would see a drawing's black lines on black.
  pen.fillStyle = "#fff";
  pen.fillRect(0, 0, canvas.width, canvas.height);
  pen.drawImage(picture, 0, 0, canvas.width, canvas.height);
  return EXACT.includes(extension) ? canvas.toDataURL("image/png") : canvas.toDataURL("image/jpeg", QUALITY);
}

/** The picture as it is attached, or null for one this computer cannot read. */
export async function sendablePicture(file: File): Promise<Attachment | null> {
  if (file.size === 0) return null;
  const extension = extensionOf(file.name);
  // The web view knows other pictures by their bytes, and an SVG by its type alone.
  const address = URL.createObjectURL(extension === "svg" ? new Blob([file], { type: "image/svg+xml" }) : file);
  try {
    const picture = await load(address);
    const content = await dataUrlOf(file);
    // The bytes say what it is. A name can be wrong, and a service refuses a picture whose type is.
    const type = imageTypeOf(content.slice(content.indexOf(",") + 1));
    if (type && TAKEN.includes(type)) return { name: file.name, type, content: `data:${type}${content.slice(content.indexOf(";"))}` };

    const drawn = redraw(picture, extension);
    const drawnType = drawn.slice("data:".length, drawn.indexOf(";"));
    const ending = drawnType === "image/jpeg" ? "jpg" : "png";
    return { name: `${file.name.replace(/\.[^.]*$/, "")}.${ending}`, type: drawnType, content: drawn };
  } catch (error) {
    logSwallow("chat", error, "image cannot be decoded, rejected");
    return null;
  } finally {
    URL.revokeObjectURL(address);
  }
}
