import { beforeEach, describe, expect, it, vi } from "vitest";

/** Commands carry a key that only the page has, so one sent from a frame is refused. */

const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));

const load = async () => (await import("../platform/page")).callAsPage;

beforeEach(() => {
  vi.resetModules();
  invoke.mockReset();
});

describe("the key of the page", () => {
  it("is asked for once, before the first command, however many start together", async () => {
    invoke.mockImplementation(async (command: string) => (command === "ipc_open" ? "key" : command));
    const callAsPage = await load();
    expect(await Promise.all([callAsPage("one", { a: 1 }), callAsPage("two")])).toEqual(["one", "two"]);
    await callAsPage("three");
    expect(invoke.mock.calls).toEqual([
      ["ipc_open"],
      ["one", { a: 1, page: "key" }],
      ["two", { page: "key" }],
      ["three", { page: "key" }],
    ]);
  });

  it("cannot be replaced by an argument", async () => {
    invoke.mockResolvedValue("key");
    const callAsPage = await load();
    await callAsPage("one", { page: "other" });
    expect(invoke).toHaveBeenLastCalledWith("one", { page: "key" });
  });

  it("is not needed for a command to be sent and answered with its own error", async () => {
    invoke.mockImplementation(async (command: string) => {
      throw new Error(`${command} refused`);
    });
    const callAsPage = await load();
    await expect(callAsPage("one")).rejects.toThrow("one refused");
  });
});
