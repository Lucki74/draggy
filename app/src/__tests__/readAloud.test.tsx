// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AudioTooLong, encodeWav, speechFragments, synthesizeWav, toBase64 } from "../voice/readAloud";
import { SpeechActions, type SpeechSettings } from "../chat/SpeechActions";
import CreatedFiles from "../CreatedFiles";
import { defaultSettings } from "../app/settings";

const settings: SpeechSettings = { language: "en", voiceEngine: "system", voiceName: "", neuralVoice: "F1", voiceRate: 1 };

/** Stands in for the synthesis worker: ready on init, a tone for each fragment. */
function fakeWorker(fail = false) {
  const worker = {
    onmessage: null as ((event: { data: unknown }) => void) | null,
    onerror: null,
    terminate: vi.fn(),
    postMessage(message: { type: string }) {
      const reply =
        message.type === "init"
          ? { type: "ready" }
          : fail
            ? { type: "error", message: "boom" }
            : { type: "audio", sampleRate: 44100, samples: new Float32Array(4410).fill(0.2).buffer };
      queueMicrotask(() => worker.onmessage?.({ data: reply }));
    },
  };
  return worker;
}

const options = { voice: "F1", language: "en", rate: 1 };

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

describe("speechFragments", () => {
  it("leaves code and markup out of what is said", () => {
    const said = speechFragments("## Title\n\n**Bold** words.\n```js\nconst secret = 1;\n```\nDone.", "en")
      .map((fragment) => fragment.text)
      .join(" ");
    expect(said).toContain("Bold words");
    expect(said).toContain("Done");
    expect(said).not.toMatch(/secret|[#*`]/);
  });

  it("reads an HTML document as its text", () => {
    const said = speechFragments("<html><style>p{color:red}</style><p>Hello there.</p></html>", "en");
    expect(said.map((fragment) => fragment.text).join(" ")).toBe("Hello there.");
  });
});

describe("audio file", () => {
  it("stops once the file is too large to hand over", async () => {
    const worker = fakeWorker();
    const made = synthesizeWav(
      speechFragments("One sentence here.", "en"),
      { ...options, maxBytes: 100, signal: new AbortController().signal },
      () => worker as unknown as Worker,
    );
    await expect(made).rejects.toBeInstanceOf(AudioTooLong);
    expect(worker.terminate).toHaveBeenCalled();
  });

  it("writes a mono 16-bit WAV", () => {
    const wav = encodeWav([new Float32Array([0, 1, -2])], 22050);
    const view = new DataView(wav.buffer);
    expect(String.fromCharCode(...wav.subarray(0, 4))).toBe("RIFF");
    expect(view.getUint32(24, true)).toBe(22050);
    expect(view.getUint32(40, true)).toBe(6);
    expect([view.getInt16(46, true), view.getInt16(48, true)]).toEqual([32767, -32767]);
    expect(atob(toBase64(wav))).toHaveLength(wav.length);
  });

  it("joins every fragment at half the model's rate", async () => {
    const worker = fakeWorker();
    const onProgress = vi.fn();
    const wav = await synthesizeWav(
      [
        { text: "One.", boundary: "sentence" },
        { text: "Two.", boundary: "final" },
      ],
      { ...options, signal: new AbortController().signal, onProgress },
      () => worker as unknown as Worker,
    );
    expect(new DataView(wav.buffer).getUint32(24, true)).toBe(22050);
    expect(wav.length).toBeGreaterThan(44 + 2 * 2205);
    expect(onProgress).toHaveBeenLastCalledWith(100);
    expect(worker.terminate).toHaveBeenCalled();
  });

  it("rejects and drops the worker on a failure or a cancel", async () => {
    for (const cancel of [false, true]) {
      const worker = fakeWorker(!cancel);
      const controller = new AbortController();
      if (cancel) controller.abort();
      await expect(
        synthesizeWav([{ text: "One.", boundary: "final" }], { ...options, signal: controller.signal }, () => worker as unknown as Worker),
      ).rejects.toThrow();
      expect(worker.terminate).toHaveBeenCalled();
    }
  });
});

describe("SpeechActions", () => {
  it("reads with the system voice and stops on a second press", async () => {
    const speech = { speak: vi.fn(), cancel: vi.fn(), getVoices: () => [], resume: vi.fn(), pause: vi.fn(), speaking: false };
    vi.stubGlobal("speechSynthesis", speech);
    vi.stubGlobal(
      "SpeechSynthesisUtterance",
      class {
        text: string;
        constructor(text: string) {
          this.text = text;
        }
      },
    );
    render(<SpeechActions text="Hello there." settings={settings} t={(key) => key} />);
    fireEvent.click(screen.getByRole("button", { name: "readAloud" }));
    await waitFor(() => expect(speech.speak).toHaveBeenCalled());
    fireEvent.click(screen.getByRole("button", { name: "stopReading" }));
    expect(speech.cancel).toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "readAloud" })).toBeTruthy();
  });

  it.each(["readAloud", "saveAudio"])("asks before %s downloads the natural voice", async (button) => {
    const fetched = vi.fn(async (_url: string) => ({ ok: false }));
    vi.stubGlobal("fetch", fetched);
    vi.stubGlobal("Worker", vi.fn());
    render(<SpeechActions text="Hello there." settings={{ ...settings, voiceEngine: "neural" }} t={(key) => key} />);
    fireEvent.click(screen.getByRole("button", { name: button }));
    await waitFor(() => expect(screen.getByRole("dialog")).toBeTruthy());
    expect(fetched.mock.calls.every(([url]) => url.endsWith("?stored"))).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "cancel" }));
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(Worker).not.toHaveBeenCalled();
  });

  it("offers no audio file for a language the natural voice lacks", () => {
    render(<SpeechActions text="Hallo." settings={{ ...settings, language: "de" as SpeechSettings["language"] }} t={(key) => key} />);
    expect(screen.queryByRole("button", { name: "saveAudio" })).toBeNull();
  });
});

describe("created files", () => {
  const open = async (extension: string, outcome: object, readDocument = vi.fn()) => {
    const name = `notes.${extension}`;
    vi.stubGlobal("draggy", {
      listCreatedFiles: async () => ({
        success: true,
        files: [{ name, path: `/created/${name}`, size: 20, modified: Date.now(), extension }],
      }),
      readCreatedFile: async () => ({ success: true, truncated: false, ...outcome }),
      readDocument,
    });
    render(<CreatedFiles settings={defaultSettings} />);
    fireEvent.click(await screen.findByText(name));
    return readDocument;
  };

  it("reads a Word file as its extracted text", async () => {
    const readDocument = await open(
      "docx",
      { text: "PK", binary: true, data: btoa("PK") },
      vi.fn(async () => ({ success: true, text: "Hello from Word." })),
    );
    expect(await screen.findByRole("button", { name: "Save as audio" })).toBeTruthy();
    expect(readDocument).toHaveBeenCalledWith("notes.docx", expect.any(Uint8Array));
  });

  it("offers nothing for the raw bytes of a PDF", async () => {
    await open("pdf", { text: "%PDF-1.7 obj", binary: false });
    expect(await screen.findByText(/%PDF/)).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Save as audio" })).toBeNull();
  });
});
