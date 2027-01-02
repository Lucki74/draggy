import { beforeEach, describe, expect, it, vi } from "vitest";
import { describeMcpTool, syncMcpTools } from "../tools/mcp";
import type { McpServerState, McpToolDescription } from "../tools/mcp";
import { allTools, registerTool, resetRegistry, runTool } from "../tools/registry";
import type { ToolContext, ToolEnvironment } from "../tools/registry";

const ENVIRONMENT: ToolEnvironment = {
  webMode: "on",
  codeExecution: false,
  libraryReady: false,
};

function context(): ToolContext {
  return {
    t: (key) => key,
    settings: {} as ToolContext["settings"],
    pushStep: () => {},
    patchStep: () => {},
    syncSteps: () => {},
    newId: () => "id",
    signal: new AbortController().signal,
    memo: new Map(),
  };
}

const tool = (over: Partial<McpToolDescription> = {}): McpToolDescription => ({
  name: "create_issue",
  qualifiedName: "github__create_issue",
  description: "Open an issue on a repository.",
  inputSchema: {
    type: "object",
    properties: {
      repo: { type: "string", description: "Which repository." },
      title: { type: "string", description: "Issue title." },
      count: { type: "integer", description: "How many." },
      draft: { type: "boolean", description: "Open as a draft." },
    },
    required: ["repo", "title"],
  },
  ...over,
});

const server = (over: Partial<McpServerState> = {}): McpServerState => ({
  id: "github",
  status: "ready",
  error: null,
  tools: [tool()],
  ...over,
});

beforeEach(() => {
  resetRegistry();
});

describe("describing an MCP tool to the registry", () => {
  const call = vi.fn(async () => ({ success: true, text: "done" }));

  it("takes the qualified name, so two servers can offer the same tool", () => {
    expect(describeMcpTool("github", tool(), call).name).toBe("github__create_issue");
  });

  it("puts every external tool in one group", () => {
    expect(describeMcpTool("github", tool(), call).group).toBe("external");
  });

  it("carries the scalar types across", () => {
    const spec = describeMcpTool("github", tool(), call);
    expect(spec.parameters.repo.type).toBe("string");
    expect(spec.parameters.count.type).toBe("integer");
    expect(spec.parameters.draft.type).toBe("boolean");
  });

  it("describes a type the registry has no word for as JSON", () => {
    const spec = describeMcpTool(
      "x",
      tool({
        inputSchema: {
          properties: { labels: { type: "array", description: "Labels." } },
          required: [],
        },
      }),
      call,
    );

    expect(spec.parameters.labels.type).toBe("string");
    expect(spec.parameters.labels.description).toContain("JSON");
  });

  it("lists the values of an enum, which a bare type would lose", () => {
    const spec = describeMcpTool(
      "x",
      tool({
        inputSchema: {
          properties: {
            state: { type: "string", description: "State.", enum: ["open", "closed"] },
          },
          required: [],
        },
      }) as McpToolDescription,
      call,
    );

    expect(spec.parameters.state.description).toContain("open, closed");
  });

  it("keeps the required list", () => {
    expect(describeMcpTool("github", tool(), call).required).toEqual(["repo", "title"]);
  });

  it("drops a required name that is not among the parameters", () => {
    // A server that contradicts itself would otherwise make every call fail
    // the registry's own argument check for a parameter the model cannot pass.
    const spec = describeMcpTool(
      "x",
      tool({
        inputSchema: {
          properties: { a: { type: "string" } },
          required: ["a", "ghost"],
        },
      }),
      call,
    );

    expect(spec.required).toEqual(["a"]);
  });

  it("copes with a tool that takes no arguments", () => {
    const spec = describeMcpTool("x", tool({ inputSchema: {} }), call);
    expect(spec.parameters).toEqual({});
    expect(spec.required).toEqual([]);
  });

  it("writes a description when the server gave none", () => {
    const spec = describeMcpTool("x", tool({ description: "" }), call);
    expect(spec.description).toContain("create_issue");
  });
});

describe("calling through to the server", () => {
  it("passes the unqualified name and the arguments", async () => {
    const call = vi.fn(async () => ({ success: true, text: "ok" }));
    const spec = describeMcpTool("github", tool(), call);

    await spec.run({ repo: "a/b", title: "Bug" }, { ...context(), correlationId: "turn-1" });

    expect(call).toHaveBeenCalledWith(
      "github",
      "create_issue",
      { repo: "a/b", title: "Bug" },
      "turn-1",
    );
  });

  it("hands array and object arguments to the server as JSON values, not text", async () => {
    const call = vi.fn(async () => ({ success: true, text: "ok" }));
    const files = tool({
      name: "push_files",
      qualifiedName: "github__push_files",
      inputSchema: {
        properties: { repo: { type: "string" }, files: { type: "array" }, meta: { type: "object" } },
        required: ["repo", "files"],
      },
    });
    const spec = describeMcpTool("github", files, call);

    await spec.run({ repo: "a/b", files: '[{"path":"a.md"}]', meta: '{"draft":true}' }, context());

    expect(call).toHaveBeenCalledWith("github", "push_files", { repo: "a/b", files: [{ path: "a.md" }], meta: { draft: true } }, undefined);
  });

  it("leaves an array the model already sent as one alone", async () => {
    const call = vi.fn(async () => ({ success: true, text: "ok" }));
    const spec = describeMcpTool("github", tool({ inputSchema: { properties: { labels: { type: "array" } } } }), call);

    await spec.run({ labels: ["bug"] }, context());

    expect(call).toHaveBeenCalledWith("github", "create_issue", { labels: ["bug"] }, undefined);
  });

  it("tells the model which argument is not valid JSON instead of calling the server", async () => {
    const call = vi.fn(async () => ({ success: true, text: "ok" }));
    const spec = describeMcpTool("github", tool({ inputSchema: { properties: { labels: { type: "array" } } } }), call);

    const result = await spec.run({ labels: "bug, docs" }, context());

    expect(call).not.toHaveBeenCalled();
    expect(result).toContain("labels must be JSON (array)");
  });

  it("returns what the tool said", async () => {
    const call = vi.fn(async () => ({ success: true, text: "Issue #4 opened" }));
    const spec = describeMcpTool("github", tool(), call);

    const result = await spec.run({ repo: "a/b", title: "Bug" }, context());
    expect(result).toContain("Issue #4 opened");
  });

  it("reports a failure in a way the model can act on", async () => {
    const call = vi.fn(async () => ({ success: false, error: "Bad credentials" }));
    const spec = describeMcpTool("github", tool(), call);

    const result = await spec.run({ repo: "a/b", title: "Bug" }, context());
    expect(result).toContain("Failed");
    expect(result).toContain("Bad credentials");
  });

  it("says so when the server has gone", async () => {
    const call = vi.fn(async () => undefined);
    const spec = describeMcpTool("github", tool(), call);

    const result = await spec.run({ repo: "a/b", title: "Bug" }, context());
    expect(result).toContain("unavailable");
  });
});

describe("keeping the registry in step with the running servers", () => {
  const call = vi.fn(async () => ({ success: true, text: "ok" }));

  it("registers the tools of a ready server", () => {
    expect(syncMcpTools([server()], call)).toBe(1);
    expect(allTools().map((spec) => spec.name)).toContain("github__create_issue");
  });

  it("keeps the tools of a crashed server, which a call starts again", () => {
    expect(syncMcpTools([server({ status: "idle" })], call)).toBe(1);
  });

  it("ignores a server that is not ready", () => {
    expect(syncMcpTools([server({ status: "error" })], call)).toBe(0);
    expect(allTools()).toHaveLength(0);
  });

  it("removes the tools of a server that has stopped", () => {
    syncMcpTools([server()], call);
    expect(allTools().map((spec) => spec.name)).toEqual(["github__create_issue", "tool_search"]);

    // A tool left in the catalogue after its server is gone is one the model
    // was told it could use and cannot.
    syncMcpTools([], call);
    expect(allTools()).toHaveLength(0);
  });

  it("keeps the tools of servers from more than one source apart", () => {
    const count = syncMcpTools(
      [
        server(),
        server({
          id: "slack",
          tools: [
            {
              name: "post_message",
              qualifiedName: "slack__post_message",
              description: "Post a message to a channel.",
              inputSchema: { properties: {}, required: [] },
            },
          ],
        }),
      ],
      call,
    );

    expect(count).toBe(2);
    expect(allTools().map((spec) => spec.name).sort()).toEqual([
      "github__create_issue",
      "slack__post_message",
      "tool_search",
    ]);
  });

  it("leaves the built-in tools alone", () => {
    const builtin = {
      name: "search_web",
      group: "web" as const,
      description: "Search.",
      parameters: {},
      required: [],
      usage: "{}",
      run: async () => "ok",
    };

    resetRegistry();
    syncMcpTools([server()], call);
    // Registering a built-in after the sync, then syncing again, must not take
    // it with the external ones.
    registerTool(builtin);

    syncMcpTools([], call);
    expect(allTools().map((spec) => spec.name)).toEqual(["search_web"]);
  });

  it("makes the tool callable through the registry", async () => {
    syncMcpTools([server()], call);

    const result = await runTool(
      "github__create_issue",
      { repo: "a/b", title: "Bug" },
      context(),
      ENVIRONMENT,
    );

    expect(result).toContain("ok");
  });

  it("offers a long tool name cut to 64 characters and still calls the right tool", async () => {
    const long = (suffix: string) =>
      tool({ name: `search_knowledge_base_${suffix}`, qualifiedName: `local_company_knowledge_base_staging__search_knowledge_base_${suffix}` });
    syncMcpTools([server({ id: "local-company-knowledge-base-staging", tools: [long("articles"), long("authors")] })], call);

    const names = allTools().map((spec) => spec.name).filter((name) => name.startsWith("local_"));
    expect(names).toHaveLength(2);
    expect(new Set(names).size).toBe(2);
    for (const name of names) expect(name.length).toBeLessThanOrEqual(64);

    await runTool(names[1], { repo: "a/b", title: "Bug" }, context(), ENVIRONMENT);
    expect(call).toHaveBeenLastCalledWith("local-company-knowledge-base-staging", "search_knowledge_base_authors", { repo: "a/b", title: "Bug" }, undefined);
  });

  it("starts a tool name with a letter or an underscore", () => {
    syncMcpTools([server({ id: "1password", tools: [tool({ name: "read", qualifiedName: "1password__read" })] })], call);
    expect(allTools().map((spec) => spec.name)).toContain("_1password__read");
  });

  it("still enforces required arguments", async () => {
    syncMcpTools([server()], call);

    const result = await runTool(
      "github__create_issue",
      { repo: "a/b" },
      context(),
      ENVIRONMENT,
    );

    expect(result).toContain("missing required argument");
  });

  it("leaves it to the server whether an argument may be empty", async () => {
    syncMcpTools([server()], call);
    await runTool("github__create_issue", { repo: "a/b", title: "" }, context(), ENVIRONMENT);
    expect(call).toHaveBeenLastCalledWith("github", "create_issue", { repo: "a/b", title: "" }, undefined);
  });
});

describe("the risk hints a server sends with its tools", () => {
  const described = (annotations?: Record<string, boolean>) =>
    describeMcpTool(
      "tickets",
      {
        name: "close",
        qualifiedName: "tickets__close",
        description: "Close a ticket.",
        annotations,
        inputSchema: { type: "object", properties: {} },
      },
      async () => ({ success: true, text: "done" }),
    );

  it("takes a tool at its word when it says it only reads", () => {
    const spec = described({ readOnlyHint: true });

    expect(spec.annotations?.readOnly).toBe(true);
    expect(spec.annotations?.destructive).toBe(false);
  });

  it("assumes the worst of a tool that says nothing", () => {
    // The specification's own default, and the safe way to be wrong: an
    // unknown tool asks before it runs rather than after.
    const spec = described();

    expect(spec.annotations?.readOnly).toBe(false);
    expect(spec.annotations?.destructive).toBe(true);
  });

  it("believes a tool that says it is not destructive", () => {
    const spec = described({ destructiveHint: false });

    expect(spec.annotations?.destructive).toBe(false);
  });

  it("carries the idempotent and open-world hints through", () => {
    const spec = described({ idempotentHint: true, openWorldHint: false });

    expect(spec.annotations?.idempotent).toBe(true);
    expect(spec.annotations?.openWorld).toBe(false);
  });
});

describe("a call that failed", () => {
  it("tells the reader why on its step, cut to a few lines, and the model in full", async () => {
    const error = "The github server's answer is larger than 32 MB. " + "x".repeat(400);
    const patchStep = vi.fn();
    const spec = describeMcpTool("github", tool(), async () => ({ success: false, error }));
    const text = await spec.run({ repo: "a", title: "b" }, { ...context(), patchStep });
    expect(patchStep.mock.calls.at(-1)?.[1]).toMatchObject({ type: "error", reason: error.slice(0, 300) });
    expect(text).toContain(error);
  });
});
