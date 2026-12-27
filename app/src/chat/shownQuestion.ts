import type { Message } from "../types";
import { MAX_VERSIONS, shownMessage, shownSlot } from "../agent/turnHistory";

/** A question as the version on screen has it. An edit is never a command, so `typedText` belongs to the first
 * wording only, and once versions were dropped the first one kept may be a later one. */
export function shownQuestion(message: Message): Message {
  const shown = shownMessage(message);
  const older = message.versions?.length ?? 0;
  if (older === 0 || shown.typedText === undefined) return shown;
  if (shownSlot(message) === 0 && older < MAX_VERSIONS) return shown;
  const { typedText: _firstLine, ...reworded } = shown;
  return reworded;
}
