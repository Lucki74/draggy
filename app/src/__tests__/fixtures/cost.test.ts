// Golden fixtures for the cost engine (src/stats/cost.ts) and turn pricing (src/stats/pricing.ts). The cases are micro-dollar totals, so every price must match exactly.
import fs from "node:fs";
import path from "node:path";
import { describe, expect, it } from "vitest";
import { costOf, costOfPasses, type Cost, type CostParts, type PriceEntry, type PriceTable } from "../../stats/cost";
import { costFields, priceProviderOf, withChildCosts } from "../../stats/pricing";
import type { TokenUsage } from "../../stats/tokenUsage";
import type { ProviderInstance, TurnCost } from "../../types";

const FOLDER = path.resolve(import.meta.dirname, "../../../../shared/fixtures/cost");

interface CostCase {
  name: string;
  input: { usage?: TokenUsage; passes?: TokenUsage[]; price: PriceEntry | null };
  expected: { micros: number | null; source: Cost["source"]; parts?: CostParts };
}

describe("cost fixtures", () => {
  const { cases } = JSON.parse(fs.readFileSync(path.join(FOLDER, "cost.json"), "utf8")) as { cases: CostCase[] };
  for (const c of cases) {
    it(c.name, () => {
      const cost = c.input.passes ? costOfPasses(c.input.passes, c.input.price) : costOf(c.input.usage as TokenUsage, c.input.price);
      expect(cost.micros).toBe(c.expected.micros);
      expect(cost.source).toBe(c.expected.source);
      if (c.expected.parts) expect(cost.parts).toEqual(c.expected.parts);
    });
  }
});

type Instance = Pick<ProviderInstance, "type" | "kind"> | null;

type TurnCostInput =
  | { op: "costFields"; model: string; promptTokens: number; responseTokens: number; passUsage?: TokenUsage[]; instance: Instance; table?: PriceTable | null }
  | { op: "priceProviderOf"; instance: Instance }
  | { op: "withChildCosts"; own: TurnCost | null; children: TurnCost[] };

/** One case through the real function. A case without a table of its own is priced on the file's table. */
function priceCase(input: TurnCostInput, fileTable: PriceTable): unknown {
  switch (input.op) {
    case "costFields": {
      const metrics = { promptTokens: input.promptTokens, responseTokens: input.responseTokens, passUsage: input.passUsage };
      return costFields(input.model, metrics, input.instance ?? undefined, input.table === undefined ? fileTable : input.table);
    }
    case "priceProviderOf":
      return priceProviderOf(input.instance ?? undefined);
    case "withChildCosts":
      return withChildCosts(input.own ?? undefined, input.children) ?? null;
    default:
      throw new Error(`no turnCost driver for ${(input as { op: string }).op}`);
  }
}

describe("turn cost fixtures", () => {
  const file = JSON.parse(fs.readFileSync(path.join(FOLDER, "turnCost.json"), "utf8")) as {
    table: PriceTable;
    cases: { name: string; input: TurnCostInput; expected: unknown }[];
  };
  for (const fixture of file.cases) {
    it(fixture.name, () => {
      expect(priceCase(fixture.input, file.table)).toEqual(fixture.expected);
    });
  }
});
