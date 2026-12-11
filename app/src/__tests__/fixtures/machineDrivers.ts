// Drivers for the pure decision modules: budget, hooks, lint checks, skill drafts and version history.
// agentstate.test.ts sends each area here; core/crates/agent/tests/machines/ runs the same JSON through the Rust port.
import { budgetCase } from "./budgetDriver";
import { historyCase } from "./historyDriver";
import { hooksCase, lintCase, skillDraftCase } from "./agentRuleDrivers";

type Json = Record<string, unknown>;

export async function driveMachine(area: string, input: Json): Promise<unknown> {
  switch (area) {
    case "budgetGuard":
      return budgetCase(input);
    case "hooks":
      return hooksCase(input);
    case "lintLoop":
      return lintCase(input);
    case "skillDraft":
      return skillDraftCase(input);
    case "turnHistory":
      return historyCase(input);
    default:
      throw new Error(`no driver for ${area}`);
  }
}
