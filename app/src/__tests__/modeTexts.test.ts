import { afterEach, describe, expect, it, vi } from "vitest";
import { translations } from "../translations";
import type { SandboxStatus } from "../types";

/** The permission modes as each system describes them: a Mac whose commands run on it, an Intel Mac or one without a
 * ready sandbox VM, has no command sandbox, so no text there may claim one. */

const SANDBOX_WORDS = /sandbox|bac à sable|aislad|изол|песочниц|\bVM\b/i;
const MAC = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)";

async function modeTextsOn(userAgent: string, status: SandboxStatus) {
  vi.resetModules();
  vi.stubGlobal("navigator", { userAgent });
  const { commandsOnTheMac, permissionModes, yoloConfirm } = await import("../app/modes");
  const onTheMac = commandsOnTheMac(status);
  return [...permissionModes(onTheMac).map((mode) => mode.hint), yoloConfirm(onTheMac)];
}

afterEach(() => {
  vi.unstubAllGlobals();
  vi.resetModules();
});

describe("permission mode texts", () => {
  it.each<[string, SandboxStatus]>([
    ["an Intel Mac", { state: "macos" }],
    ["a Mac before the sandbox is downloaded", { state: "missing", bytes: 1 }],
    ["a Mac that cannot run VMs", { state: "unavailable", reason: "noHypervisor" }],
    ["a Mac whose launcher macOS does not let start", { state: "unavailable", reason: "launcherBlocked" }],
    ["a Mac before its status arrives", { state: "loading" }],
  ])("on %s claim no sandbox, in every language", async (_mac, status) => {
    const keys = await modeTextsOn(MAC, status);
    for (const [language, table] of Object.entries(translations)) {
      for (const key of keys) {
        expect(table[key], `${language} ${key}`).toBeTruthy();
        expect(table[key], `${language} ${key}`).not.toMatch(SANDBOX_WORDS);
      }
    }
  });

  it.each([
    ["an Apple silicon Mac with the sandbox ready", MAC],
    ["Linux", "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 (KHTML, like Gecko)"],
    ["Windows", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Edg/131.0"],
  ])("on %s name the sandbox", async (_system, userAgent) => {
    const keys = await modeTextsOn(userAgent, { state: "ready" });
    expect(keys).toContain("permissionTurboHint");
    expect(translations.en.permissionTurboHint).toMatch(/sandbox/);
  });
});
