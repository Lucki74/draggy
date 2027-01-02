import { afterEach, expect, it, vi } from "vitest";
import { GITHUB_TOOLS } from "../tools/github";
import type { ToolContext } from "../tools/registry";

const create = GITHUB_TOOLS.find((tool) => tool.name === "pr_create")!;
const context = { workspaceId: "w" } as ToolContext;
const args = { title: "Fix" };

const bridge = (github: Record<string, unknown>) => vi.stubGlobal("window", { draggy: { github } });

afterEach(() => vi.unstubAllGlobals());

it("names the place a pull request goes to and posts only there", async () => {
  const tool = vi.fn(async () => "TOOL RESULT (pr_create): Opened #40.");
  bridge({ tool, destination: async () => ({ success: true, target: "github.com/up/lib", others: true }) });
  expect(await create.destination!(args, context)).toEqual({ target: "github.com/up/lib", others: true });
  await create.run(args, { ...context, approvedDestination: "github.com/up/lib" });
  expect(tool).toHaveBeenCalledWith("w", "pr_create", args, "github.com/up/lib");
});

it("refuses a post whose place cannot be found out", async () => {
  const error = "TOOL ERROR (pr_create): GitHub refused the token.";
  bridge({ destination: async () => ({ success: false, error }) });
  expect(await create.destination!(args, context)).toEqual({ refused: error });
  bridge({ destination: async () => Promise.reject(new Error("closed")) });
  expect(await create.destination!(args, context)).toEqual({ refused: "TOOL ERROR (pr_create): closed" });
});

it("only the tools that post have a place to name", () => {
  expect(GITHUB_TOOLS.filter((tool) => tool.destination).map((tool) => tool.name)).toEqual(["pr_create", "pr_comment"]);
});
