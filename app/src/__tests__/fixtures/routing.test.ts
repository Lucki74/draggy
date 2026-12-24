import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { NEUTRAL, orderOf, sentFor, withMode } from "../../providers/routing";
import type { Routing } from "../../types";

const FILE = path.resolve(import.meta.dirname, "../../../../shared/fixtures/providers/routing.json");

interface RoutingCase {
  name: string;
  input: { model: string; routing: { defaults: Partial<Routing>; models?: Record<string, Partial<Routing>> } };
  expected: { sent?: Record<string, unknown>; error?: string };
}

const filled = (routing: Partial<Routing>): Routing => ({ ...NEUTRAL, ...routing });

describe("routing fixtures", () => {
  const { cases } = JSON.parse(fs.readFileSync(FILE, "utf8")) as { cases: RoutingCase[] };
  for (const { name, input, expected } of cases) {
    if (!expected.sent) continue;
    it(name, () => {
      const models = Object.fromEntries(Object.entries(input.routing.models ?? {}).map(([id, routing]) => [id, filled(routing)]));
      expect(sentFor({ defaults: filled(input.routing.defaults), models }, input.model)).toEqual(expected.sent);
    });
  }
});

describe("moving to Custom", () => {
  it("starts from the tier and order the mode stood for", () => {
    const custom = withMode(filled({ mode: "nitro" }), "custom");
    expect(custom.mode).toBe("custom");
    expect(orderOf(custom)).toEqual({ serviceTier: "priority", sort: "throughput" });
  });
});
