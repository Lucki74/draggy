import { readFileSync } from "node:fs";
import path from "node:path";
import { expect, it } from "vitest";
import { DEPTH_IDS, DEPTHS } from "../research/run";
import { researchDepthOptions } from "../settings/pages";
import { translate } from "../i18n";

/** What a depth costs is said in Settings, but the Rust session is what stops a run. */

const rust = readFileSync(path.resolve(import.meta.dirname, "../../../core/crates/research/src/types.rs"), "utf8");

function rustLimit(depth: string, field: string): number {
  const name = depth[0].toUpperCase() + depth.slice(1);
  const value = rust.match(new RegExp(`Depth::${name} => DepthSpec \\{[^}]*?\\b${field}: ([\\d_* ]+),`))?.[1];
  if (!value) throw new Error(`types.rs has no ${field} for ${name}`);
  return value.split("*").reduce((product, factor) => product * Number(factor.replaceAll("_", "")), 1);
}

it.each(DEPTH_IDS)("says the time and pages the Rust session allows for %s", (depth) => {
  expect(DEPTHS[depth].wallMs).toBe(rustLimit(depth, "wall_ms"));
  expect(DEPTHS[depth].maxSources).toBe(rustLimit(depth, "max_sources"));
});

it("puts both into every option", () => {
  expect(researchDepthOptions((key) => translate("en", key)).map((option) => option.label)).toEqual([
    "Quick: 2 min, 12 pages",
    "Standard: 10 min, 40 pages",
    "Deep: 30 min, 50 pages",
  ]);
});
