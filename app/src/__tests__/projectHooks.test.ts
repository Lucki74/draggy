// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { loadProjectHooks, PROJECT_HOOKS_PATH, trustForTask, turnProjectHooks } from "../agent/projectHooks";
import { hookFileDigest } from "../agent/hooks";

const CONFIG = JSON.stringify({ hooks: { PreToolUse: [{ matcher: "write_file", command: "node check.js" }] } });

function fakeFiles(text: string | null) {
  (window as unknown as { draggy: unknown }).draggy = {
    files: {
      read: async (_workspace: string, path: string) =>
        text === null || path !== PROJECT_HOOKS_PATH ? { success: false } : { success: true, text },
    },
  };
}

afterEach(() => {
  delete (window as unknown as { draggy?: unknown }).draggy;
});

describe("project hooks", () => {
  it("reads nothing when the project has no hooks file", async () => {
    fakeFiles(null);
    const loaded = await loadProjectHooks("/p", undefined);
    expect(loaded).toMatchObject({ digest: null, entries: [], trusted: false });
  });

  it("is trusted only when the digest matches the trusted one", async () => {
    fakeFiles(CONFIG);
    const digest = await hookFileDigest(CONFIG);
    const trusted = await loadProjectHooks("/p", digest);
    expect(trusted.trusted).toBe(true);
    expect(trusted.entries[0]).toMatchObject({ event: "PreToolUse", command: "node check.js" });

    const untrusted = await loadProjectHooks("/p", undefined);
    expect(untrusted.trusted).toBe(false);
    expect(untrusted.entries.length).toBe(1);
  });

  it("runs a project's trusted hooks in a task made from it, but not a copy with other text", async () => {
    const digest = await hookFileDigest(CONFIG);
    const trust = trustForTask({ p: digest }, "p", "wt-1");
    fakeFiles(CONFIG);
    expect(await turnProjectHooks("wt-1", trust["wt-1"])).toMatchObject({ entries: [{ command: "node check.js" }], untrusted: false });
    fakeFiles(CONFIG + " ");
    expect(await turnProjectHooks("wt-1", trust["wt-1"])).toMatchObject({ entries: [], untrusted: true });
    expect(trustForTask({ other: digest }, "p", "wt-1")).toEqual({ other: digest });
  });

  it("stops trusting a file that changed since it was trusted", async () => {
    fakeFiles(CONFIG + " ");
    const oldDigest = await hookFileDigest(CONFIG);
    expect((await loadProjectHooks("/p", oldDigest)).trusted).toBe(false);
  });

  it("reports invalid JSON and runs nothing", async () => {
    fakeFiles("{ not json");
    const loaded = await loadProjectHooks("/p", undefined);
    expect(loaded.entries).toEqual([]);
    expect(loaded.errors).toEqual([expect.stringContaining("JSON")]);
    expect(loaded.trusted).toBe(false);
  });

  it("calls a file unreadable only where the user trusted hooks before, so a cloned project cannot block", async () => {
    const digest = await hookFileDigest(CONFIG);
    for (const [text, error] of [
      ["{ not json", expect.stringContaining("JSON")],
      ["[]", "the file is not a JSON object"],
      ['{ "hooks": [] }', '"hooks" is not an object'],
    ] as const) {
      fakeFiles(text);
      expect((await loadProjectHooks("/p", digest)).unreadable, text).toEqual(error);
      expect((await loadProjectHooks("/p", undefined)).unreadable, text).toBeNull();
    }
    fakeFiles(CONFIG + " ");
    expect((await loadProjectHooks("/p", digest)).unreadable).toBeNull();
    fakeFiles(null);
    expect((await loadProjectHooks("/p", digest)).unreadable).toBeNull();
  });
});
