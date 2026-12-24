// Golden fixtures for the model ladder, which core/crates/models has to answer the same way.
// The grid below is the source: `npx vitest run src/__tests__/fixtures/modelRecommendations.test.ts -u` rewrites the file.
import path from "node:path";
import { describe, expect, it } from "vitest";
import * as recommendations from "../../modelRecommendations";
import {
  chipClassOf,
  estimateTokensPerSecond,
  getRecommendedDownload,
  getRecommendedModel,
  ggufLadder,
  ladderFor,
  memoryNeededGB,
  rungFits,
  supportsMlx,
  weightsOnCardGB,
  type RuntimeTarget,
} from "../../modelRecommendations";

const FILE = path.resolve(import.meta.dirname, "../../../../shared/fixtures/models/model-recommendations.json");

interface Machine {
  name: string;
  vram: number;
  target: RuntimeTarget;
}

const pc = (vram: number, ram: number, platform = "win32"): Machine => ({
  name: `${vram} GB card, ${ram} GB RAM, ${platform}`,
  vram,
  target: { platform, arch: "x64", ram },
});
const mac = (ram: number, chip: string): Machine => ({
  name: `Mac with ${ram} GB, ${chip}`,
  vram: ram * 0.75,
  target: { platform: "darwin", arch: "arm64", ram, cpuModel: chip },
});

/** The machines the owner asked about, first of all the owner's own. */
const MACHINES: Machine[] = [
  { ...pc(8, 32), name: "RTX 4070 Laptop (8 GB) with 32 GB DDR5" },
  { ...pc(8, 31.7), name: "the same laptop with the RAM Windows reports" },
  { ...pc(0, 8), name: "8 GB RAM, no card" },
  { ...pc(0.5, 16), name: "16 GB RAM, integrated graphics" },
  { ...pc(0.5, 15.7), name: "16 GB RAM, integrated graphics, as Windows reports it" },
  pc(8, 16), pc(12, 32), pc(12, 64), pc(16, 32), pc(24, 64), pc(24, 128),
  mac(16, "Apple M4"), mac(36, "Apple M4 Max"), mac(128, "Apple M4 Max"),
];

const CARDS = [0, 0.5, 4, 6, 8, 10, 12, 16, 20, 24, 32, 48];
const RAMS = [8, 12, 16, 24, 32, 48, 64, 96, 128, 192, 256];
const MAC_SIZES = [8, 16, 18, 24, 32, 36, 48, 64, 96, 128, 192, 256, 512];
const CHIPS = ["Apple M4", "Apple M4 Pro", "Apple M4 Max", "Apple M3 Ultra"];

const PCS = ["win32", "linux"].map((platform) => CARDS.map((vram) => RAMS.map((ram) => pc(vram, ram, platform))));
const MACS = CHIPS.map((chip) => MAC_SIZES.map((ram) => mac(ram, chip)));
const SWEEP: Machine[] = [...PCS.flat(2), ...MACS.flat()];

/** Whole numbers are decimal strings on both sides, as the Rust runner writes them. */
const canon = (value: number): string | number => (Number.isInteger(value) ? String(value) : value);
const tenths = (value: number) => canon(Math.round(value * 10) / 10);
const rungOf = ({ vram, target }: Machine) => ggufLadder.find((rung) => rung.model === getRecommendedModel(vram, target))!;

function machineCase(machine: Machine) {
  const rung = rungOf(machine);
  const onCard = weightsOnCardGB(rung, machine.vram, machine.target);
  return {
    model: rung.model,
    downloadGB: tenths(rung.sizeGB),
    memoryGB: tenths(memoryNeededGB(rung, machine.vram, machine.target)),
    weightsOnCardGB: tenths(onCard),
    weightsInRamGB: tenths(rung.weightsGB - onCard),
    tokensPerSecond: tenths(estimateTokensPerSecond(rung, machine.vram, machine.target)),
  };
}

function buildCases() {
  const exported: Record<string, unknown> = { ...recommendations };
  const constants = Object.entries(exported).filter((entry): entry is [string, number] => typeof entry[1] === "number");
  const unmeasured: [string, number | string, RuntimeTarget][] = [
    ["nothing known", 0, {}],
    ["a card and no RAM figure", 24, {}],
    ["a card that reads as NaN", "NaN", {}],
    ["a negative card", -1, { ram: 16 }],
    ["no RAM at all", 8, { ram: 0 }],
    ["an Intel Mac", 8, { platform: "darwin", arch: "x64", ram: 32 }],
    ["a Mac known only by its GPU share", 48, { platform: "darwin", arch: "arm64" }],
  ];
  return [
    {
      name: "ladder rungs",
      input: { op: "ladder" },
      expected: ggufLadder.map((rung) => ({
        ...rung,
        sizeGB: canon(rung.sizeGB),
        weightsGB: canon(rung.weightsGB),
        projectorGB: canon(rung.projectorGB),
        activeShare: canon(rung.activeShare),
      })),
    },
    { name: "ladderFor is the one ladder", input: { op: "ladderFor", target: {} }, expected: ladderFor({}).map((rung) => rung.model) },
    { name: "constants", input: { op: "constants" }, expected: Object.fromEntries(constants.map(([name, value]) => [name, canon(value)])) },
    ...MACHINES.map((machine) => ({
      name: machine.name,
      input: { op: "machine", vram: machine.vram, target: machine.target },
      expected: machineCase(machine),
    })),
    ...unmeasured.map(([name, vram, target]) => ({
      name,
      input: { op: "getRecommendedModel", vram, target },
      expected: getRecommendedModel(Number(vram), target),
    })),
    ...MACHINES.map(({ name, vram, target }) => {
      const download = getRecommendedDownload(vram, target);
      return { name: `download for ${name}`, input: { op: "getRecommendedDownload", vram, target }, expected: { ...download, size: String(download.size) } };
    }),
    ...["Apple M1", "Apple M2 Pro", "apple  m3 max", "Apple M1 Ultra", "AMD Ryzen 9 7950X", ""].map((cpuModel) => ({
      name: `chip class of "${cpuModel}"`,
      input: { op: "chipClassOf", cpuModel },
      expected: chipClassOf(cpuModel),
    })),
    {
      name: "supportsMlx on an Apple Silicon Mac",
      input: { op: "supportsMlx", target: { platform: "darwin", arch: "arm64" } },
      expected: supportsMlx({ platform: "darwin", arch: "arm64" }),
    },
    ...SWEEP.map((machine) => ({
      name: `sweep: ${machine.name}`,
      input: { op: "getRecommendedModel", vram: machine.vram, target: machine.target },
      expected: getRecommendedModel(machine.vram, machine.target),
    })),
  ];
}

describe("the model ladder across machines", () => {
  it("answers as the shared fixture does", async () => {
    const head = {
      area: "models",
      description: "The model ladder and what it picks for each machine. Written by app/src/__tests__/fixtures/modelRecommendations.test.ts.",
    };
    const cases = buildCases().map((fixture) => `    ${JSON.stringify(fixture)}`).join(",\n");
    const text = `${JSON.stringify(head, null, 2).slice(0, -2)},\n  "cases": [\n${cases}\n  ]\n}\n`;
    await expect(text).toMatchFileSnapshot(FILE);
  });

  it("only suggests what the machine can hold, however the memory is counted", () => {
    for (const machine of [...MACHINES, ...SWEEP]) {
      const rung = rungOf(machine);
      const { vram, target } = machine;
      const physical = target.platform === "darwin" ? target.ram! : vram + target.ram!;
      expect((rung.weightsGB + rung.projectorGB) * 1e9, machine.name).toBeLessThan((physical - 2) * 1024 ** 3);
      expect(estimateTokensPerSecond(rung, vram, target), machine.name).toBeGreaterThanOrEqual(rung.kind === "dense" ? 12 : 8);
    }
  });

  it("suggests the best-ranked model that fits and is fast enough", () => {
    for (const machine of [...MACHINES, ...SWEEP]) {
      const chosen = ggufLadder.indexOf(rungOf(machine));
      expect(rungFits(ggufLadder[chosen], machine.vram, machine.target), machine.name).toBe(true);
      for (const better of ggufLadder.slice(chosen + 1)) {
        expect(rungFits(better, machine.vram, machine.target), `${machine.name} could run ${better.label}`).toBe(false);
      }
    }
  });

  it("never gets worse with more RAM, a bigger card or a wider chip", () => {
    const rank = (machine: Machine) => ggufLadder.indexOf(rungOf(machine));
    const climbs = (row: Machine[]) => {
      for (let i = 1; i < row.length; i += 1) {
        expect(rank(row[i]), `${row[i].name} after ${row[i - 1].name}`).toBeGreaterThanOrEqual(rank(row[i - 1]));
      }
    };
    const columns = (grid: Machine[][]) => grid[0].map((_, i) => grid.map((row) => row[i]));
    for (const grid of [...PCS, MACS]) [...grid, ...columns(grid)].forEach(climbs);
  });

  it("gives every rung a machine of its own", () => {
    const used = new Set(SWEEP.map((machine) => rungOf(machine).label));
    // The first rung is for machines under 8 GB, which the sweep leaves out.
    const unused = ggufLadder.map((rung) => rung.label).filter((label) => !used.has(label));
    expect(unused).toEqual([ggufLadder[0].label]);
  });
});
