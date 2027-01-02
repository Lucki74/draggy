// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { pullModel } from "../llama";
import type { PullProgress } from "../llama";

type Handler = (progress: {
  phase: "downloading" | "done";
  completed: number;
  total: number;
  percent: number;
  label?: string;
}) => void;

function installBridge() {
  const handlers = new Set<Handler>();
  const downloads: { filename: string; hold?: boolean; finish: () => void; fail: () => void }[] = [];

  const gguf = {
    onProgress: (handler: Handler) => {
      handlers.add(handler);
      return () => handlers.delete(handler);
    },
    downloadModel: ({ filename, hold }: { filename: string; hold?: boolean }) =>
      new Promise((resolve) =>
        downloads.push({
          filename,
          hold,
          finish: () => resolve({ success: true, filename }),
          fail: () => resolve({ success: false }),
        }),
      ),
    cancelDownload: vi.fn(async (_filename: string) => ({ success: true })),
    installModel: vi.fn(async (_filenames: string[]) => ({ success: true })),
    deleteModel: vi.fn(async () => true),
  };
  (window as unknown as { draggy: unknown }).draggy = { gguf };

  const emit: Handler = (progress) => handlers.forEach((handler) => handler(progress));
  return { emit, downloads, deleteModel: gguf.deleteModel, cancelDownload: gguf.cancelDownload, installModel: gguf.installModel };
}

afterEach(() => {
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("pullModel with several downloads at once", () => {
  it("passes on only the progress that is about its own file", async () => {
    const { emit, downloads } = installBridge();
    const first: PullProgress[] = [];
    const second: PullProgress[] = [];

    const one = pullModel("https://host/one.gguf", (progress) => first.push(progress));
    const two = pullModel("https://host/two.gguf", (progress) => second.push(progress));

    emit({ phase: "downloading", completed: 10, total: 100, percent: 10, label: "one.gguf" });
    emit({ phase: "downloading", completed: 70, total: 100, percent: 70, label: "two.gguf" });

    expect(first.map((progress) => progress.percent)).toEqual([10]);
    expect(second.map((progress) => progress.percent)).toEqual([70]);

    downloads.forEach((download) => download.finish());
    await Promise.all([one, two]);
  });

  it("ignores the engine's own setup progress", async () => {
    const { emit, downloads } = installBridge();
    const seen: PullProgress[] = [];

    const pulling = pullModel("https://host/one.gguf", (progress) => seen.push(progress));
    emit({ phase: "downloading", completed: 5, total: 10, percent: 50, label: "AI Engine" });

    expect(seen).toHaveLength(0);
    downloads[0].finish();
    await pulling;
  });
});

describe("pullModel when the main process reports a cancel", () => {
  it("rejects as an abort, so the caller treats it as the user's own doing", async () => {
    installBridge();
    (window as unknown as { draggy: { gguf: Record<string, unknown> } }).draggy.gguf.downloadModel = async () => ({
      success: false,
      cancelled: true,
    });

    await expect(pullModel("https://host/one.gguf", () => undefined)).rejects.toMatchObject({ name: "AbortError" });
  });
});

describe("pullModel with a name it cannot resolve", () => {
  it("says it could not find the model instead of sending the name to the downloader as a URL", async () => {
    const { downloads } = installBridge();
    (window as unknown as { draggy: Record<string, unknown> }).draggy.resolveModelUrl = async () => null;

    await expect(pullModel("qwen3-embedding:0.6b", () => undefined)).rejects.toThrow(/qwen3-embedding:0\.6b/);
    expect(downloads).toHaveLength(0);
  });
});

describe("pullModel with a model split into parts", () => {
  const parts = [
    { url: "https://host/m-00001-of-00003.gguf", filename: "m-00001-of-00003.gguf", size: 100 },
    { url: "https://host/m-00002-of-00003.gguf", filename: "m-00002-of-00003.gguf", size: 100 },
    { url: "https://host/m-00003-of-00003.gguf", filename: "m-00003-of-00003.gguf", size: 100 },
  ];

  const resolveTo = () => {
    (window as unknown as { draggy: { resolveModelUrl: unknown } }).draggy.resolveModelUrl = async () => ({
      url: parts[0].url,
      filename: parts[0].filename,
      size: 300,
      parts,
    });
  };

  it("downloads every part in turn and reports one download", async () => {
    const { emit, downloads } = installBridge();
    resolveTo();
    const seen: PullProgress[] = [];

    const pulling = pullModel("acme/M-GGUF:Q4_K_M", (progress) => seen.push(progress));

    await vi.waitFor(() => expect(downloads).toHaveLength(1));
    emit({ phase: "downloading", completed: 50, total: 100, percent: 50, label: parts[0].filename });
    emit({ phase: "done", completed: 100, total: 100, percent: 100, label: parts[0].filename });
    downloads[0].finish();

    await vi.waitFor(() => expect(downloads).toHaveLength(2));
    expect(downloads[1].filename).toBe(parts[1].filename);
    emit({ phase: "downloading", completed: 100, total: 100, percent: 100, label: parts[1].filename });
    downloads[1].finish();

    await vi.waitFor(() => expect(downloads).toHaveLength(3));
    emit({ phase: "done", completed: 100, total: 100, percent: 100, label: parts[2].filename });
    downloads[2].finish();
    await pulling;

    expect(seen.map((progress) => [progress.completed, progress.total])).toEqual([
      [50, 300],
      [100, 300],
      [200, 300],
      [300, 300],
    ]);
    // Only the last part finishing finishes the model.
    expect(seen.map((progress) => progress.phase)).toEqual(["downloading", "downloading", "downloading", "done"]);
  });

  it("installs the parts together, and only once the last one is there", async () => {
    const { downloads, installModel } = installBridge();
    resolveTo();
    const pulling = pullModel("acme/M-GGUF:Q4_K_M", () => undefined);
    for (const index of [0, 1, 2]) {
      await vi.waitFor(() => expect(downloads).toHaveLength(index + 1));
      expect(downloads[index].hold).toBe(true);
      expect(installModel).not.toHaveBeenCalled();
      downloads[index].finish();
    }
    await pulling;
    expect(installModel).toHaveBeenCalledExactlyOnceWith(parts.map((part) => part.filename));
  });

  it("removes nothing when a later part fails", async () => {
    const { downloads, deleteModel, cancelDownload, installModel } = installBridge();
    resolveTo();

    const pulling = pullModel("acme/M-GGUF:Q4_K_M", () => undefined);
    const failed = expect(pulling).rejects.toThrow("Could not download m-00002-of-00003.gguf");

    await vi.waitFor(() => expect(downloads).toHaveLength(1));
    downloads[0].finish();
    await vi.waitFor(() => expect(downloads).toHaveLength(2));
    downloads[1].fail();

    await failed;
    expect(downloads).toHaveLength(2);
    expect(deleteModel).not.toHaveBeenCalled();
    expect(cancelDownload).not.toHaveBeenCalled();
    expect(installModel).not.toHaveBeenCalled();
  });

  it("clears every part it downloaded on the user's own cancel, and never deletes the installed model", async () => {
    const { downloads, deleteModel, cancelDownload } = installBridge();
    resolveTo();
    const controller = new AbortController();
    const pulling = pullModel("acme/M-GGUF:Q4_K_M", () => undefined, controller.signal);
    const aborted = expect(pulling).rejects.toMatchObject({ name: "AbortError" });

    await vi.waitFor(() => expect(downloads).toHaveLength(1));
    downloads[0].finish();
    await vi.waitFor(() => expect(downloads).toHaveLength(2));
    controller.abort();

    await aborted;
    expect(cancelDownload.mock.calls.map(([name]) => name)).toEqual(parts.map((part) => part.filename));
    expect(deleteModel).not.toHaveBeenCalled();
  });

  it("does not count a part that was already complete as speed", async () => {
    const { emit, downloads } = installBridge();
    resolveTo();
    const seen: PullProgress[] = [];
    const pulling = pullModel("acme/M-GGUF:Q4_K_M", (progress) => seen.push(progress));
    for (const index of [0, 1]) {
      await vi.waitFor(() => expect(downloads).toHaveLength(index + 1));
      emit({ phase: "done", completed: 100, total: 100, percent: 100, label: parts[index].filename });
      downloads[index].finish();
    }
    expect(seen.map((progress) => progress.phase)).toEqual(["preparing", "preparing"]);
    expect(seen.at(-1)).toMatchObject({ completed: 200, total: 300 });

    await vi.waitFor(() => expect(downloads).toHaveLength(3));
    vi.useFakeTimers();
    try {
      emit({ phase: "downloading", completed: 10, total: 100, percent: 10, label: parts[2].filename });
      vi.advanceTimersByTime(1000);
      emit({ phase: "downloading", completed: 20, total: 100, percent: 20, label: parts[2].filename });
      expect(seen.at(-1)).toMatchObject({ phase: "downloading", completed: 220, remainingSeconds: 8 });
    } finally {
      vi.useRealTimers();
    }
    downloads[2].finish();
    await pulling;
  });
});

describe("pullModel progress for parts with unknown or wrong sizes", () => {
  const unsized = [
    { url: "https://host/a-00001-of-00002.gguf", filename: "a-00001-of-00002.gguf" },
    { url: "https://host/a-00002-of-00002.gguf", filename: "a-00002-of-00002.gguf" },
  ];

  it("still reports a total and a percent when the parts carry no size", async () => {
    const { emit, downloads } = installBridge();
    (window as unknown as { draggy: { resolveModelUrl: unknown } }).draggy.resolveModelUrl = async () => ({
      url: unsized[0].url,
      filename: unsized[0].filename,
      parts: unsized,
    });
    const seen: PullProgress[] = [];
    const pulling = pullModel("acme/A-GGUF:Q4_K_M", (progress) => seen.push(progress));

    await vi.waitFor(() => expect(downloads).toHaveLength(1));
    emit({ phase: "downloading", completed: 500, total: 1000, percent: 50, label: unsized[0].filename });
    // The second part is guessed to be as big as the first, so half of the first part is a quarter of the model.
    expect(seen.at(-1)).toMatchObject({ completed: 500, total: 2000, percent: 25 });
    emit({ phase: "done", completed: 1000, total: 1000, percent: 100, label: unsized[0].filename });
    downloads[0].finish();

    await vi.waitFor(() => expect(downloads).toHaveLength(2));
    emit({ phase: "downloading", completed: 600, total: 1200, percent: 50, label: unsized[1].filename });
    // The server's own figure replaces the guess: 1000 + 600 of 1000 + 1200.
    expect(seen.at(-1)).toMatchObject({ completed: 1600, total: 2200 });
    emit({ phase: "done", completed: 1200, total: 1200, percent: 100, label: unsized[1].filename });
    downloads[1].finish();
    await pulling;
    expect(seen.at(-1)).toMatchObject({ phase: "done", completed: 2200, total: 2200, percent: 100 });
  });

  it("does not count bytes a resumed download already had as speed", async () => {
    const { emit, downloads } = installBridge();
    (window as unknown as { draggy: { resolveModelUrl: unknown } }).draggy.resolveModelUrl = async () => ({
      url: unsized[0].url,
      filename: unsized[0].filename,
      parts: unsized.map((part) => ({ ...part, size: 1000 })),
    });
    vi.useFakeTimers();
    try {
      const seen: PullProgress[] = [];
      const pulling = pullModel("acme/A-GGUF:Q4_K_M", (progress) => seen.push(progress));
      await vi.waitFor(() => expect(downloads).toHaveLength(1));

      emit({ phase: "downloading", completed: 900, total: 1000, percent: 90, label: unsized[0].filename });
      vi.advanceTimersByTime(1000);
      emit({ phase: "downloading", completed: 950, total: 1000, percent: 95, label: unsized[0].filename });
      // 50 bytes in one second leaves 1050 bytes, about 21 seconds; counting the first 900 would say 2.
      expect(seen.at(-1)?.remainingSeconds).toBe(21);

      downloads[0].finish();
      await vi.waitFor(() => expect(downloads).toHaveLength(2));
      downloads[1].finish();
      await pulling;
    } finally {
      vi.useRealTimers();
    }
  });
});
