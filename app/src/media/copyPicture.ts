import { logSwallow } from "../logger";

/** The clipboard takes PNG everywhere, so any other picture is redrawn. An SVG is drawn as an <img> here too. */
async function toPng(blob: Blob): Promise<Blob> {
  if (blob.type === "image/png") return blob;
  const address = URL.createObjectURL(blob);
  try {
    const picture = new Image();
    picture.src = address;
    await picture.decode();
    const canvas = document.createElement("canvas");
    canvas.width = picture.naturalWidth;
    canvas.height = picture.naturalHeight;
    canvas.getContext("2d")?.drawImage(picture, 0, 0);
    return await new Promise((resolve, reject) =>
      canvas.toBlob((png) => (png ? resolve(png) : reject(new Error("no png"))), "image/png"),
    );
  } finally {
    URL.revokeObjectURL(address);
  }
}

/** Puts a picture on the clipboard. Resolves to whether it got there. */
export async function copyPicture(src: string): Promise<boolean> {
  try {
    // Handed over as a promise: WebKit only takes the clipboard within the press itself.
    const png = fetch(src).then((reply) => reply.blob()).then(toPng);
    await navigator.clipboard.write([new ClipboardItem({ "image/png": png })]);
    return true;
  } catch (error) {
    logSwallow("media.copy", error, "clipboard may be blocked");
    return false;
  }
}
