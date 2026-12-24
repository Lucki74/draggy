import { describe, expect, it } from "vitest";
import { EMBED_TIERS, isEmbedModel, planEmbedModel, tierForEmbed, tierOfEmbed } from "../embedModel";

describe("sizing the embedding model to the machine", () => {
  it("climbs the ladder as memory grows", () => {
    expect(tierForEmbed(0).model).toBe("bekko-embedding-v1-a8m");
    expect(tierForEmbed(1.9).model).toBe("bekko-embedding-v1-a8m");
    expect(tierForEmbed(2).model).toBe("bekko-embedding-v1-a25m");
    expect(tierForEmbed(5.9).model).toBe("bekko-embedding-v1-a25m");
    expect(tierForEmbed(6).model).toBe("embeddinggemma-2");
    expect(tierForEmbed(96).model).toBe("embeddinggemma-2");
  });

  it("falls to the smallest rung when the card cannot be read", () => {
    expect(tierForEmbed(0).model).toBe(EMBED_TIERS[0].model);
    expect(tierForEmbed(Number.NaN).model).toBe(EMBED_TIERS[0].model);
    expect(tierForEmbed(-4).model).toBe(EMBED_TIERS[0].model);
  });

  it("only rises, never falls, as memory grows", () => {
    let last = -1;
    for (const tier of EMBED_TIERS) {
      expect(tier.vram).toBeGreaterThan(last);
      last = tier.vram;
    }
  });

  it("names the rung a model belongs to", () => {
    expect(tierOfEmbed("embeddinggemma-2")?.label).toBe("EmbeddingGemma 2");
    expect(tierOfEmbed("mistral")).toBeNull();
  });

  it("gives every rung something the downloader can resolve, never a bare name", () => {
    for (const tier of EMBED_TIERS) expect(tier.reference).toMatch(/^[\w.-]+\/[\w.-]+:[\w]+$/);
  });
});

describe("planning what indexing will run", () => {
  it("uses the sized model when it is already installed", () => {
    const plan = planEmbedModel({ installed: ["bekko-embedding-v1-a25m-Q8_0.gguf"], vram: 3.5 });

    expect(plan.model).toBe("bekko-embedding-v1-a25m-Q8_0.gguf");
    expect(plan.source).toBe("sized");
    expect(plan.download).toBeNull();
  });

  it("asks for a download when the sized model is missing", () => {
    const plan = planEmbedModel({ installed: ["llama3.2:3b"], vram: 3.5 });

    expect(plan.model).toBe("bekko-embedding-v1-a25m");
    expect(plan.download?.model).toBe("bekko-embedding-v1-a25m");
    expect(plan.download?.reference).toBe("hotchpotch/bekko-embedding-v1-a25m-GGUF:Q8_0");
    expect(plan.download?.downloadGB).toBeGreaterThan(0);
  });

  it("honours a model the user pinned", () => {
    const plan = planEmbedModel({
      override: "bge-m3",
      installed: ["bge-m3", "nomic-embed-text"],
      vram: 6,
    });

    expect(plan.model).toBe("bge-m3");
    expect(plan.source).toBe("chosen");
    expect(plan.download).toBeNull();
  });

  it("reverts to automatic when the pinned model has been removed", () => {
    const plan = planEmbedModel({
      override: "bge-m3",
      installed: ["bekko-embedding-v1-a25m-Q8_0.gguf"],
      vram: 2,
    });

    expect(plan.model).toBe("bekko-embedding-v1-a25m-Q8_0.gguf");
    expect(plan.source).toBe("sized");
    expect(plan.download).toBeNull();
  });

  it("treats blank and whitespace as automatic", () => {
    for (const override of ["", "   ", undefined]) {
      const plan = planEmbedModel({ override, installed: [], vram: 0 });
      expect(plan.source).toBe("sized");
      expect(plan.model).toBe("bekko-embedding-v1-a8m");
    }
  });

  it("matches a re-quantised build already on disk", () => {
    const plan = planEmbedModel({
      installed: ["embeddinggemma-2-BF16.gguf"],
      vram: 7,
    });

    expect(plan.model).toBe("embeddinggemma-2-BF16.gguf");
    expect(plan.download).toBeNull();
  });
});

describe("telling an embedding download from a chat one", () => {
  it("recognises the tiers and a pinned override", () => {
    for (const tier of EMBED_TIERS) expect(isEmbedModel(tier.reference)).toBe(true);
    expect(isEmbedModel("nomic-embed-text")).toBe(true);
    expect(isEmbedModel("all-minilm")).toBe(true);
    expect(isEmbedModel("my-custom-vectors", "My-Custom-Vectors ")).toBe(true);
  });

  it("recognises embedding families by name", () => {
    expect(isEmbedModel("bge-m3")).toBe(true);
  });

  it("rejects chat and code models", () => {
    expect(isEmbedModel("ornith-ai/Ornith-1.5-35B-A3B-GGUF:Q4_K_M")).toBe(false);
    expect(isEmbedModel("phi-4-Q4_K_M.gguf")).toBe(false);
    expect(isEmbedModel("qwen3:8b")).toBe(false);
    expect(isEmbedModel("qwen3:8b", "bge-m3")).toBe(false);
  });
});
