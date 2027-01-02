import type { Attachment, SoundRef } from "../types";
import { formatDuration, VIDEO_REF_PREFIX } from "./videoRef";

/** An attached sound. Its bytes are stored as a video's are, and the message holds a reference and the words heard in it. */

const HASH = /^[0-9a-f]{64}$/;

export const isSound = (attachment: Attachment): boolean => attachment.type.startsWith("audio/");

export function soundAttachment(type: string, ref: SoundRef): Attachment {
  return { name: ref.name, type, content: VIDEO_REF_PREFIX + JSON.stringify(ref) };
}

/** The reference in a sound attachment, or null for anything else. */
export function soundRefOf(attachment: Attachment): SoundRef | null {
  if (!isSound(attachment) || !attachment.content.startsWith(VIDEO_REF_PREFIX)) return null;
  try {
    const { hash, duration_s, words } = JSON.parse(attachment.content.slice(VIDEO_REF_PREFIX.length)) as Partial<SoundRef>;
    if (typeof hash !== "string" || !HASH.test(hash)) return null;
    return { kind: "sound", hash, name: attachment.name, duration_s: duration_s ?? null, words };
  } catch {
    return null;
  }
}

/** The model gets the words of a sound and never the sound, and is told so. Mirrored in sound_text.rs. */
export function soundText(attachment: Attachment): string {
  const sound = soundRefOf(attachment);
  if (!sound) return `[Attached sound: ${attachment.name}. It could not be read.]`;
  const title = sound.duration_s === null ? sound.name : `${sound.name} (${formatDuration(sound.duration_s)})`;
  if (sound.words === undefined)
    return `[Attached sound: ${title}. You cannot hear it and its words were not written down, so say that instead of guessing its contents.]`;
  if (!sound.words)
    return `[Attached sound: ${title}. You cannot hear it and speech recognition found no words in it, so say that instead of guessing its contents.]`;
  return `--- ATTACHED SOUND: ${title} ---
You cannot hear this file. Speech recognition on the user's computer wrote down these words, and some may be wrong:
${sound.words}
--- END ATTACHED SOUND ---`;
}
