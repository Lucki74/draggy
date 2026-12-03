// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, waitFor } from "@testing-library/react";
import { existsSync } from "node:fs";
import path from "node:path";
import { FAMILIES, familyOf, orgOf } from "../stats/modelFamily";
import { ModelMark } from "../stats/parts";
import type { ModelLine } from "../stats/statistics";
import { ZERO } from "../stats/statistics";

const line = (over: Partial<ModelLine>): ModelLine => ({
  key: over.name ?? "m",
  name: "m",
  providerId: null,
  providerType: null,
  org: null,
  local: true,
  figures: ZERO,
  slot: 0,
  ...over,
});

function bridge(url: string | null) {
  const orgAvatar = vi.fn(async () => ({ success: true, url }));
  (window as unknown as { draggy: unknown }).draggy = { orgAvatar };
  return orgAvatar;
}

afterEach(() => {
  cleanup();
  delete (window as unknown as { draggy?: unknown }).draggy;
  Object.defineProperty(navigator, "onLine", { configurable: true, get: () => true });
});

describe("a model's family", () => {
  it("is read from the first family word in its name, local or cloud", () => {
    expect(familyOf("qwen3.6-27b-q4_k_m")).toBe("qwen");
    expect(familyOf("Llama-3.3-70B-Instruct-Q4_K_M")).toBe("meta");
    expect(familyOf("meta-llama/llama-4-scout")).toBe("meta");
    expect(familyOf("NVIDIA-Nemotron-Nano-9B-v2")).toBe("nvidia");
    expect(familyOf("nemotron-h-8b")).toBe("nvidia");
    expect(familyOf("gpt-5-mini")).toBe("openai");
    expect(familyOf("gpt-oss-20b-mxfp4")).toBe("openai");
    expect(familyOf("gemma-4-e4b-q8_0")).toBe("gemma");
    expect(familyOf("Mixtral-8x7B")).toBe("mistral");
    expect(familyOf("deepseek-r1-distill-qwen-7b")).toBe("deepseek");
    expect(familyOf("Phi-4-mini-instruct")).toBe("microsoft");
    expect(familyOf("GLM-4.6")).toBe("zai");
    expect(familyOf("granite-3.3-8b")).toBe("ibm");
    expect(familyOf("OLMo-2-1124-7B")).toBe("ai2");
    expect(familyOf("Hermes-3-Llama-3.1-8B")).toBe("nousresearch");
  });

  it("never finds a family inside another word, and leaves a name with none to the next rule", () => {
    expect(familyOf("dolphin-2.9")).toBeNull();
    expect(familyOf("my-finetune-v2")).toBeNull();
    expect(familyOf("")).toBeNull();
  });

  it("does not take a checkpoint, a lookalike or a longer word for a family", () => {
    expect(familyOf("mymodel-step2000-q4")).toBeNull();
    expect(familyOf("step3")).toBe("stepfun");
    expect(familyOf("gpt4all-falcon")).toBe("tii");
    expect(familyOf("gpt4o-mini")).toBe("openai");
    expect(familyOf("metamath-mistral-7b")).toBe("mistral");
    expect(familyOf("Yi-1.5-9B-Chat")).toBe("yi");
    expect(familyOf("yizhao-7b")).toBeNull();
    expect(familyOf("phind-codellama-34b")).toBe("meta");
    expect(familyOf("phi3-mini")).toBe("microsoft");
  });

  it("has a logo file for every family", () => {
    for (const [logo] of FAMILIES) {
      expect(existsSync(path.join(__dirname, "../providers/icons", `${logo}.svg`)), logo).toBe(true);
    }
  });

  it("takes the organization from a Hugging Face repo id only", () => {
    expect(orgOf("Qwen/Qwen3.6-27B")).toBe("Qwen");
    expect(orgOf("my-model")).toBeNull();
    expect(orgOf(null)).toBeNull();
  });
});

describe("a model's icon", () => {
  it("shows the family logo before the provider's, and never asks for an avatar then", () => {
    const orgAvatar = bridge("data:image/png;base64,AA==");
    const { container } = render(<ModelMark line={line({ name: "claude-sonnet-4-5", local: false, providerType: "anthropic", org: "x" })} />);
    expect(container.querySelector("[data-icon]")?.getAttribute("data-icon")).toBe("claude");
    expect(orgAvatar).not.toHaveBeenCalled();
  });

  it("shows a cloud provider's logo when the name names no family", () => {
    bridge(null);
    const { container } = render(<ModelMark line={line({ name: "sonnet-latest", local: false, providerType: "openrouter" })} />);
    expect(container.querySelector("[data-icon]")?.getAttribute("data-icon")).toBe("openrouter");
  });

  it("shows a local model's Hugging Face organization avatar, asking the hub only when online", async () => {
    const orgAvatar = bridge("data:image/png;base64,AA==");
    const { container } = render(<ModelMark line={line({ name: "custom-merge-q4", org: "SomeLab" })} />);
    await waitFor(() => expect(container.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,AA=="));
    expect(orgAvatar).toHaveBeenCalledWith("SomeLab", true);
    cleanup();

    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false });
    const offline = bridge(null);
    const view = render(<ModelMark line={line({ name: "other-merge", org: "OtherLab" })} />);
    await waitFor(() => expect(offline).toHaveBeenCalledWith("OtherLab", false));
    expect(view.container.textContent).toBe("O");
  });

  it("shows the letter and asks nothing for a name that matches nothing and has no organization", () => {
    const orgAvatar = bridge("data:image/png;base64,AA==");
    const { container } = render(<ModelMark line={line({ name: "my-own-server-model" })} />);
    expect(container.textContent).toBe("M");
    expect(orgAvatar).not.toHaveBeenCalled();
  });
});
