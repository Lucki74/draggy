import type { Attachment } from "../types";

/** What the store calls the content of each attachment it holds, so that a big file crosses to it only once. */
const hashes = new WeakMap<Attachment, string>();

/** The files stored for a draft, and the names of those whose content is no longer there. */
export async function loadDraftFiles(draft: string): Promise<{ files: Attachment[]; gone: string[] }> {
  const answer = await window.draggy!.chats.loadDraftFiles(draft);
  if (!answer.success) throw new Error(answer.error);
  const files = (answer.files ?? []).map(({ hash, ...file }) => {
    hashes.set(file, hash);
    return file;
  });
  return { files, gone: answer.gone ?? [] };
}

/** Replaces the files stored for a draft. */
export async function saveDraftFiles(draft: string, files: Attachment[]): Promise<void> {
  const { saveDraftFiles: save } = window.draggy!.chats;
  const whole = files.map(({ name, type, content }) => ({ name, type, content }));
  let answer = await save(
    draft,
    files.map((file, index) => (hashes.has(file) ? { name: file.name, type: file.type, hash: hashes.get(file) } : whole[index])),
  );
  if (answer.unknown) answer = await save(draft, whole);
  if (!answer.success) throw new Error(answer.error);
  files.forEach((file, index) => hashes.set(file, answer.hashes![index]));
}
