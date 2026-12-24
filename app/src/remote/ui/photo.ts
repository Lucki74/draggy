import type { Attachment } from "../../types";

const LONGEST_SIDE = 2048;
const QUALITY = 0.86;

/** A photo small enough to send, as JPEG. The browser decodes HEIC here, which the app cannot. */
export async function photoAttachment(file: File): Promise<Attachment> {
  const bitmap = await createImageBitmap(file, { imageOrientation: "from-image" });
  const scale = Math.min(1, LONGEST_SIDE / Math.max(bitmap.width, bitmap.height));
  const canvas = document.createElement("canvas");
  canvas.width = Math.round(bitmap.width * scale);
  canvas.height = Math.round(bitmap.height * scale);
  const pen = canvas.getContext("2d");
  if (!pen) throw new Error("no canvas");
  // JPEG has no transparency, which would turn black.
  pen.fillStyle = "#fff";
  pen.fillRect(0, 0, canvas.width, canvas.height);
  pen.drawImage(bitmap, 0, 0, canvas.width, canvas.height);
  bitmap.close();
  const name = `${file.name.replace(/\.[^.]*$/, "") || "photo"}.jpg`;
  return { name, type: "image/jpeg", content: canvas.toDataURL("image/jpeg", QUALITY) };
}
