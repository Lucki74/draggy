// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { prepareTurn, recordSentMode, resetTailNotesForTests } from "../agent/agentLoop";
import type { TurnInput } from "../agent/agentLoop";
import { defaultSettings } from "../app/settings";
import { forgetContextSize, forgetModelInfo } from "../llama";
import { resetRegistry } from "../tools/registry";
import type { InstalledSkill } from "../types";

/** A skill typed as a slash command arrives with the message it came in, and the model only ever
 * hears of the skills switched on for its own side. */

const MODEL = "skill-model";

const shelf: InstalledSkill[] = [
  {
    id: "docx",
    name: "docx",
    description: "Creates Word documents.",
    path: "C:\\library\\docx",
    source: "library",
    category: "documents",
    surface: "chat",
    enabled: true,
  },
  {
    id: "code-review",
    name: "code-review",
    description: "Reviews code changes.",
    path: "C:\\library\\code-review",
    source: "library",
    category: "code",
    surface: "code",
    enabled: true,
  },
  {
    id: "pdf",
    name: "pdf",
    description: "Reads PDF files.",
    path: "C:\\library\\pdf",
    source: "library",
    category: "documents",
    surface: "chat",
    enabled: true,
  },
  {
    id: "dockerfile",
    name: "dockerfile",
    description: "Containerises applications.",
    path: "C:\\library\\dockerfile",
    source: "library",
    category: "code",
    surface: "chat",
    enabled: false,
  },
];

const input = (content: string, overrides: Partial<TurnInput> = {}): TurnInput => ({
  model: MODEL,
  settings: { ...defaultSettings, modelName: MODEL },
  environment: { webMode: "off", codeExecution: false, libraryReady: false, hasSkills: true },
  messages: [{ id: "u1", role: "user", content }],
  workspaceId: "default",
  ...overrides,
});

let read: ReturnType<typeof vi.fn>;

beforeEach(() => {
  resetTailNotesForTests();
  resetRegistry();
  forgetModelInfo(MODEL);
  forgetContextSize(MODEL);

  vi.stubGlobal(
    "fetch",
    vi.fn(async (url: string) =>
      url.endsWith("/api/show")
        ? new Response(
            JSON.stringify({ capabilities: ["completion", "tools"], model_info: { "test.context_length": 32768 } }),
          )
        : new Response("{}", { status: 404 }),
    ),
  );

  read = vi.fn(async (_workspace: string, id: string) => ({
    success: true,
    skill: { ...shelf.find((one) => one.id === id)!, body: `How to do the ${id} job.`, files: [] },
  }));

  vi.stubGlobal("draggy", {
    skills: { list: async () => ({ success: true, skills: shelf }), read },
  });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

const lastUser = (turn: Awaited<ReturnType<typeof prepareTurn>>) =>
  [...turn.wire].reverse().find((entry) => entry.role === "user")!.content;

describe("a skill's slash command", () => {
  it("loads the skill with the message it starts, without waiting for the model to ask", async () => {
    const turn = await prepareTurn(input("/docx a packing list for a hike"));

    expect(read).toHaveBeenCalledWith("default", "docx", { enabledOnly: true });
    expect(turn.wire[0].content).toContain("LOADED SKILLS");
    expect(turn.wire[0].content).toContain("How to do the docx job.");
    expect(lastUser(turn)).toContain("/docx a packing list for a hike");
    expect(lastUser(turn)).toContain("The request that came with it: a packing list for a hike");
    expect(turn.invokedSkill).toEqual({ id: "docx", name: "docx" });
  });

  it("loads every skill named anywhere in the message, in the order typed", async () => {
    const turn = await prepareTurn(input("read the file with /pdf then write it up with /docx. See https://x.io/docx and /dev/null"));

    expect(read.mock.calls.map((call) => call[1])).toEqual(["pdf", "docx"]);
    expect(turn.invokedSkills.map((one) => one.id)).toEqual(["pdf", "docx"]);
    expect(lastUser(turn)).toContain("/pdf (pdf), /docx (docx)");
    expect(lastUser(turn)).toContain("The rest of the message: read the file with then write it up with. See https://x.io/docx and /dev/null");
  });

  it("does nothing for a message that only mentions a skill", async () => {
    const turn = await prepareTurn(input("make a docx for me"));

    expect(read).not.toHaveBeenCalled();
    expect(lastUser(turn)).not.toContain("How to do");
  });

  it("does not load a skill from the other side", async () => {
    const turn = await prepareTurn(input("/code-review src/app.ts"));

    expect(read).not.toHaveBeenCalled();
    expect(lastUser(turn)).not.toContain("How to do the code-review job.");
  });

  it("loads the skill even if not previously in loadedSkillIds", async () => {
    // If the conversation already had 5 other skills pushing history out of MAX_LOADED_SKILLS
    const previousMessages = Array.from({ length: 5 }, (_, i) => ({
      id: `u${i + 2}`,
      role: "assistant" as const,
      content: `Done ${i}`,
      steps: [{ id: `s${i}`, type: "skill" as const, content: `Used skill ${i}`, isComplete: true, skill: `other-${i}` }],
    }));
    const turn = await prepareTurn(
      input("/docx packing list", {
        messages: [
          ...previousMessages,
          { id: "u-last", role: "user", content: "/docx packing list" },
        ],
      }),
    );

    expect(read).toHaveBeenCalledWith("default", "docx", { enabledOnly: true });
    expect(turn.wire[0].content).toContain("How to do the docx job.");
    expect(turn.invokedSkill).toEqual({ id: "docx", name: "docx" });
  });

  it("keeps the skill loaded when a cut-off reply is continued, without starting it again", async () => {
    const turn = await prepareTurn(
      input("", {
        isContinuation: true,
        messages: [
          { id: "u1", role: "user", content: "/docx a packing list" },
          { id: "a1", role: "assistant", content: "Here is the start of" },
        ],
      }),
    );

    expect(turn.wire[0].content).toContain("How to do the docx job.");
    expect(turn.invokedSkill).toBeNull();
  });

  it("sends the message as written when the skill cannot be read", async () => {
    read.mockResolvedValueOnce({ success: false, error: "The docx skill is switched off." });

    const turn = await prepareTurn(input("/docx a packing list"));

    expect(lastUser(turn)).toContain("/docx a packing list");
    expect(lastUser(turn)).not.toContain("LOADED SKILLS");
    expect(turn.wire[0].content).not.toContain("LOADED SKILLS");
    expect(turn.invokedSkill).toBeNull();
  });
});

describe("a skill that has been loaded", () => {
  it("stays in the instructions for the turns after it", async () => {
    const turn = await prepareTurn(
      input("", {
        messages: [
          { id: "u1", role: "user", content: "/docx a packing list" },
          { id: "a1", role: "assistant", content: "Saved packing-list.docx." },
          { id: "u2", role: "user", content: "Add a section for food." },
        ],
      }),
    );

    expect(turn.wire[0].content).toContain("How to do the docx job.");
    expect(lastUser(turn)).not.toContain("/docx");
    expect(turn.invokedSkill).toBeNull();
  });

  it("stays when it was the model that loaded it", async () => {
    const turn = await prepareTurn(
      input("", {
        messages: [
          { id: "u1", role: "user", content: "Make me a Word document." },
          {
            id: "a1",
            role: "assistant",
            content: "Done.",
            steps: [{ id: "s1", type: "skill", content: "Used **docx**", isComplete: true, skill: "docx" }],
          },
          { id: "u2", role: "user", content: "Shorter, please." },
        ],
      }),
    );

    expect(turn.wire[0].content).toContain("How to do the docx job.");
  });

  it("is counted apart from the skill list and the tools, by name", async () => {
    const turn = await prepareTurn(input("/docx a packing list"));

    expect(turn.promptParts.loadedSkills).toEqual([
      { id: "docx", name: "docx", chars: expect.any(Number) },
    ]);
    expect(turn.promptParts.loadedSkillChars).toBeGreaterThan(turn.promptParts.loadedSkills![0].chars);
    expect(turn.promptParts.skillCount).toBe(2);
    expect(turn.promptParts.toolCount).toBeGreaterThanOrEqual(0);
    expect(turn.promptParts.systemChars).toBeLessThan(turn.wire[0].content.length - turn.promptParts.loadedSkillChars!);
  });
});

/** The context meter measures what is typed so far, as a message named "draft". What is sent may be something else. */
describe("a draft that was measured", () => {
  const measured = (content: string) => prepareTurn(input(content, { messages: [{ id: "draft", role: "user", content }] }));

  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.setSystemTime(new Date("2026-12-27T09:00:00"));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("leaves no trace of a wiped command in the message sent instead", async () => {
    await measured("/docx delete chapter two");

    const sent = lastUser(await prepareTurn(input("hello")));
    expect(sent).toMatch(/^hello\n\n\[Current time: [^\]]*\]$/);
  });

  it("does not hide a command that was finished after it", async () => {
    await measured("/do");

    const sent = lastUser(await prepareTurn(input("/docx a packing list")));
    expect(sent).toContain("The user started this message with /docx");
    expect(sent).toContain("a packing list");
  });

  it("reads each new draft for itself", async () => {
    await measured("/docx delete chapter two");

    expect(lastUser(await measured("hello"))).not.toContain("docx");
  });

  it("leaves the time and a change of mode to the message that is sent", async () => {
    await measured("hello");
    vi.setSystemTime(new Date("2026-12-27T17:30:00"));
    recordSentMode("chat", "plan");

    const sent = lastUser(await prepareTurn(input("hello", { chatId: "chat", permission: { mode: "ask" } } as Partial<TurnInput>)));
    expect(sent).toContain("from Plan to Ask");
    expect(sent).toMatch(/Current time: .*(17:30|5:30)/);
  });

  it("keeps the note of a message that was sent, so a local engine finds its text again", async () => {
    const first = lastUser(await prepareTurn(input("hello")));
    vi.setSystemTime(new Date("2026-12-27T17:30:00"));

    expect(lastUser(await prepareTurn(input("hello")))).toBe(first);
  });
});

describe("the list the model is offered", () => {
  it("names only the skills switched on for Chat when the turn is in Chat", async () => {
    const turn = await prepareTurn(input("hello"));
    const system = turn.wire[0].content;

    expect(system).toContain("- docx: Creates Word documents.");
    expect(system).not.toContain("code-review");
    expect(system).not.toContain("dockerfile");
  });

  it("names Code's skills in a project", async () => {
    const turn = await prepareTurn(
      input("hello", {
        environment: { webMode: "off", codeExecution: false, libraryReady: false, hasSkills: true, hasFolder: true },
      }),
    );
    const system = turn.wire[0].content;

    expect(system).toContain("- code-review: Reviews code changes.");
    expect(system).not.toContain("- docx:");
  });
});
