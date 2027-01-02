import {
  extensionOf,
  MAX_DOCUMENT_BYTES,
  MAX_IMAGE_BYTES,
  MAX_SOUND_BYTES,
  MAX_TEXT_FILE_BYTES,
  MAX_VIDEO_BYTES,
  planAttachment,
  SAVE_AS,
  type AttachmentKind,
  type FileFacts,
} from "./attachments";
import { uiLocale } from "../i18n";

/** What the message box says about a file it did not take: how large it may be, or what to save it as. */

const LIMITS: Record<AttachmentKind, { bytes: number; sentence: string }> = {
  text: { bytes: MAX_TEXT_FILE_BYTES, sentence: "textTooLarge" },
  document: { bytes: MAX_DOCUMENT_BYTES, sentence: "documentTooLarge" },
  image: { bytes: MAX_IMAGE_BYTES, sentence: "pictureTooLarge" },
  video: { bytes: MAX_VIDEO_BYTES, sentence: "videoTooLarge" },
  sound: { bytes: MAX_SOUND_BYTES, sentence: "soundTooLarge" },
};

function amount(value: number, unit: "megabyte" | "gigabyte"): string {
  return new Intl.NumberFormat(uiLocale(), { style: "unit", unit, unitDisplay: "short", maximumFractionDigits: 1 }).format(value);
}

const limitText = (bytes: number) => (bytes >= 1024 ** 3 ? amount(bytes / 1024 ** 3, "gigabyte") : amount(bytes / 1024 ** 2, "megabyte"));

/** Rounded up, so a file just over a limit never reads as exactly the limit. */
const sizeText = (bytes: number) => (bytes >= 1e9 ? amount(Math.ceil(bytes / 1e8) / 10, "gigabyte") : amount(Math.ceil(bytes / 1e5) / 10, "megabyte"));

const fill = (sentence: string, values: Record<string, string>) => sentence.replace(/\{(\w+)\}/g, (_, slot: string) => values[slot] ?? "");

export const tooLargeText = (file: Pick<FileFacts, "name" | "size">, limit: number, sentence: string) =>
  fill(sentence, { name: file.name, size: sizeText(file.size), limit: limitText(limit) });

/** The refusal of one file as a sentence. `reason` is the plan's, or a video channel's. */
export function refusalText(
  file: FileFacts,
  reason: string,
  options: { visionSupported: boolean },
  t: (key: string) => string,
): string {
  const extension = extensionOf(file.name);

  if (reason === "fileTooLarge") {
    // The kind the same file would have had when small, which is the kind whose limit it broke.
    const { kind } = planAttachment({ ...file, size: 0 }, options);
    const { bytes, sentence } = LIMITS[kind === "reject" ? "text" : kind];
    return tooLargeText(file, bytes, t(sentence));
  }
  if ((reason === "unsupportedFile" || reason === "unreadableImage") && Object.hasOwn(SAVE_AS, extension)) {
    return fill(t("saveFileAs"), { name: file.name, from: `.${extension}`, to: `.${SAVE_AS[extension]}` });
  }
  return `${file.name} - ${t(reason)}`;
}
