import { plainly } from "../chat/approvalDisplay";
import type { McpServerConfig } from "../types";

/** What starts a server, with nothing hidden. Quotes go around an argument that would otherwise read as several or as
 * none. */
export function startLine({ package: npm, command, args = [] }: Pick<McpServerConfig, "package" | "command" | "args">): string {
  const quoted = args.map((arg) => (/^$|[\s"]/.test(arg) ? JSON.stringify(arg) : arg));
  return plainly([npm ?? command, ...quoted].join(" "));
}
