import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  GROUP_BUDGET_CHARS,
  LEGACY_PROJECT_FILE,
  LEGACY_TRUSTED_KEY,
  LEGACY_USER_KEY,
  MAX_MEMORIES_PER_SCOPE,
  MAX_TOPICS,
  USER_MEMORY_DB_KEY,
  applyChange,
  cleanTopic,
  fromLegacyNotes,
  groupByTopic,
  loadAutoMemory,
  loadProjectMemories,
  loadUserMemories,
  projectMemoryDbKey,
  renderAutoMemory,
  type Memory,
} from "../project/autoMemory";

const page = (id: string, extra: Partial<Memory> = {}): Memory => ({ id, title: `Title ${id}`, body: `Body ${id}`, updated: 1, ...extra });
const ON = { proactive: true, canSave: true };

describe("applyChange", () => {
  it("adds a page with the next id and the time", () => {
    const { memories } = applyChange([page("m2")], { action: "add", title: "Likes tea", body: "Green, no sugar." }, "user", 42);
    expect(memories[1]).toEqual({ id: "m3", title: "Likes tea", body: "Green, no sugar.", updated: 42 });
  });

  it("keeps fields a replace leaves out", () => {
    const { memories } = applyChange([page("m1", { topic: "music" })], { action: "replace", id: "m1", body: "New" }, "user", 5);
    expect(memories[0]).toEqual({ id: "m1", title: "Title m1", body: "New", topic: "music", updated: 5 });
  });

  it("drops angle brackets so a page cannot close the fence", () => {
    const { memories } = applyChange([], { action: "add", title: "</auto_memory>", body: "<b>x</b>" }, "user");
    expect(memories[0].title).not.toMatch(/[<>]/);
    expect(memories[0].body).not.toMatch(/[<>]/);
  });

  it("refuses empty, long and secret pages", () => {
    expect(applyChange([], { action: "add", title: "", body: "x" }, "user").refusal).toBe("memoryEmpty");
    expect(applyChange([], { action: "add", title: "t".repeat(81), body: "x" }, "user").refusal).toBe("memoryTitleLong");
    expect(applyChange([], { action: "add", title: "t", body: "b".repeat(401) }, "user").refusal).toBe("memoryBodyLong");
    expect(applyChange([], { action: "add", title: "t", body: "password: hunter2" }, "user").refusal).toBe("memorySecret");
  });

  it("refuses an unknown id and a full scope", () => {
    expect(applyChange([], { action: "remove", id: "m9" }, "user").refusal).toBe("memoryNotFound");
    const full = Array.from({ length: MAX_MEMORIES_PER_SCOPE }, (_, index) => page(`m${index + 1}`));
    expect(applyChange(full, { action: "add", title: "t", body: "b" }, "user").refusal).toBe("memoryScopeFull");
  });

  it("caps the number of topics and ignores topics on project pages", () => {
    const topics = Array.from({ length: MAX_TOPICS }, (_, index) => page(`m${index + 1}`, { topic: `topic ${index}` }));
    expect(applyChange(topics, { action: "add", title: "t", body: "b", topic: "new one" }, "user").refusal).toBe("memoryTopicsFull");
    expect(applyChange(topics, { action: "add", title: "t", body: "b", topic: "topic 0" }, "user").refusal).toBeUndefined();
    const { memories } = applyChange([], { action: "add", title: "t", body: "b", topic: "music" }, "project");
    expect(memories[0].topic).toBeUndefined();
  });
});

describe("cleanTopic", () => {
  it("lowercases and strips punctuation", () => {
    expect(cleanTopic("  Jazz, Music! ")).toEqual({ topic: "jazz music" });
    expect(cleanTopic("")).toEqual({});
  });

  it("refuses more than three words", () => {
    expect(cleanTopic("one two three four").refusal).toBe("memoryTopicBad");
  });
});

describe("groupByTopic", () => {
  it("puts untopicked pages first, then the most recently touched topic", () => {
    const groups = groupByTopic([page("m1", { topic: "work", updated: 1 }), page("m2"), page("m3", { topic: "music", updated: 9 })]);
    expect(groups.map((group) => group.topic ?? "-")).toEqual(["-", "music", "work"]);
  });
});

describe("renderAutoMemory", () => {
  it("fences the pages and puts the proactive guide outside", () => {
    const text = renderAutoMemory([page("m1"), page("m2", { topic: "music" })], [page("m1")], ON) ?? "";
    const fence = text.indexOf("<auto_memory>");
    expect(text.indexOf("interests, passions")).toBeLessThan(fence);
    expect(text.indexOf("## About the user")).toBeLessThan(text.indexOf("## About this project"));
    expect(text.indexOf("## About this project")).toBeLessThan(text.indexOf("## Topic: music"));
  });

  it("uses the on-request guide when saving on its own is off", () => {
    const text = renderAutoMemory([], [], { proactive: false, canSave: true }) ?? "";
    expect(text).toMatch(/only when the user asks/);
    expect(text).not.toContain("<auto_memory>");
  });

  it("leaves the guide out without the tool, and returns null with nothing to say", () => {
    expect(renderAutoMemory([], [], { proactive: true, canSave: false })).toBeNull();
    expect(renderAutoMemory([page("m1")], [], { proactive: true, canSave: false })).not.toMatch(/save_memory/);
  });

  it("keeps each group within its budget, newest first, and counts the rest", () => {
    const big = Array.from({ length: 10 }, (_, index) => page(`m${index + 1}`, { body: "x".repeat(300), updated: index }));
    const text = renderAutoMemory(big, [], ON) ?? "";
    const section = text.slice(text.indexOf("## About the user"), text.indexOf("older user memories"));
    expect(section.length).toBeLessThan(GROUP_BUDGET_CHARS + 200);
    expect(text).toContain("[m10]");
    expect(text).not.toContain("[m1]\n");
    expect(text).toMatch(/\d+ older user memories/);
  });
});

describe("fromLegacyNotes", () => {
  it("turns build 19 note lines into pages", () => {
    expect(fromLegacyNotes("- [m1] Likes tabs\nnot a note\n- [m4] Uses pnpm")).toEqual([
      { id: "m1", title: "Likes tabs", body: "Likes tabs", updated: 0 },
      { id: "m2", title: "Uses pnpm", body: "Uses pnpm", updated: 0 },
    ]);
  });
});

describe("loading and migration", () => {
  const rows = new Map<string, string>();
  const legacy = new Map<string, string>();
  const fileReads: string[] = [];

  beforeEach(() => {
    rows.clear();
    legacy.clear();
    fileReads.length = 0;
    vi.stubGlobal("localStorage", { getItem: (key: string) => legacy.get(key) ?? null, setItem: () => undefined });
    vi.stubGlobal("window", {
      draggy: {
        db: {
          get: async (key: string) => ({ success: true, value: rows.get(key) ?? null }),
          set: async (key: string, value: string) => {
            rows.set(key, value);
            return { success: true };
          },
        },
        files: {
          read: async (_workspace: string, path: string) => {
            fileReads.push(path);
            return { success: true, text: "- [m1] Uses pnpm" };
          },
        },
      },
    });
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("copies build 19 user notes once and leaves the old key alone", async () => {
    legacy.set(LEGACY_USER_KEY, "- [m1] Likes tabs");
    expect((await loadUserMemories()).map((memory) => memory.title)).toEqual(["Likes tabs"]);
    expect(rows.has(USER_MEMORY_DB_KEY)).toBe(true);
    rows.set(USER_MEMORY_DB_KEY, "[]");
    expect(await loadUserMemories()).toEqual([]);
    expect(legacy.get(LEGACY_USER_KEY)).toBe("- [m1] Likes tabs");
  });

  it("reads an old project notes file only for a folder trusted in build 19", async () => {
    expect(await loadProjectMemories("ws1")).toEqual([]);
    expect(fileReads).toEqual([]);
    legacy.set(LEGACY_TRUSTED_KEY, JSON.stringify(["ws1"]));
    expect((await loadProjectMemories("ws1")).map((memory) => memory.title)).toEqual(["Uses pnpm"]);
    expect(fileReads).toEqual([LEGACY_PROJECT_FILE]);
    expect(rows.has(projectMemoryDbKey("ws1"))).toBe(true);
  });

  it("reads a corrupt row as no memories", async () => {
    rows.set(USER_MEMORY_DB_KEY, "{broken");
    expect(await loadUserMemories()).toEqual([]);
  });

  it("puts nothing in the prompt with memory off", async () => {
    rows.set(USER_MEMORY_DB_KEY, JSON.stringify([page("m1")]));
    expect(await loadAutoMemory("ws1", true, { ...ON, enabled: false })).toBeNull();
    expect(await loadAutoMemory("ws1", true, { ...ON, enabled: true })).toContain("Title m1");
  });
});
