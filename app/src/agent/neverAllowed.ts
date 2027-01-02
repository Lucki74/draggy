import type { PermissionRule } from "../types";
import { swallowed } from "../logger";
import { decide, declaredArgs, pathsSent, targetFromArgs } from "./permissions";
import { sentArgs } from "../tools/mcpSchema";
import { annotationsFor, parametersFor } from "../tools/registry";

/** The rules of the project on screen, and its folder. */
export interface ProjectRules {
  rules: PermissionRule[];
  folder?: string;
}

/** Whether a "Never allow" rule holds a connected tool's call that did not come from the model, and so from no turn. */
export async function neverAllowed(name: string, args: Record<string, unknown>, { rules, folder }: ProjectRules): Promise<boolean> {
  const denied = rules.filter((rule) => rule.effect === "deny");
  const blocked = denied.filter((rule) => rule.kind === "path").map((rule) => rule.value);
  const parameters = parametersFor(name) ?? {};
  const paths = pathsSent(sentArgs(args, parameters), folder);
  const aliasesOf = window.draggy?.files?.blockedAliases;
  if (blocked.length > 0 && paths.length > 0 && aliasesOf) {
    // Without an answer nothing says the call stays clear of them, so it is refused.
    paths.push(...(await aliasesOf([...paths], blocked, folder).catch(swallowed("agent", "every blocked path counts as named, so the call is refused", [blocked]))).flat());
  }
  const target = targetFromArgs(declaredArgs(args, parameters));
  return decide({ mode: "auto", tool: name, annotations: annotationsFor(name), target, rules: denied, paths }).decision === "deny";
}
