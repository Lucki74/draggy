import { describe, expect, it } from "vitest";
import {
  chipClassOf,
  getRecommendedDownload,
  getRecommendedModel,
  estimateTokensPerSecond,
  ggufLadder,
  ladderFor,
  memoryNeededGB,
  mlxLadder,
  modelRecommendations,
  rungFits,
  supportsMlx,
  weightsOnCardGB,
} from "../modelRecommendations";

const MAC = { platform: "darwin", arch: "arm64", llamaVersion: "0.33.3" };

const ladders = [
  { name: "gguf", ladder: ggufLadder, target: {} },
  { name: "mlx", ladder: mlxLadder, target: MAC },
];

const labelOf = (model: string) => ggufLadder.find((entry) => entry.model === model)?.label;
const indexOf = (model: string) => ggufLadder.findIndex((entry) => entry.model === model);

describe.each(ladders)("sizing the first-launch model ($name)", ({ ladder, target }) => {
  const smallest = ladder[0];

  it("gives a machine with no usable graphics memory the smallest model", () => {
    expect(getRecommendedModel(0, target)).toBe(smallest.model);
  });

  it("does the same below the bottom rung", () => {
    expect(getRecommendedModel(memoryNeededGB(smallest, 0) / 2, target)).toBe(smallest.model);
  });

  it("copes with a card it could not measure", () => {
    expect(getRecommendedModel(Number.NaN, target)).toBe(smallest.model);
    expect(getRecommendedModel(-1, target)).toBe(smallest.model);
  });

  it("never recommends a rung the machine cannot run", () => {
    for (let vram = 0; vram <= 128; vram += 0.25) {
      const chosen = ladder.find((entry) => entry.model === getRecommendedModel(vram, target))!;
      if (chosen === smallest) continue;
      expect(rungFits(chosen, vram, target), `${vram} GB chose ${chosen.label}`).toBe(true);
    }
  });

  it("only ever climbs as the memory grows", () => {
    let previous = -1;
    for (let vram = 0; vram <= 600; vram += 0.25) {
      const rung = indexOf(getRecommendedModel(vram, target));
      expect(rung, `${vram} GB`).toBeGreaterThanOrEqual(previous);
      previous = rung;
    }
  });

  it("never picks a rung that waits on upstream llama.cpp", () => {
    for (let vram = 0; vram <= 1024; vram += 8) {
      const chosen = ladder[indexOf(getRecommendedModel(vram, { ...target, ram: vram }))];
      expect(chosen.pending, chosen.label).toBe(false);
    }
  });
});

describe("choosing between the two ladders", () => {
  it("leaves an Intel Mac on the GGUF builds", () => {
    // MLX is Apple's framework for Apple's silicon. There is no unified memory
    // on an Intel Mac and no MLX runtime to use it.
    expect(supportsMlx({ ...MAC, arch: "x64" })).toBe(false);
    expect(ladderFor({ ...MAC, arch: "x64" })).toBe(ggufLadder);
  });

  it("leaves Linux and Windows on the GGUF builds", () => {
    for (const platform of ["linux", "win32"]) {
      expect(supportsMlx({ platform, arch: "arm64", llamaVersion: "0.33.3" })).toBe(
        false,
      );
      expect(ladderFor({ platform, arch: "x64" })).toBe(ggufLadder);
    }
  });

  it("falls back when the version cannot be read at all", () => {
    expect(supportsMlx({ ...MAC, llamaVersion: null })).toBe(false);
    expect(supportsMlx({ ...MAC, llamaVersion: "" })).toBe(false);
    expect(supportsMlx({ ...MAC, llamaVersion: "unknown" })).toBe(false);
    expect(supportsMlx({ platform: "darwin", arch: "arm64" })).toBe(false);
  });

  it("defaults to the PC ladder when nothing is known", () => {
    expect(ladderFor()).toBe(ggufLadder);
    expect(modelRecommendations).toBe(ggufLadder);
  });
});

describe("RAM alongside VRAM, on a PC", () => {
  const rung = (label: string) => ggufLadder.find((entry) => entry.label === label)!;

  it("reads the card alone when no RAM is reported", () => {
    expect(labelOf(getRecommendedModel(8, {}))).toBe("Qwen 3.5 4B Q6");
    expect(labelOf(getRecommendedModel(24, { platform: "linux" }))).toBe("Muse Glimmer 1.5 30B");
  });

  it("gives an 8 GB card with 32 GB of RAM the 35B MoE at four bits", () => {
    expect(labelOf(getRecommendedModel(8, { ram: 32 }))).toBe("Qwen 4 35B");
  });

  it("climbs with RAM on the same card", () => {
    const labels = [8, 16, 32, 64].map((ram) => labelOf(getRecommendedModel(8, { ram })));
    expect(labels).toEqual(["MiniCPM 5 15B", "MiniCPM 5 15B", "Qwen 4 35B", "NemoChonk Nano 95B"]);
  });

  it("passes over a better dense model that would crawl from RAM", () => {
    // 16 GB of weights fit in 40 GB of memory, but most of them would be read from RAM for every token.
    const glimmer = rung("Muse Glimmer 1.5 30B");
    expect(memoryNeededGB(glimmer, 8, { ram: 32 })).toBeLessThan(20);
    expect(estimateTokensPerSecond(glimmer, 8, { ram: 32 })).toBeLessThan(4);
    expect(rungFits(glimmer, 8, { ram: 32 })).toBe(false);
    expect(rungFits(glimmer, 24, { ram: 32 })).toBe(true);
  });

  it("keeps dense models small on the CPU, however much RAM there is", () => {
    expect(rungFits(rung("Qwen 3.5 4B"), 0, { ram: 256 })).toBe(true);
    expect(rungFits(rung("Nemotron 3.5 Bolt E4B"), 0, { ram: 256 })).toBe(false);
  });

  it("plans integrated graphics for RAM alone", () => {
    for (const ram of [8, 16, 32, 64]) {
      expect(getRecommendedModel(1.5, { ram })).toBe(getRecommendedModel(0, { ram }));
    }
  });

  it("leaves room on the card for the context and the projector", () => {
    const qwen = rung("Qwen 4 35B");
    // Windows keeps 2 GB of an 8 GB card, Linux 1 GB. The context takes 1.7 GB of the rest and the projector 0.9.
    expect(weightsOnCardGB(qwen, 8, { platform: "win32", ram: 32 })).toBeCloseTo(3.72, 1);
    expect(weightsOnCardGB(qwen, 8, { platform: "linux", ram: 32 })).toBeCloseTo(4.79, 1);
  });

  it("counts a file part that stays on disk in the download only", () => {
    const qwen = rung("Qwen 4 35B");
    expect(qwen.sizeGB).toBeGreaterThan(36);
    expect(memoryNeededGB(qwen, 8, { ram: 32 })).toBeLessThan(25);
  });
});

describe("chip class on Apple Silicon", () => {
  it("reads the variant out of the CPU string", () => {
    expect(chipClassOf("Apple M1")).toBe("base");
    expect(chipClassOf("Apple M2 Pro")).toBe("pro");
    expect(chipClassOf("Apple M3 Max")).toBe("max");
    expect(chipClassOf("Apple M1 Ultra")).toBe("ultra");
  });

  it("defaults unknown and non-Apple CPUs to the most conservative class", () => {
    expect(chipClassOf("AMD Ryzen 9 7950X")).toBe("base");
    expect(chipClassOf(undefined)).toBe("base");
    expect(chipClassOf(null)).toBe("base");
  });

  it("counts unified memory once, whatever the vram copy says", () => {
    const target = { ...MAC, ram: 16, cpuModel: "Apple M4" };
    const picks = [0, 5, 12, 16].map((vram) => labelOf(getRecommendedModel(vram, target)));
    expect(picks).toEqual(Array(4).fill("MiniCPM 5 15B"));
    // The same numbers on a PC are two pools, which hold far more.
    expect(labelOf(getRecommendedModel(12, { platform: "win32", arch: "x64", ram: 16 }))).toBe("Qwen 4 35B IQ4");
  });

  it("gives a wide chip a dense model that a base chip would answer slowly from", () => {
    const pick = (cpuModel: string) => labelOf(getRecommendedModel(0, { ...MAC, ram: 48, cpuModel }));
    expect(pick("Apple M4")).toBe("Qwen 4 35B");
    expect(pick("Apple M4 Max")).toBe("Muse Glimmer 1.5 30B");
  });

  it("reaches the top of the ladder on the largest Mac", () => {
    expect(getRecommendedModel(0, { ...MAC, ram: 512, cpuModel: "Apple M3 Ultra" })).toBe(mlxLadder.at(-1)!.model);
  });
});

describe("what is in the ladders", () => {
  it("keeps MLX tags out of the ladder every other machine uses", () => {
    // An -mlx tag on a PC downloads gigabytes that nothing there can run.
    for (const entry of ggufLadder) {
      expect(entry.model, entry.model).not.toContain("mlx");
    }
  });

  it("never offers a quantisation that needs hardware we cannot detect", () => {
    // nvfp4 and mxfp8 want Blackwell tensor cores. Draggy does not know which
    // card it has, so a default that assumes one would strand older ones.
    for (const entry of [...ggufLadder, ...mlxLadder]) {
      expect(entry.model, entry.model).not.toMatch(/nvfp4|mxfp8/);
    }
  });

  it("offers nothing below 4 bits", () => {
    // Fewer bits lose the thread in long conversations. A tag this cannot read fails too, rather than slip through.
    for (const entry of ggufLadder) {
      const bits = /:(?:UD-)?I?Q(\d)_/.exec(entry.model)?.[1];
      expect(Number(bits), entry.model).toBeGreaterThanOrEqual(4);
    }
  });

  it("names a tag rather than a bare family", () => {
    // "qwen3.5" pulls whatever latest happens to be, which is not a size.
    for (const entry of [...ggufLadder, ...mlxLadder]) {
      expect(entry.model, entry.model).toContain(":");
    }
  });
});

describe("recommended download for automatic setup", () => {
  it("resolves a downloadable Hugging Face GGUF package for any VRAM", () => {
    for (let vram = 0; vram <= 32; vram += 2) {
      const download = getRecommendedDownload(vram);
      expect(download.model).toBeTruthy();
      expect(download.label).toBeTruthy();
      expect(download.reference).toMatch(/^[\w.-]+\/[\w.-]+:[\w-]+$/);
      expect(download.size).toBeGreaterThan(100_000_000);
    }
  });

  it("scales up model size with higher VRAM hardware", () => {
    const small = getRecommendedDownload(2);
    const large = getRecommendedDownload(16);
    expect(large.size).toBeGreaterThan(small.size);
  });

  it("gives every rung its own model, the one its label names", () => {
    // The old table sent a "Qwen 3.5 9B" rung to Llama 3.1 and left every rung above 14 GB on
    // the same default, so a 24 GB card was handed an 8B model under a 31B label.
    const repos = ggufLadder.map((entry) => entry.model);
    expect(new Set(repos).size).toBe(repos.length);
    for (const entry of ggufLadder) {
      const family = entry.label.split(" ")[0].toLowerCase();
      expect(entry.model.toLowerCase(), entry.label).toContain(family);
    }
  });

  it("never holds more in memory than it downloads", () => {
    for (const entry of ggufLadder) {
      expect(entry.weightsGB + entry.projectorGB, entry.label).toBeLessThanOrEqual(entry.sizeGB);
      // A dense model reads nearly all of itself for each token, an MoE a small part.
      expect(entry.activeShare > 0.5, entry.label).toBe(entry.kind === "dense");
    }
  });

  it("climbs in size through each model's quantisations", () => {
    // Quality order puts a bigger quant of the same weights above a smaller one.
    const repos = new Map<string, number>();
    for (const entry of ggufLadder) {
      const repo = entry.model.split(":")[0];
      expect(entry.sizeGB, entry.label).toBeGreaterThan(repos.get(repo) ?? 0);
      repos.set(repo, entry.sizeGB);
    }
  });
});

describe("the first-run download", () => {
  it("is the model the machine is suggested, not a smaller one", () => {
    for (const [vram, ram] of [[0, 16], [8, 32], [12, 64], [24, 128]]) {
      expect(getRecommendedDownload(vram, { ram }).model).toBe(getRecommendedModel(vram, { ram }));
    }
  });
});
