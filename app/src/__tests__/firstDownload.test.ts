// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { act, renderHook, waitFor } from "@testing-library/react";
import { useFirstDownload } from "../onboarding/useFirstDownload";

/** A bridge whose downloads wait until the test lets them finish, one per file. */
function bridge({ engineReady = true, installs = true } = {}) {
  let hasBinary = engineReady;
  const pending = new Map<string, (result: { success: boolean }) => void>();
  const order: string[] = [];
  const listeners = new Set<(progress: Record<string, unknown>) => void>();
  const api = {
    resolveModelUrl: vi.fn(async (reference: string) => {
      const filename = `${reference.split("/")[1].replace(":", "-")}.gguf`;
      return { url: `https://huggingface.co/${filename}`, filename, size: 1000 };
    }),
    gguf: {
      status: vi.fn(async () => ({ hasBinary, ready: hasBinary })),
      setupEngine: vi.fn(async () => {
        order.push("setupEngine");
        if (installs) hasBinary = true;
        return { success: installs };
      }),
      onProgress: vi.fn((callback: (progress: Record<string, unknown>) => void) => {
        listeners.add(callback);
        return () => listeners.delete(callback);
      }),
      downloadModel: vi.fn(({ filename }: { filename: string }) => {
        order.push(`download ${filename}`);
        return new Promise<{ success: boolean }>((resolve) => pending.set(filename, resolve));
      }),
      cancelDownload: vi.fn(async (filename: string) => {
        order.push(`cancel ${filename}`);
        pending.get(filename)?.({ success: false });
        return { success: true };
      }),
      deleteModel: vi.fn(async () => true),
    },
  };
  (window as unknown as { draggy: unknown }).draggy = api;
  const progress = (event: Record<string, unknown>) => listeners.forEach((listener) => listener(event));
  return { api, pending, order, progress, finish: (filename: string) => pending.get(filename)?.({ success: true }) };
}

afterEach(() => {
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("the setup's downloads", () => {
  it("does nothing until a model is chosen", async () => {
    const { api } = bridge();
    renderHook(() => useFirstDownload(window.draggy));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(api.gguf.status).not.toHaveBeenCalled();
    expect(api.gguf.setupEngine).not.toHaveBeenCalled();
    expect(api.gguf.downloadModel).not.toHaveBeenCalled();
  });

  it("sets up a missing engine and downloads the chosen model together", async () => {
    const { api, finish } = bridge({ engineReady: false });
    const { result } = renderHook(() => useFirstDownload(window.draggy));

    act(() => result.current.chooseModel("org/Model-GGUF:Q4"));
    await waitFor(() => expect(api.gguf.downloadModel).toHaveBeenCalled());
    expect(api.gguf.setupEngine).toHaveBeenCalledTimes(1);

    act(() => finish("Model-GGUF-Q4.gguf"));
    await waitFor(() => expect(result.current.model.phase).toBe("done"));
    expect(result.current.model.filename).toBe("Model-GGUF-Q4.gguf");
    await waitFor(() => expect(result.current.engine.phase).toBe("done"));
  });

  it("cancels a different running download before starting the new one", async () => {
    const { api, order } = bridge();
    const { result } = renderHook(() => useFirstDownload(window.draggy));

    act(() => result.current.chooseModel("org/First-GGUF:Q4"));
    await waitFor(() => expect(order).toContain("download First-GGUF-Q4.gguf"));
    act(() => result.current.chooseModel("org/Second-GGUF:Q4"));
    await waitFor(() => expect(order).toContain("download Second-GGUF-Q4.gguf"));

    expect(order.indexOf("cancel First-GGUF-Q4.gguf")).toBeGreaterThan(-1);
    expect(order.indexOf("cancel First-GGUF-Q4.gguf")).toBeLessThan(order.indexOf("download Second-GGUF-Q4.gguf"));
    expect(result.current.model.reference).toBe("org/Second-GGUF:Q4");
    expect(api.gguf.downloadModel).toHaveBeenCalledTimes(2);
  });

  it("leaves the same choice alone", async () => {
    const { api } = bridge();
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Same-GGUF:Q4"));
    await waitFor(() => expect(api.gguf.downloadModel).toHaveBeenCalledTimes(1));
    act(() => result.current.chooseModel("org/Same-GGUF:Q4"));
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(api.gguf.downloadModel).toHaveBeenCalledTimes(1);
    expect(api.gguf.cancelDownload).not.toHaveBeenCalled();
  });

  it("adopts an installed model without downloading anything", async () => {
    const { api } = bridge();
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("installed", "mine.gguf"));
    expect(result.current.model).toMatchObject({ phase: "done", filename: "mine.gguf" });
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(api.gguf.downloadModel).not.toHaveBeenCalled();
  });

  it("reports a failed download and tries again on retry", async () => {
    const { api, pending } = bridge();
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Flaky-GGUF:Q4"));
    await waitFor(() => expect(pending.has("Flaky-GGUF-Q4.gguf")).toBe(true));

    act(() => pending.get("Flaky-GGUF-Q4.gguf")?.({ success: false }));
    await waitFor(() => expect(result.current.model.phase).toBe("error"));

    act(() => result.current.retry());
    await waitFor(() => expect(api.gguf.downloadModel).toHaveBeenCalledTimes(2));
  });

  it("says the engine is missing when setup leaves it missing", async () => {
    bridge({ engineReady: false, installs: false });
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Model-GGUF:Q4"));
    await waitFor(() => expect(result.current.engine).toMatchObject({ phase: "error", error: "missingGgufEngine" }));
  });
});

describe("the optional downloads", () => {
  it("waits for the model, then runs them one at a time", async () => {
    const { order, finish } = bridge();
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Main-GGUF:Q4"));
    act(() => {
      result.current.queueExtra("org/Voice-GGUF:Q4", "Voice");
      result.current.queueExtra("org/Embed-GGUF:Q8", "Library");
    });
    await waitFor(() => expect(order).toContain("download Main-GGUF-Q4.gguf"));
    await new Promise((resolve) => setTimeout(resolve, 30));
    expect(order.filter((entry) => entry.startsWith("download"))).toEqual(["download Main-GGUF-Q4.gguf"]);

    act(() => finish("Main-GGUF-Q4.gguf"));
    await waitFor(() => expect(order).toContain("download Voice-GGUF-Q4.gguf"));
    expect(order).not.toContain("download Embed-GGUF-Q8.gguf");

    act(() => finish("Voice-GGUF-Q4.gguf"));
    await waitFor(() => expect(order).toContain("download Embed-GGUF-Q8.gguf"));
    act(() => finish("Embed-GGUF-Q8.gguf"));
    await waitFor(() => expect(result.current.extras.map((extra) => extra.phase)).toEqual(["done", "done"]));
  });

  it("runs them with the engine alone on a provider's path, cancelling a model chosen before", async () => {
    const { api, order } = bridge({ engineReady: false });
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Main-GGUF:Q4"));
    await waitFor(() => expect(order).toContain("download Main-GGUF-Q4.gguf"));

    act(() => result.current.withoutModel());
    act(() => result.current.queueExtra("org/Embed-GGUF:Q8", "Library"));
    await waitFor(() => expect(order).toContain("download Embed-GGUF-Q8.gguf"));
    expect(api.gguf.cancelDownload).toHaveBeenCalledWith("Main-GGUF-Q4.gguf");
    expect(api.gguf.setupEngine).toHaveBeenCalledTimes(1);
    expect(result.current.model.phase).toBe("idle");
    expect(result.current.modelless).toBe(true);
  });

  it("stops an extra that is dropped, removing what it wrote", async () => {
    const { api, order, finish } = bridge();
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Main-GGUF:Q4"));
    act(() => result.current.queueExtra("org/Voice-GGUF:Q4", "Voice"));
    await waitFor(() => expect(order).toContain("download Main-GGUF-Q4.gguf"));
    act(() => finish("Main-GGUF-Q4.gguf"));
    await waitFor(() => expect(order).toContain("download Voice-GGUF-Q4.gguf"));

    act(() => result.current.dropExtra("org/Voice-GGUF:Q4"));
    await waitFor(() => expect(api.gguf.cancelDownload).toHaveBeenCalledWith("Voice-GGUF-Q4.gguf"));
    expect(result.current.extras).toEqual([]);
  });

  it("fetches an image model into the image folder, not as a chat model", async () => {
    const { api, order, finish } = bridge();
    const sd = {
      onProgress: vi.fn(() => () => {}),
      cancelDownload: vi.fn(async () => true),
      downloadRepo: vi.fn(async () => ({ success: true })),
    };
    (api as unknown as { sd: typeof sd }).sd = sd;
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Main-GGUF:Q4"));
    act(() => result.current.queueExtra("org/Image-GGUF:Q4_K_M", "Image", "image"));
    await waitFor(() => expect(order).toContain("download Main-GGUF-Q4.gguf"));
    expect(sd.downloadRepo).not.toHaveBeenCalled();

    act(() => finish("Main-GGUF-Q4.gguf"));
    await waitFor(() => expect(result.current.extras[0]?.phase).toBe("done"));
    expect(sd.downloadRepo).toHaveBeenCalledWith("org/Image-GGUF:Q4_K_M");
    expect(order).not.toContain("download Image-GGUF-Q4_K_M.gguf");
  });
});

describe("an engine install the main process began for a local model", () => {
  it("is followed from its progress to its end without starting anything", async () => {
    const { api, progress } = bridge({ engineReady: false });
    const { result } = renderHook(() => useFirstDownload(window.draggy));

    act(() => progress({ label: "AI Engine", phase: "downloading", percent: 40 }));
    expect(result.current.engine).toEqual({ phase: "running", percent: 40 });
    act(() => progress({ label: "AI Engine", phase: "done", percent: 100 }));
    expect(result.current.engine).toEqual({ phase: "done", percent: 100 });

    act(() => progress({ label: "AI Engine", phase: "downloading", percent: 10 }));
    act(() => progress({ label: "AI Engine", phase: "failed", percent: 100 }));
    // The chat that started the model says what went wrong; the bar only goes away.
    expect(result.current.engine).toEqual({ phase: "idle", percent: 0 });
    expect(api.gguf.status).not.toHaveBeenCalled();
    expect(api.gguf.setupEngine).not.toHaveBeenCalled();
  });

  it("leaves the setup's own install to its status check", async () => {
    const { api, progress } = bridge({ engineReady: false, installs: false });
    // Main ends every install with "done" or "failed" before the call itself answers.
    api.gguf.setupEngine.mockImplementation(async () => {
      progress({ label: "AI Engine", phase: "done", percent: 100 });
      return { success: false, cause: "unreachable" };
    });
    const { result } = renderHook(() => useFirstDownload(window.draggy));
    act(() => result.current.chooseModel("org/Model-GGUF:Q4"));

    await waitFor(() => expect(result.current.engine).toMatchObject({ phase: "error", error: "engineDownloadUnreachable" }));
  });
});
