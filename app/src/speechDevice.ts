import { logSwallow } from "./logger";

export type SpeechDevice = "webgpu" | "wasm";

/** Where speech recognition runs: the graphics card where the web view offers one, else the processor. */
export async function speechDevice(): Promise<SpeechDevice> {
  try {
    return (await navigator.gpu?.requestAdapter()) ? "webgpu" : "wasm";
  } catch (error) {
    logSwallow("speech", error, "webgpu probe failed, using wasm");
    return "wasm";
  }
}
