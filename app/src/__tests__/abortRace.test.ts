import { describe, expect, it, vi } from "vitest";
import { raceAbort } from "../agent/abortRace";

describe("raceAbort", () => {
  it("returns the work when it finishes first, and leaves no listener behind", async () => {
    const controller = new AbortController();
    let added = 0;
    let removed = 0;
    const add = controller.signal.addEventListener.bind(controller.signal);
    const remove = controller.signal.removeEventListener.bind(controller.signal);
    controller.signal.addEventListener = ((...args: Parameters<typeof add>) => {
      added++;
      return add(...args);
    }) as typeof add;
    controller.signal.removeEventListener = ((...args: Parameters<typeof remove>) => {
      removed++;
      return remove(...args);
    }) as typeof remove;

    expect(await raceAbort(controller.signal, async () => "done", "cancelled")).toBe("done");
    expect(added).toBe(1);
    expect(removed).toBe(1);
  });

  it("answers cancelled when the signal fires first", async () => {
    const controller = new AbortController();
    const pending = raceAbort(controller.signal, () => new Promise<string>(() => {}), "cancelled");
    controller.abort();
    expect(await pending).toBe("cancelled");
  });

  it("starts nothing for a signal already fired", async () => {
    const controller = new AbortController();
    controller.abort();
    const start = vi.fn(async () => "done");
    expect(await raceAbort(controller.signal, start, "cancelled")).toBe("cancelled");
    expect(start).not.toHaveBeenCalled();
  });

  it("answers cancelled when the signal fires while the work starts", async () => {
    const controller = new AbortController();
    const start = async () => {
      controller.abort();
      return "done";
    };
    expect(await raceAbort(controller.signal, start, "cancelled")).toBe("cancelled");
  });

  it("passes a rejection through", async () => {
    const controller = new AbortController();
    await expect(raceAbort(controller.signal, () => Promise.reject(new Error("boom")), "x")).rejects.toThrow("boom");
  });
});
