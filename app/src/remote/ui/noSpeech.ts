/** Stands in for `chat/SpeechActions` and `speech` in this bundle, where reading aloud and writing down recordings is left to the PC. */
export function SpeechActions(): null {
  return null;
}

/** Nothing here attaches a recording, so nobody asks for its words. */
async function onThePc(): Promise<never> {
  throw new Error("Speech recognition runs on the PC.");
}

export { onThePc as speechDownloadBytes, onThePc as transcribeRecording };
