// @vitest-environment jsdom
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, render, waitFor } from "@testing-library/react";
import { modelLogo } from "../providers/modelLogo";
import { ModelIcon } from "../providers/ModelIcon";
import { orgOf } from "../stats/useOrgAvatar";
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

/** Where Settings' old list, Statistics' old list and the shared matcher part ways: [name, settings, statistics, now]. */
const DIFFERENCES: [string, string | null, string | null, string | null][] = [
  // The family named first wins.
  ["deepseek-r1-distill-qwen-7b", "qwen", "deepseek", "deepseek"],
  ["deepseek-r1-distill-llama-70b", "meta", "deepseek", "deepseek"],
  ["Hermes-3-Llama-3.1-8B", "meta", "nousresearch", "nousresearch"],
  ["nous-hermes-2-mixtral-8x7b-dpo", "mistral", "nousresearch", "nousresearch"],
  ["OpenHermes-2.5-Mistral-7B", "mistral", "mistral", "nousresearch"],
  ["google_gemma-3-12b-it", "gemma", "gemma", "gemma"],
  ["google/gemma-3-27b-it", "gemini", "gemma", "gemma"],
  // Meta's licence puts Llama first in a derived model's name, so its maker is named second.
  ["llama-3.1-nemotron-70b", "meta", "meta", "nvidia"],
  ["llama-3.1-sonar-small", "meta", "meta", "perplexity"],
  ["Llama-3.1-Tulu-3-8B", "meta", "meta", "ai2"],
  // Only Settings knew these.
  ["o3", "openai", null, "openai"],
  ["o4-mini", "openai", null, "openai"],
  ["codex-mini-latest", "openai", null, "openai"],
  ["opus", "claude", null, "claude"],
  ["sonnet-latest", "claude", null, "claude"],
  ["Haiku 4.5", "claude", null, "claude"],
  ["palm-2", "gemini", null, "gemini"],
  ["step-3.5-flash", "stepfun", null, "stepfun"],
  ["seed-oss-36b", "doubao", null, "doubao"],
  ["stable-diffusion-3.5", "stability", null, "stability"],
  ["tinyllama-1.1b", "meta", null, "meta"],
  ["firellava-13b", "llava", null, "llava"],
  ["codeqwen-7b", "qwen", null, "qwen"],
  ["DeepHermes-3-24B", "nousresearch", null, "nousresearch"],
  // Only Settings read the owner, and only when nothing else matched does it count now.
  ["tencent/hy3", "hunyuan", null, "hunyuan"],
  ["baidu/cobuddy", "baidu", null, "baidu"],
  ["google/lyria-3", "gemini", null, "gemini"],
  ["bytedance/ui-tars-1.5-7b", "doubao", null, "doubao"],
  ["microsoft/Fara-7B", "microsoft", "microsoft", "microsoft"],
  ["nvidia/Qwen3-32B-FP8", "nvidia", "nvidia", "qwen"],
  // Only Statistics knew these.
  ["Yi-1.5-9B-Chat", "yi", "yi", "yi"],
  ["accounts/fireworks/models/yi-34b", null, "yi", "yi"],
  ["voxtral-small-latest", null, "mistral", "mistral"],
  ["zephyr-7b-beta", null, "huggingface", "huggingface"],
  ["SmolLM3-3B", null, "huggingface", "huggingface"],
  ["Tulu-3-8B", null, "ai2", "ai2"],
  ["qvq-72b-preview", null, "qwen", "qwen"],
  // A wrong logo in one of them or in both.
  ["MiniMaxAI/MiniMax-M2.5", "xai", "minimax", "minimax"],
  ["writer/palmyra-x5", "gemini", null, null],
  ["Noromaid-13B-GPTQ", "openai", "openai", null],
  ["gpt4all-falcon", "openai", "tii", "tii"],
  ["gpt-neox-20b", "openai", "openai", null],
  ["gpt-j-6b", "openai", "openai", null],
  ["opus-mt-en-de", "claude", null, null],
  ["marco-o1", "openai", null, null],
  ["my-stable-merge", "stability", null, null],
  ["ollama/custom", "meta", null, null],
  ["mymodel-step-2000", "stepfun", null, null],
  ["commander-7b", null, "cohere", null],
  ["solaris-7b", "upstage", "upstage", null],
];

describe("a model's logo", () => {
  it.each(DIFFERENCES)("%s: %s in Settings and %s in Statistics is now %s", (name, _settings, _statistics, now) => {
    expect(modelLogo(name) ?? null).toBe(now);
  });

  it.each([
    ["mistral-5-nano", "mistral"],
    ["Mixtral-8x7B", "mistral"],
    ["labs-leanstral-1-5", "mistral"],
    ["qwen4-35b-a3b-speed-projected", "qwen"],
    ["Qwen4-35B-A3B-UD-IQ2_M", "qwen"],
    ["unsloth/Qwen3-8B-GGUF:Q4_K_M", "qwen"],
    ["deepseek-v4.1-flash", "deepseek"],
    ["gpt-5-mini", "openai"],
    ["gpt4o-mini", "openai"],
    ["gpt-oss-20b-mxfp4", "openai"],
    ["chatgpt-4o-latest", "openai"],
    ["openai/o3-pro", "openai"],
    ["nemotron-h-8b", "nvidia"],
    ["nvidia/llama-3.1-nemotron-70b-instruct", "nvidia"],
    ["NVIDIA-Nemotron-Nano-9B-v2", "nvidia"],
    ["Llama-3.3-70B-Instruct-Q4_K_M", "meta"],
    ["meta-llama/llama-4-scout", "meta"],
    ["phind-codellama-34b", "meta"],
    ["gemma-4-e4b-q8_0", "gemma"],
    ["gemini-3-pro", "gemini"],
    ["claude-sonnet-4-5", "claude"],
    ["us.anthropic.claude-opus-4-5", "claude"],
    ["x-ai/grok-4", "xai"],
    ["GLM-4.6", "zai"],
    ["kimi-k2", "moonshot"],
    ["moonshotai/Kimi-K2.5", "moonshot"],
    ["Phi-4-mini-instruct", "microsoft"],
    ["phi3-mini", "microsoft"],
    ["granite-3.3-8b", "ibm"],
    ["OLMo-2-1124-7B", "ai2"],
    ["step3", "stepfun"],
    ["command-r-plus", "cohere"],
    ["metamath-mistral-7b", "mistral"],
  ])("%s is %s", (name, logo) => {
    expect(modelLogo(name)).toBe(logo);
  });

  it.each(["dolphin-2.9", "my-finetune-v2", "mymodel-step2000-q4", "yizhao-7b", "openrouter/auto", "llamacpp-server", ""])(
    "finds nothing in %j rather than a wrong logo",
    (name) => {
      expect(modelLogo(name)).toBeUndefined();
    },
  );

  it("reads a provider reference by its model, not by the provider it runs on", () => {
    expect(modelLogo("@openai/qwen3-8b")).toBe("qwen");
    expect(modelLogo("@openai/house-model")).toBeUndefined();
    expect(modelLogo("@router/x-ai/fast-1")).toBe("xai");
  });

  it("takes the organization from a Hugging Face repo id only", () => {
    expect(orgOf("Qwen/Qwen3.6-27B")).toBe("Qwen");
    expect(orgOf("my-model")).toBeNull();
    expect(orgOf(null)).toBeNull();
  });
});

describe("a model's icon", () => {
  it("is drawn from a file for every logo a name can give, and hidden from screen readers", () => {
    for (const logo of new Set(DIFFERENCES.flatMap(([, , , now]) => now ?? []))) {
      const name = DIFFERENCES.find(([, , , now]) => now === logo)![0];
      const { container } = render(<ModelIcon model={name} name={name} />);
      const icon = container.querySelector(`[data-icon="${logo}"]`);
      expect(icon, logo).not.toBeNull();
      expect(icon!.getAttribute("aria-hidden"), logo).toBe("true");
      cleanup();
    }
  });

  it("shows the family logo before the provider's, and never asks for an avatar then", () => {
    const orgAvatar = bridge("data:image/png;base64,AA==");
    const { container } = render(<ModelMark line={line({ name: "claude-sonnet-4-5", local: false, providerType: "anthropic", org: "x" })} />);
    expect(container.querySelector("[data-icon]")?.getAttribute("data-icon")).toBe("claude");
    expect(orgAvatar).not.toHaveBeenCalled();
  });

  it("shows a cloud provider's logo when the name names no family", () => {
    bridge(null);
    const { container } = render(<ModelMark line={line({ name: "house-model", local: false, providerType: "openrouter" })} />);
    expect(container.querySelector("[data-icon]")?.getAttribute("data-icon")).toBe("openrouter");
  });

  it("shows a local model's Hugging Face organization avatar, even when navigator.onLine is false", async () => {
    Object.defineProperty(navigator, "onLine", { configurable: true, get: () => false });
    const orgAvatar = bridge("data:image/png;base64,AA==");
    const { container } = render(<ModelMark line={line({ name: "custom-merge-q4", org: "SomeLab" })} />);
    await waitFor(() => expect(container.querySelector("img")?.getAttribute("src")).toBe("data:image/png;base64,AA=="));
    expect(orgAvatar).toHaveBeenCalledWith("SomeLab");
    cleanup();

    const missing = bridge(null);
    const view = render(<ModelMark line={line({ name: "other-merge", org: "OtherLab" })} />);
    await waitFor(() => expect(missing).toHaveBeenCalledWith("OtherLab"));
    expect(view.container.textContent).toBe("O");
  });

  it("shows the letter and asks nothing for a name that matches nothing and has no organization", () => {
    const orgAvatar = bridge("data:image/png;base64,AA==");
    const { container } = render(<ModelMark line={line({ name: "my-own-server-model" })} />);
    expect(container.textContent).toBe("M");
    expect(orgAvatar).not.toHaveBeenCalled();
  });
});
