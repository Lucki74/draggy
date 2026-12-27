import type { AppSettings } from "../types";

/** OpenAI shuts down its last voice that reads text aloud on 6 January 2027. */
const OPENAI_VOICE_ENDS = Date.UTC(2027, 0, 6);

/** Whether the voice these settings speak with has ended. Only the date says so: OpenAI's "model not found" can also
 * mean that the account may not use the model. */
export function cloudVoiceEnded({ voiceEngine, cloudProvider }: Pick<AppSettings, "voiceEngine" | "cloudProvider">): boolean {
  return voiceEngine === "cloud" && cloudProvider === "openai" && Date.now() >= OPENAI_VOICE_ENDS;
}

/** The voice on this computer, in place of a cloud one. */
export const LOCAL_VOICE = { voiceEngine: "neural", cloudProvider: "", cloudModel: "", cloudVoice: "" } satisfies Partial<AppSettings>;
