import { readFileSync } from "node:fs";
import path from "node:path";
import { beforeAll, describe, expect, it } from "vitest";
import { registerCommandTools } from "../tools/commands";
import { registerFileTools } from "../tools/files";
import { registerGitTools } from "../tools/git";
import { allTools, annotationsFor } from "../tools/registry";

/** The headless CLI reads its tool specs from shared/tools/cli.json, so the model sees the same
 * tools there as in the app. Each entry has to match the TypeScript definition it copies. */

interface SharedSpec {
  type: "function";
  function: { name: string; description: string; parameters: unknown };
  annotations: Record<string, boolean>;
}

const FILE = path.resolve(import.meta.dirname, "../../../shared/tools/cli.json");
const shared = JSON.parse(readFileSync(FILE, "utf8")) as SharedSpec[];

beforeAll(() => {
  registerFileTools();
  registerGitTools();
  registerCommandTools();
});

describe("shared/tools/cli.json", () => {
  it("lists each tool once", () => {
    const names = shared.map((entry) => entry.function.name);
    expect(new Set(names).size).toBe(names.length);
    expect(names.length).toBeGreaterThan(0);
  });

  it.each(shared.map((entry) => [entry.function.name, entry] as const))(
    "%s matches its TypeScript definition",
    (name, entry) => {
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
        },
      });
    },
  );
});
