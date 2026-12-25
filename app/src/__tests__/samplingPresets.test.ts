import { describe, expect, it } from "vitest";
import { presetIdOf, sanitizePresets, samplingFor, setPendingPreset, takePendingPreset } from "../ai/sampling";
import type { ChatSession } from "../types";

describe("sampling presets", () => {
  it("drops unreadable presets and out of range values", () => {
    const stored = [{ id: "a", name: "Calm", temperature: 0.2, top_p: 4, top_k: 1.5, seed: 7 }, { name: "no id" }, null];
    expect(sanitizePresets(stored)).toEqual([{ id: "a", name: "Calm", temperature: 0.2, seed: 7 }]);
    expect(sanitizePresets("nope")).toEqual([]);
  });

  it("turns a chat's preset into request fields only when it sets something", () => {
    const presets = [{ id: "a", name: "Calm", temperature: 0 }, { id: "b", name: "Empty" }];
    expect(samplingFor(presets, "a")).toEqual({ temperature: 0 });
    expect(samplingFor(presets, "b")).toBeUndefined();
    expect(samplingFor(presets, "gone")).toBeUndefined();
    expect(samplingFor(undefined, "a")).toBeUndefined();
  });

  it("keeps a pick made before the first message until the chat saves it", () => {
    setPendingPreset("new", "a");
    expect(presetIdOf("new", undefined)).toBe("a");
    expect(takePendingPreset("new")).toEqual({ preset: "a" });
    expect(presetIdOf("new", undefined)).toBeUndefined();
    expect(presetIdOf("new", { generation: { preset: "b" } } as ChatSession)).toBe("b");
  });
});
