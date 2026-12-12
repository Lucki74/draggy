import { describe, expect, it } from "vitest";
import { withoutRetiredSettings } from "../app/useWorkspaces";

describe("withoutRetiredSettings", () => {
  it("drops the old lintLoop key and keeps the rest", () => {
    const saved = { lintLoop: { enabled: true, confirmed: [] }, planReturn: "code" } as Record<string, unknown>;
    expect(withoutRetiredSettings(saved)).toEqual({ planReturn: "code" });
  });

  it("leaves settings without it alone", () => {
    const settings = { planReturn: "code" };
    expect(withoutRetiredSettings(settings)).toBe(settings);
    expect(withoutRetiredSettings(undefined)).toBeUndefined();
  });
});
