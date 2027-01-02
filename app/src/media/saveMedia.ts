import { fileNameOf, mediaKindOf, type MediaItem } from "./mediaItem";

type Source = Parameters<NonNullable<typeof window.draggy>["media"]["save"]>[1];

const ENDINGS: Record<string, string> = { "image/jpeg": "jpg", "image/svg+xml": "svg", "image/x-icon": "ico" };

/** The type and the bytes of a data URL, the bytes as base64. */
function unpack(dataUrl: string): { type: string; data: string } {
  const comma = dataUrl.indexOf(",");
  const [type, ...rest] = dataUrl.slice("data:".length, comma).split(";");
  const body = dataUrl.slice(comma + 1);
  if (rest.includes("base64")) return { type, data: body };
  const bytes = new TextEncoder().encode(decodeURIComponent(body));
  return { type, data: btoa(Array.from(bytes, (byte) => String.fromCharCode(byte)).join("")) };
}

/** What the app copies when an item is saved and the name it suggests. Null for a web picture, whose bytes aren't here. */
export function savedAs({ name, source }: MediaItem): { name: string; source: Source } | null {
  switch (source.from) {
    case "inline": {
      const { type, data } = unpack(source.dataUrl);
      const ending = ENDINGS[type] ?? type.split("/")[1];
      return { name: mediaKindOf(name) ? name : `${name}.${ending}`, source: { data } };
    }
    case "stored":
      return { name: mediaKindOf(name) ? name : `${name}.mp4`, source: { hash: source.hash } };
    case "created":
      return { name: source.file, source: { workspaceId: null, path: source.path ?? source.file } };
    case "project":
      return { name: fileNameOf(source.path), source: { workspaceId: source.workspaceId, path: source.path } };
    case "web":
      return null;
  }
}
