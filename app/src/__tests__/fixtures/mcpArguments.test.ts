import { describe, expect, it } from "vitest";
import fixture from "../../../../shared/fixtures/tools/mcp-arguments.json";
import { fromText, shortForm, toolArguments } from "../../tools/mcpSchema";
import { wideSchema } from "./mcpArguments";

/** The same cases run in core/crates/agent-tools/tests/mcp_arguments.rs. */
describe("the arguments of a connected tool", () => {
  it.each(fixture.cases)("$name", ({ input, expected }) => {
    const schema = "schema" in input ? input.schema : wideSchema(input.arguments!, input.fields!);
    const { parameters, required, note } = toolArguments(schema);
    const short = shortForm(parameters, required);
    const { a0: first = null } = parameters;
    const shown =
      "schema" in input
        ? { parameters, required, note, short, ...("call" in expected && { call: input.call && fromText(input.call, parameters) }) }
        : { count: Object.keys(parameters).length, first, chars: JSON.stringify(parameters).length, required: required.length, note, short: short.slice(0, 80) };

    expect(shown).toEqual(expected);
  });
});
