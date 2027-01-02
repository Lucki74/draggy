import { readFileSync } from "node:fs";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import missing from "../../../../shared/fixtures/tools/missing-arguments.json";
import { BUILTIN_TOOLS } from "../../tools/builtin";
import { IMAGE_TOOLS } from "../../tools/image";
import { MEMORY_TOOLS } from "../../tools/memory";
import { registerCommandTools } from "../../tools/commands";
import { registerFileTools } from "../../tools/files";
import { registerGitTools } from "../../tools/git";
import { registerGithubTools } from "../../tools/github";
import { PLAN_TOOLS } from "../../tools/plan";
import { allTools, annotationsFor, missingArguments, registerTools } from "../../tools/registry";
import { registerResearchTools } from "../../tools/research";
import { registerTaskTools } from "../../tools/tasks";
import { SKILL_TOOLS } from "../../tools/skills";
import { registerSubagentTools } from "../../tools/subagent";
import { VIDEO_TOOLS } from "../../tools/video";

/** The Rust agent tools read their specs from shared/tools, so the model sees the same tools there as in the app.
 * Each entry has to match the TypeScript definition it copies. */

interface SharedSpec {
  type: "function";
  function: { name: string; description: string; parameters: unknown };
  annotations: Record<string, boolean>;
  mayBeEmpty?: string[];
}

const GROUPS = [
  "plan",
  "skills",
  "web",
  "documents",
  "video",
  "memory",
  "files",
  "repomap",
  "lsp",
  "commands",
  "git",
  "github",
  "tasks",
  "research",
  "ask",
  "browser",
  "library",
  "image",
  "agent",
];

const read = (name: string) =>
  JSON.parse(
    readFileSync(path.resolve(import.meta.dirname, `../../../../shared/tools/${name}.json`), "utf8"),
  ) as SharedSpec[];

const specs = GROUPS.flatMap((group) => read(group).map((entry) => [group, entry] as const));

beforeAll(() => {
  for (const tools of [PLAN_TOOLS, SKILL_TOOLS, BUILTIN_TOOLS, VIDEO_TOOLS, MEMORY_TOOLS, IMAGE_TOOLS]) registerTools(tools);
  registerFileTools();
  registerGitTools();
  registerGithubTools();
  registerCommandTools();
  registerTaskTools();
  registerResearchTools();
  registerSubagentTools();
});

describe("shared/tools group specs", () => {
  it("lists each tool once across every shared spec", () => {
    const names = specs.map(([, entry]) => entry.function.name);
    expect(new Set(names).size).toBe(names.length);
    for (const group of GROUPS) expect(read(group).length, group).toBeGreaterThan(0);
  });

  it.each(specs.map(([group, entry]) => [entry.function.name, group, entry] as const))(
    "%s in %s.json matches its TypeScript definition",
    (name, _group, entry) => {
      const spec = allTools().find((tool) => tool.name === name);
      expect(spec, `${name} is not a registered tool`).toBeDefined();
      if (!spec) return;
      const flags = annotationsFor(name);
      expect(entry).toEqual({
        type: "function",
        function: {
          name,
          description: spec.description,
          parameters: { type: "object", properties: spec.parameters, required: spec.required },
        },
        annotations: {
          readOnly: Boolean(flags.readOnly),
          destructive: Boolean(flags.destructive),
          idempotent: Boolean(flags.idempotent),
          openWorld: Boolean(flags.openWorld),
          sandboxed: Boolean(flags.sandboxed),
          executes: Boolean(flags.executes),
          ...(flags.outsideSandbox ? { outsideSandbox: true } : {}),
        },
        ...(spec.mayBeEmpty ? { mayBeEmpty: spec.mayBeEmpty } : {}),
      });
    },
  );
});

describe("missing arguments shared with the Rust tools", () => {
  it.each(missing.cases.map((entry) => [entry.name, entry] as const))("%s", (_name, { input, expected }) => {
    const spec = allTools().find((tool) => tool.name === input.tool);
    expect(spec && missingArguments(spec, input.args)).toEqual(expected.missing);
  });
});
