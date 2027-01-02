import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("../llama", () => ({ beginLlamaWork: () => () => undefined }));
vi.mock("../ai/engineAdapter", () => ({ ggufModelName: (name: string) => name }));
vi.mock("../ai/providers", () => ({ chatEndpoint: () => "http://x", isRemote: (model: string) => model.startsWith("@") }));

import { lastAsk, parseSkillDraft, requestSkillDraft, shouldOfferSkillDraft, slugify, toolSequence } from "../agent/skillDraft";
import { renderTranscript } from "../agent/compaction";

const base = { settings: {}, codeMode: true, aborted: false, failed: false, toolCalls: { read_file: 3, edit_file: 2 } };

describe("shouldOfferSkillDraft", () => {
  it("offers after five tool calls in Code", () => {
    expect(shouldOfferSkillDraft(base)).toBe(true);
  });
  it("stays quiet below five calls", () => {
    expect(shouldOfferSkillDraft({ ...base, toolCalls: { read_file: 4 } })).toBe(false);
    expect(shouldOfferSkillDraft({ ...base, toolCalls: undefined })).toBe(false);
  });
  it("stays quiet in chat, when stopped, when failed, or when turned off", () => {
    expect(shouldOfferSkillDraft({ ...base, codeMode: false })).toBe(false);
    expect(shouldOfferSkillDraft({ ...base, aborted: true })).toBe(false);
    expect(shouldOfferSkillDraft({ ...base, failed: true })).toBe(false);
    expect(shouldOfferSkillDraft({ ...base, settings: { skillSuggestions: false } })).toBe(false);
  });
});

describe("parseSkillDraft", () => {
  const good = "---\nname: Ship Release\ndescription: Cut a release.\n---\n\n## Steps\n1. Tag.";
  it("reads front matter and body, slugging the name", () => {
    expect(parseSkillDraft(good)).toEqual({ name: "ship-release", description: "Cut a release.", body: "## Steps\n1. Tag." });
  });
  it("accepts a code fence and a think block", () => {
    expect(parseSkillDraft("<think>hm</think>\n```markdown\n" + good + "\n```")?.name).toBe("ship-release");
  });
  it("rejects replies without a usable skill", () => {
    expect(parseSkillDraft("Sure, here you go")).toBeNull();
    expect(parseSkillDraft("---\nname: x\n---\nbody")).toBeNull();
    expect(parseSkillDraft("---\nname: x\ndescription: d\n---\n")).toBeNull();
  });
  it("slugs names to the folder rule", () => {
    expect(slugify("  Fix: the BUG!! ")).toBe("fix-the-bug");
    expect(slugify("a".repeat(100))).toHaveLength(64);
  });
});

describe("requestSkillDraft", () => {
  afterEach(() => vi.unstubAllGlobals());
  const skill = "---\nname: Ship Release\ndescription: Cut a release.\n---\n\n## Steps\n1. Tag.";

  /** Asks `model` for a draft and gives back what was sent with what came of the reply. */
  async function ask(model: string, message: Record<string, string>) {
    let body: Record<string, unknown> = {};
    vi.stubGlobal("fetch", async (_url: string, init?: RequestInit) => {
      body = JSON.parse(String(init?.body)) as Record<string, unknown>;
      return new Response(JSON.stringify({ choices: [{ message }] }), { status: 200 });
    });
    const source = { chatId: "c1", model, ask: "ship it", tools: [] };
    return { draft: await requestSkillDraft(model, source), body };
  }

  it("gives the built-in engine no reasoning budget", async () => {
    const { draft, body } = await ask("local.gguf", { content: skill });
    expect(draft?.name).toBe("ship-release");
    expect(body).toMatchObject({ think: false, thinking_budget_tokens: 0, temperature: 0.3 });
  });

  it("leaves a provider's model room to reason and names no temperature", async () => {
    const local = await ask("local.gguf", { content: skill });
    const { draft, body } = await ask("@c1/unknown", { content: skill, reasoning_content: "Let me think." });
    expect(draft?.name).toBe("ship-release");
    expect(body.max_tokens).toBeGreaterThan(local.body.max_tokens as number);
    expect(body).not.toHaveProperty("temperature");
    expect(body).not.toHaveProperty("thinking_budget_tokens");
  });

  it("never takes the reasoning for the draft", async () => {
    expect((await ask("@c1/unknown", { content: "", reasoning_content: skill })).draft).toBeNull();
  });
});

describe("draft sources", () => {
  it("takes the last real user message and one line per tool step", () => {
    const messages = [
      { id: "1", role: "user", content: "first" },
      { id: "2", role: "user", content: "[hook]", notice: "hook_note" },
      { id: "3", role: "user", content: "fix the build" },
    ] as never;
    expect(lastAsk(messages)).toBe("fix the build");
    const steps = [
      { id: "a", type: "reading", content: "src/a.ts", tool: "read_file" },
      { id: "b", type: "text", content: "thinking" },
    ] as never;
    expect(toolSequence(steps)).toEqual(["read_file: src/a.ts"]);
  });
  it("keeps a skill offer out of a compaction transcript", () => {
    const text = renderTranscript([
      { id: "1", role: "user", content: "hi" },
      { id: "2", role: "user", content: "offer", notice: "skill_draft" },
    ] as never);
    expect(text).toBe("User: hi");
  });
});
