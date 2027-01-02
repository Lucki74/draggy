/** What to do with a dropped file. The rules need no FileReader, so they live here and are tested;
 * the order of the checks is the part that goes wrong. */

export const IMAGE_EXTENSIONS = [
  "png", "jpg", "jpeg", "jfif", "gif", "webp", "bmp", "ico", "cur", "avif", "apng", "tiff", "tif",
  "heic", "heif",
];

/** Pictures only the web view of a Mac can read, so the web picker offers them only there. */
export const MAC_ONLY_EXTENSIONS = ["heic", "heif", "tiff", "tif"];

export const VIDEO_EXTENSIONS = [
  "mp4", "m4v", "mov", "webm", "mkv", "avi", "wmv", "flv", "mpg", "mpeg", "3gp", "ts", "mts", "m2ts", "ogv",
];

export const SOUND_EXTENSIONS = ["m4a", "mp3", "wav", "ogg", "oga", "opus", "flac", "aac"];

export const DOCUMENT_EXTENSIONS = ["docx", "pptx", "xlsx", "pdf"];

export const TEXT_EXTENSIONS = [
  "txt", "md", "markdown", "rst", "log", "csv", "tsv", "json", "jsonc",
  "yaml", "yml", "xml", "toml", "ini", "cfg", "conf", "env", "properties",
  "js", "jsx", "ts", "tsx", "mjs", "cjs", "html", "htm", "css", "scss",
  "sass", "less", "vue", "svelte", "astro", "svg",
  "py", "rb", "go", "rs", "java", "kt", "kts", "swift", "c", "h", "cpp",
  "cc", "hpp", "cs", "php", "lua", "r", "pl", "dart", "scala", "clj", "ex",
  "sh", "bash", "zsh", "fish", "ps1", "bat", "cmd", "sql", "graphql",
  "gradle", "dockerfile", "makefile", "gitignore", "editorconfig",
];

/** The extensions the web picker offers, images aside. Any other text file is taken too, by its contents. */
export const ACCEPTED_EXTENSIONS = [
  ...new Set([...VIDEO_EXTENSIONS, ...SOUND_EXTENSIONS, ...DOCUMENT_EXTENSIONS, ...TEXT_EXTENSIONS]),
];

/** Formats Draggy can't read, and the one nearly every program that writes them can save instead. */
export const SAVE_AS: Record<string, string> = {
  doc: "docx", odt: "docx", rtf: "docx", pages: "docx",
  xls: "xlsx", ods: "xlsx", numbers: "xlsx",
  ppt: "pptx", odp: "pptx",
  heic: "jpg", heif: "jpg",
};

export const MAX_TEXT_FILE_BYTES = 1024 * 1024;
export const MAX_DOCUMENT_BYTES = 25 * 1024 * 1024;
export const MAX_IMAGE_BYTES = 20 * 1024 * 1024;
/** Pasted and dropped videos cross IPC as text, and `staging.rs` takes 64MB of it. The picker copies larger ones by path. */
export const MAX_PASTED_VIDEO_BYTES = 45 * 1024 * 1024;
/** Videos are copied into storage by path and never read into memory, so the cap is the indexer's. */
export const MAX_VIDEO_BYTES = 4 * 1024 * 1024 * 1024;

/** Most of an hour of speech from a phone. The bytes cross to the backend, and speech recognition holds the whole recording. */
export const MAX_SOUND_BYTES = 25 * 1024 * 1024;
/** An hour with a minute of room, since the padding of an MP3 counts as well. */
export const MAX_SOUND_SECONDS = 61 * 60;

export type AttachmentKind = "image" | "video" | "sound" | "document" | "text";

export type AttachmentPlan =
  | { kind: AttachmentKind; extension: string }
  /** `reason` is a translation key, not a sentence. */
  | { kind: "reject"; reason: string };

export interface FileFacts {
  name: string;
  size: number;
  type: string;
}

export function extensionOf(name: string): string {
  const parts = String(name).split(".");
  return parts.length > 1 ? parts.pop()!.toLowerCase() : "";
}

export function looksLikeImage(file: FileFacts): boolean {
  return (
    String(file.type || "").startsWith("image/") ||
    IMAGE_EXTENSIONS.includes(extensionOf(file.name))
  );
}

/** `.ts` is TypeScript unless the browser says it is an MPEG transport stream. */
export function looksLikeVideo(file: FileFacts): boolean {
  const type = String(file.type || "");
  const extension = extensionOf(file.name);
  if (extension === "ts") return type === "video/mp2t";
  return type.startsWith("video/") || VIDEO_EXTENSIONS.includes(extension);
}

export function looksLikeSound(file: FileFacts): boolean {
  return String(file.type || "").startsWith("audio/") || SOUND_EXTENSIONS.includes(extensionOf(file.name));
}

/** What happens to this file, before anything is read. Reasons are translation keys: a plan
 * carrying English is a bug only somebody else would see. */
export function planAttachment(
  file: FileFacts,
  options: { visionSupported: boolean },
): AttachmentPlan {
  const extension = extensionOf(file.name);

  if (looksLikeImage(file)) {
    // A model without vision can still read an SVG's text. Any other picture waits in the box for one that sees.
    if (!options.visionSupported && extension === "svg") {
      if (file.size > MAX_TEXT_FILE_BYTES) return { kind: "reject", reason: "fileTooLarge" };
      return { kind: "text", extension };
    }
    if (file.size > MAX_IMAGE_BYTES) return { kind: "reject", reason: "fileTooLarge" };
    return { kind: "image", extension };
  }

  // Accepted without vision: the model is told it cannot see the frames rather than the user being refused.
  if (looksLikeVideo(file)) {
    if (file.size > MAX_VIDEO_BYTES) return { kind: "reject", reason: "fileTooLarge" };
    return { kind: "video", extension };
  }

  if (looksLikeSound(file)) {
    if (file.size > MAX_SOUND_BYTES) return { kind: "reject", reason: "fileTooLarge" };
    return { kind: "sound", extension };
  }

  if (DOCUMENT_EXTENSIONS.includes(extension)) {
    if (file.size > MAX_DOCUMENT_BYTES) return { kind: "reject", reason: "fileTooLarge" };
    return { kind: "document", extension };
  }

  if (Object.hasOwn(SAVE_AS, extension)) return { kind: "reject", reason: "unsupportedFile" };

  // A name says nothing certain about any other file, so its contents decide, and its size only once they are text.
  if (!TEXT_EXTENSIONS.includes(extension)) return { kind: "text", extension };

  if (file.size > MAX_TEXT_FILE_BYTES) return { kind: "reject", reason: "fileTooLarge" };

  return { kind: "text", extension };
}
