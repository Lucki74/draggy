import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { MEMORY_TOOLS } from "../tools/memory";
import { USER_MEMORY_DB_KEY, projectMemoryDbKey, serialized, type Memory } from "../project/autoMemory";
import { memoryChannel } from "./helpers/memoryChannel";

const tool = MEMORY_TOOLS[0];
const rows = new Map<string, string>();

function ctx(extra: Record<string, unknown> = {}) {
  return {
    environment: {},
    permissionMode: "default",
    workspaceId: "ws1",
    projectRoot: "/repo",
    chatId: "chat-7",
    pushStep: () => undefined,
    newId: () => "s1",
    t: (key: string) => key,
    ...extra,
  } as never;
}

const stored = (key: string): Memory[] => JSON.parse(rows.get(key) ?? "[]");

beforeEach(() => {
  rows.clear();
  vi.stubGlobal("localStorage", { getItem: () => null, setItem: () => undefined });
  vi.stubGlobal("window", {
    draggy: {
      db: {
        get: async (key: string) => ({ success: true, value: rows.get(key) ?? null }),
      },
        memory: memoryChannel(rows),
    },
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const ADD = { scope: "user", action: "add", title: "Plays jazz guitar", text: "Ten years, learning bebop.", topic: "Music" };

describe("save_memory run", () => {
  it("shows a saved memory as a memory step with its title", async () => {
    const steps: { type: string; content: string }[] = [];
    await tool.run(ADD, ctx({ pushStep: (step: { type: string; content: string }) => steps.push(step) }));
    expect(steps.map((step) => step.type)).toEqual(["memory"]);
    expect(steps[0].content).toContain("Plays jazz guitar");
  });

  it("stores a titled page with its topic in the database", async () => {
    const result = String(await tool.run(ADD, ctx()));
    expect(result).toMatch(/Settings, Memory/);
    const [page] = stored(USER_MEMORY_DB_KEY);
    expect(page).toMatchObject({ id: "m1", title: "Plays jazz guitar", topic: "music" });
    expect(page.updated).toBeGreaterThan(0);
  });

  it("refuses writes in plan mode", async () => {
    const result = await tool.run(ADD, ctx({ permissionMode: "plan" }));
    expect(String(result)).toMatch(/Plan mode/);
    expect(rows.size).toBe(0);
  });

  it("rejects an unknown scope", async () => {
    expect(String(await tool.run({ ...ADD, scope: "team" }, ctx()))).toMatch(/Scope must be/);
  });

  it("needs an open folder for project memories", async () => {
    const result = await tool.run({ ...ADD, scope: "project" }, ctx({ workspaceId: undefined, projectRoot: undefined }));
    expect(String(result)).toMatch(/need an open folder/);
  });

  it("saves project memories without a topic", async () => {
    await tool.run({ ...ADD, scope: "project", title: "Uses pnpm", text: "Not npm." }, ctx());
    const [page] = stored(projectMemoryDbKey("ws1"));
    expect(page.title).toBe("Uses pnpm");
    expect(page.topic).toBeUndefined();
  });

  it("refuses a secret and says why", async () => {
    const result = String(await tool.run({ ...ADD, text: "key sk-abcdefghijklmnopqrstuvwxyz0123456789" }, ctx()));
    expect(result).toMatch(/secret/);
    expect(rows.size).toBe(0);
  });

  it("replaces and removes by id and lists every memory", async () => {
    await tool.run(ADD, ctx());
    await tool.run({ scope: "user", action: "replace", id: "m1", text: "Twelve years now." }, ctx());
    expect(stored(USER_MEMORY_DB_KEY)[0]).toMatchObject({ title: "Plays jazz guitar", body: "Twelve years now." });
    expect(String(await tool.run({ scope: "user", action: "list" }, ctx()))).toContain("[m1]");
    await tool.run({ scope: "user", action: "remove", id: "m1" }, ctx());
    expect(stored(USER_MEMORY_DB_KEY)).toEqual([]);
  });

  it("asks for an id when replacing without one", async () => {
    expect(String(await tool.run({ scope: "user", action: "replace" }, ctx()))).toMatch(/with an id/);
  });
});

describe("save_memory description", () => {
  it("gives no made-up fact that a small model could save as the user's", () => {
    const example = JSON.parse(tool.usage ?? "");
    expect(example.title).toMatch(/^<.*>$/);
    expect(example.text).toMatch(/^<.*>$/);
    expect(tool.parameters.title.description).not.toContain('"');
  });
});

describe("save_memory availability", () => {
  it("is offered unless memory is off", () => {
    expect(tool.available?.({} as never)).toBe(true);
    expect(tool.available?.({ memory: false } as never)).toBe(false);
  });
});

describe("serialized writes", () => {
  it("runs jobs on one key in order", async () => {
    const order: string[] = [];
    const first = serialized("user", async () => {
      order.push("first start");
      await new Promise((resolve) => setTimeout(resolve, 5));
      order.push("first end");
      return "a";
    });
    const second = serialized("user", async () => {
      order.push("second start");
      return "b";
    });
    expect(await Promise.all([first, second])).toEqual(["a", "b"]);
    expect(order).toEqual(["first start", "first end", "second start"]);
  });

  it("keeps the queue moving after a failed job", async () => {
    await expect(serialized("k", async () => Promise.reject(new Error("boom")))).rejects.toThrow("boom");
    expect(await serialized("k", async () => "next")).toBe("next");
  });
});
