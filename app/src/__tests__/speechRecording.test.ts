import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cutAtPauses, prepareSpeech, speechDownloadBytes, transcribeRecording, type RecordingProgress } from "../speech";

const RATE = 16000;
const asked: { language: string | null; samples: Float32Array }[] = [];
let samples: Float32Array;
let answers: { text: string; language: string | null }[];
const terminate = vi.fn();

/** Sound that never pauses, except in the second that starts at each of `pauses`. */
const speech = (seconds: number, pauses: number[] = []) =>
  new Float32Array(seconds * RATE).map((_, at) => (pauses.includes(Math.floor(at / RATE)) ? 0 : 0.5));

beforeEach(() => {
  asked.length = 0;
  terminate.mockClear();
  vi.stubGlobal("fetch", async () => new Response(null, { status: 200 }));
  vi.stubGlobal("window", globalThis);
  vi.stubGlobal("document", { baseURI: "http://localhost/" });
  vi.stubGlobal(
    "AudioContext",
    class {
      decodeAudioData = async () => ({ numberOfChannels: 1, getChannelData: () => samples });
      close = async () => {};
    },
  );
  vi.stubGlobal(
    "Worker",
    class {
      onmessage: (event: { data: unknown }) => void = () => {};
      terminate = terminate;
      postMessage(request: { type: string; id: number; language: string | null; samples: Float32Array }) {
        if (request.type === "transcribe") asked.push(request);
        const reply = request.type === "transcribe" ? { type: "result", ...answers.shift() } : { type: "ready" };
        queueMicrotask(() => this.onmessage({ data: { id: request.id, ...reply } }));
      }
    },
  );
});
afterEach(() => vi.unstubAllGlobals());

const write = (stop = new AbortController(), onProgress: (progress: RecordingProgress) => void = () => {}) =>
  transcribeRecording(new Blob(["x"]), onProgress, stop.signal);

describe("cutting a long recording", () => {
  it("cuts in the pause near the end of each piece and loses nothing", () => {
    const pieces = cutAtPauses(speech(60, [25, 50]));
    const ends = pieces.map((piece) => (piece.byteOffset / 4 + piece.length) / RATE);
    expect(ends).toHaveLength(3);
    expect(Math.floor(ends[0])).toBe(25);
    expect(Math.floor(ends[1])).toBe(50);
    expect(ends[2]).toBe(60);
    expect(pieces.reduce((sum, piece) => sum + piece.length, 0)).toBe(60 * RATE);
  });

  it("leaves a short one whole", () => {
    expect(cutAtPauses(speech(10))).toHaveLength(1);
  });
});

describe("the words of a recording", () => {
  it("are asked for in the language the first piece was heard in", async () => {
    samples = speech(40, [25]);
    answers = [
      { text: "acheter du lait", language: "fr" },
      { text: "et du pain", language: "fr" },
    ];
    const seen: RecordingProgress[] = [];
    expect(await write(undefined, (progress) => seen.push(progress))).toEqual({ words: "acheter du lait et du pain", seconds: 40 });
    expect(asked.map((request) => request.language)).toEqual([null, "fr"]);
    expect(seen.filter(({ stage }) => stage === "writing").map(({ percent }) => percent)).toEqual([0, 50]);
  });

  it("are not asked for where there is only silence", async () => {
    samples = new Float32Array(10 * RATE);
    expect(await write()).toEqual({ words: "", seconds: 10 });
    expect(asked).toEqual([]);
  });

  it("give the memory of speech recognition back after the last recording", async () => {
    samples = speech(2);
    answers = [{ text: "one", language: "en" }, { text: "two", language: "en" }];
    await Promise.all([write(), write()]);
    expect(terminate).toHaveBeenCalledTimes(1);
  });

  it("leave it loaded where dictation had it already", async () => {
    await prepareSpeech();
    samples = speech(2);
    answers = [{ text: "one", language: "en" }];
    await write();
    expect(terminate).not.toHaveBeenCalled();
  });

  it("stop coming when nobody waits any more", async () => {
    samples = speech(40, [25]);
    answers = [{ text: "one", language: "en" }];
    const stop = new AbortController();
    const writing = write(stop, ({ stage }) => stage === "writing" && stop.abort());
    await expect(writing).rejects.toThrow();
    expect(asked).toHaveLength(1);
  });
});

describe("downloading speech recognition for a recording", () => {
  it("says how much has come, and ends when it is stopped", async () => {
    vi.resetModules();
    vi.useFakeTimers();
    const fresh = await import("../speech");
    const terminate = vi.fn();
    vi.stubGlobal("Worker", class { terminate = terminate; postMessage() {} });
    const urls: string[] = [];
    vi.stubGlobal("fetch", async (url: string) => {
      urls.push(url);
      return url.endsWith("?stored") ? new Response(null, { status: 404 }) : new Response("20000000");
    });
    samples = speech(5);
    const stop = new AbortController();
    const seen: RecordingProgress[] = [];
    const writing = fresh.transcribeRecording(new Blob(["x"]), (progress) => seen.push(progress), stop.signal);
    const ended = expect(writing).rejects.toThrow();
    await vi.advanceTimersByTimeAsync(600);
    expect(seen).toEqual([{ stage: "loading", percent: 25 }]);
    stop.abort();
    await ended;
    expect(terminate).toHaveBeenCalledOnce();
    expect(urls.at(-1)).toMatch(/models\/onnx-community\/whisper-base\?stop$/);
    vi.useRealTimers();
  });
});

describe("what writing down words would download", () => {
  it.each([
    [true, 0],
    [false, 80e6],
  ])("with the model here: %s", async (here, bytes) => {
    const ask = vi.fn(async (_url: string) => new Response(null, { status: here ? 200 : 404 }));
    vi.stubGlobal("fetch", ask);
    expect(await speechDownloadBytes()).toBe(bytes);
    expect(ask.mock.calls[0][0]).toMatch(/onnx-community\/whisper-base\/resolve\/main\/onnx\/encoder_model_quantized\.onnx\?stored$/);
  });
});
