/** Playback on the audio thread for local voices: PCM from the engine goes into a ring buffer and
 * is pulled out a render quantum at a time. See playerRing.ts for the buffer itself. */

import { createPlayerRing } from "./playerRing";
import type { PlayerRing } from "./playerRing";

// The audio worklet scope is not in TypeScript's DOM library.
declare const sampleRate: number;
declare function registerProcessor(name: string, processor: unknown): void;
declare class AudioWorkletProcessor {
  readonly port: MessagePort;
  constructor(options?: unknown);
}

export const PLAYER_PROCESSOR = "voice-player";

interface PlayerMessage {
  type?: string;
  samples?: Float32Array;
  rate?: number;
  turn?: number;
}

/** What the renderer hears about a turn it opened with `begin`. */
export interface PlayerReport {
  type: "progress" | "idle" | "cancelled";
  turn: number | null;
  /** Samples heard this turn, at the context's rate. */
  played: number;
  buffered: number;
  /** PCM messages received this turn, so a reader can tell an idle that came before its latest write. */
  writes: number;
}

/** How often a turn's position is reported while it sounds. */
const REPORT_SECONDS = 0.05;

class VoicePlayerProcessor extends AudioWorkletProcessor {
  private readonly ring: PlayerRing = createPlayerRing(sampleRate);
  private underruns = 0;
  private idle = true;
  private turn: number | null = null;
  private writes = 0;
  private sinceReport = 0;

  constructor() {
    super();
    this.port.onmessage = (event: MessageEvent) => {
      const data = event.data as PlayerMessage;
      if (data?.type === "begin" && data.turn !== undefined) {
        this.turn = data.turn;
        this.writes = 0;
        this.ring.begin();
      }
      if (data?.type === "pcm" && data.samples && data.rate) {
        this.writes++;
        if (!this.ring.write(data.samples, data.rate)) this.port.postMessage({ type: "overflow" });
      }
      if (data?.type === "finish") this.ring.finish();
      if (data?.type === "cancel") {
        this.ring.cancel();
        this.report("cancelled");
      }
    };
  }

  private report(type: PlayerReport["type"]) {
    const { played, buffered } = this.ring.stats();
    this.sinceReport = 0;
    this.port.postMessage({ type, turn: this.turn, played, buffered, writes: this.writes } satisfies PlayerReport);
  }

  process(_inputs: Float32Array[][], outputs: Float32Array[][]): boolean {
    const channel = outputs[0]?.[0];
    if (!channel) return true;
    this.ring.process(channel);
    for (let c = 1; c < outputs[0].length; c++) outputs[0][c].set(channel);

    const { underruns } = this.ring.stats();
    if (underruns !== this.underruns) {
      this.underruns = underruns;
      this.port.postMessage({ type: "underrun", count: underruns });
    }
    const idle = this.ring.idle();
    if (idle !== this.idle) {
      this.idle = idle;
      if (idle) this.report("idle");
    }
    this.sinceReport += channel.length;
    if (this.turn !== null && !idle && this.sinceReport >= REPORT_SECONDS * sampleRate) this.report("progress");
    return true;
  }
}

registerProcessor(PLAYER_PROCESSOR, VoicePlayerProcessor);
