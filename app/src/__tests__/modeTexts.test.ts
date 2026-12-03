import { afterEach, describe, expect, it, vi } from "vitest";
import { translations } from "../translations";

/** The permission modes as each system describes them: macOS has no command sandbox, so no text there may claim one. */

const SANDBOX_WORDS = /sandbox|bac à sable|aislad|изол|песочниц|\bVM\b/i;

async function modeTextsOn(userAgent: string) {
  vi.resetModules();
  vi.stubGlobal("navigator", { userAgent });
  const { PERMISSION_MODES, YOLO_CONFIRM } = await import("../app/modes");
  return [...PERMISSION_MODES.map((mode) => mode.hint), YOLO_CONFIRM];
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

describe("permission mode texts", () => {
  it("on macOS claim no sandbox, in every language", async () => {
    const keys = await modeTextsOn("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)");
    for (const [language, table] of Object.entries(translations)) {
      for (const key of keys) {
        expect(table[key], `${language} ${key}`).toBeTruthy();
        expect(table[key], `${language} ${key}`).not.toMatch(SANDBOX_WORDS);
      }
    }
  });

  it.each([
    ["Linux", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)"],
    ["Windows", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Edg/131.0"],
  ])("on %s keep naming the sandbox", async (_system, userAgent) => {
    const keys = await modeTextsOn(userAgent);
    expect(keys).toContain("permissionTurboHint");
    expect(translations.en.permissionTurboHint).toMatch(/sandbox/);
  });
});
