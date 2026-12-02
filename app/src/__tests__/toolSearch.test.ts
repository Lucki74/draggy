import { beforeEach, describe, expect, it } from "vitest";
import { MAX_FOUND_TOOLS, findTools, loadedToolNames, toolSearch } from "../tools/toolSearch";
import { availableTools, describeDeferredTools, registerTools, resetRegistry } from "../tools/registry";
import type { ToolContext, ToolEnvironment, ToolSpec } from "../tools/registry";
import type { SearchStep } from "../types";

const tool = (name: string, description: string): ToolSpec => ({
  name,
  group: "external",
  description,
  parameters: {},
  required: [],
  usage: "{}",
  run: async () => "ok",
});

const TOOLS = [
  tool("github__create_issue", "Open an issue on a repository."),
  tool("github__list_pulls", "List the pull requests of a repository."),
  tool("slack__post_message", "Post a message to a channel."),
  ...Array.from({ length: 27 }, (_, index) =>
    tool(`filler__tool_${index}`, `Filler tool ${index}. ${"It has a long description that goes on and on. ".repeat(6)}`),
  ),
];

const ENVIRONMENT: ToolEnvironment = { webMode: "on", codeExecution: false, libraryReady: false, deferToolsAbove: 20 };

beforeEach(() => {
  resetRegistry();
  registerTools([...TOOLS, toolSearch]);
});

describe("finding tools to load", () => {
  it("takes a list of exact names as those tools", () => {
    expect(findTools("slack__post_message github__create_issue", TOOLS).map((spec) => spec.name)).toEqual([
      "slack__post_message",
      "github__create_issue",
    ]);
  });

  it("ranks a match in the name above one in the description", () => {
    expect(findTools("repository pulls", TOOLS).map((spec) => spec.name)).toEqual([
      "github__list_pulls",
      "github__create_issue",
    ]);
  });

  it("loads at most a handful, however vague the query", () => {
    expect(findTools("filler", TOOLS)).toHaveLength(MAX_FOUND_TOOLS);
  });

  it("takes every exact name asked for, past the word-search cap", () => {
    const names = TOOLS.slice(0, MAX_FOUND_TOOLS + 2).map((spec) => spec.name);
    expect(findTools(names.join(" "), TOOLS).map((spec) => spec.name)).toEqual(names);
  });

  it("leaves tools loaded earlier out of a word search, but not out of an exact name", () => {
    expect(findTools("repository pulls", TOOLS, ["github__list_pulls"]).map((spec) => spec.name)).toEqual([
      "github__create_issue",
    ]);
    expect(findTools("github__list_pulls", TOOLS, ["github__list_pulls"]).map((spec) => spec.name)).toEqual([
      "github__list_pulls",
    ]);
  });

  it("finds nothing for words no tool has", () => {
    expect(findTools("weather forecast", TOOLS)).toEqual([]);
  });
});

describe("what stays loaded", () => {
  it("is every tool a tool_search step loaded, once each", () => {
    const steps: SearchStep[] = [
      { id: "1", type: "extension", content: "", loadedTools: ["a", "b"] },
      { id: "2", type: "searching", content: "" },
      { id: "3", type: "extension", content: "", loadedTools: ["b", "c"] },
    ];
    expect(loadedToolNames(steps)).toEqual(["a", "b", "c"]);
  });

  it("is recorded by tool_search on the step it pushes", async () => {
    const steps: SearchStep[] = [];
    const context = {
      t: (key: string) => key,
      environment: { ...ENVIRONMENT },
      pushStep: (step: SearchStep) => steps.push(step),
      syncSteps: () => {},
      newId: () => "id",
    } as unknown as ToolContext;

    const result = await toolSearch.run({ query: "slack__post_message" }, context);

    expect(loadedToolNames(steps)).toEqual(["slack__post_message"]);
    expect(typeof result === "string" ? result : result.text).toContain('"name":"slack__post_message"');
  });

  it("is declared next to the built-ins while the rest stay deferred", () => {
    const names = availableTools({ ...ENVIRONMENT, loadedTools: ["github__list_pulls"] }).map((spec) => spec.name);
    expect(names).toEqual(["github__list_pulls", "tool_search"]);
  });
});

describe("the deferred list in the prompt", () => {
  it("names every deferred tool on one short line, within 3,500 characters for 30 tools", () => {
    const section = describeDeferredTools(ENVIRONMENT);
    for (const spec of TOOLS) expect(section).toContain(`- ${spec.name}: `);
    expect(section.length).toBeLessThan(3500);
  });

  it("still lists a tool once it is loaded, so the prompt does not change", () => {
    expect(describeDeferredTools({ ...ENVIRONMENT, loadedTools: ["github__list_pulls"] })).toBe(describeDeferredTools(ENVIRONMENT));
  });

  it("cuts a summary at the end of a sentence, not after an abbreviation", () => {
    resetRegistry();
    registerTools([...TOOLS, tool("srv__fetch", "Fetch a page, e.g. a news article. Then more."), toolSearch]);
    expect(describeDeferredTools(ENVIRONMENT)).toMatch(/- srv__fetch: Fetch a page, e\.g\. a news article\.$/);
  });

  it("is empty when deferral is off", () => {
    expect(describeDeferredTools({ ...ENVIRONMENT, deferToolsAbove: 0 })).toBe("");
  });
});
