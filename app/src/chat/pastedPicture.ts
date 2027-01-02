import { logSwallow } from "../logger";
import { onWebKitGtk } from "../platform/webKitGtk";

const PNG = "image/png";

/** The picture a paste on Linux leaves out: WebKitGTK names no files in the event, yet hands the picture over when
 * asked during it. Null where there is none, and where text came along, as with the cells of a spreadsheet. */
export async function pictureLeftOut(pasted: DataTransfer): Promise<File | null> {
  if (!onWebKitGtk() || pasted.getData("text/plain").trim()) return null;
  try {
    const copied = await navigator.clipboard.read();
    const holder = copied.find((item) => item.types.includes(PNG));
    return holder ? new File([await holder.getType(PNG)], "image.png", { type: PNG }) : null;
  } catch (error) {
    logSwallow("paste.picture", error, "nothing is attached");
    return null;
  }
}
