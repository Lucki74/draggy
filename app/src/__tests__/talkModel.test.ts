import { describe, expect, it } from "vitest";
import { installedMatch, planTalkModel } from "../voice/talkModel";

describe("recognising a model already on disk", () => {
  it("matches the exact file", () => {
    expect(installedMatch("a.gguf", ["b.gguf", "a.gguf"])).toBe("a.gguf");
  });

  it("matches any build of the family a rung is named after", () => {
    expect(installedMatch("gemma-4-e4b-it", ["gemma-4-E4B-it-Q4_K_M.gguf"])).toBe("gemma-4-E4B-it-Q4_K_M.gguf");
    expect(installedMatch("gemma-4-e4b-it", ["gemma-4-E4B-it-Q8_0.gguf"])).toBe("gemma-4-E4B-it-Q8_0.gguf");
  });

  it("ignores case and stray spacing", () => {
    expect(installedMatch("Gemma-4-E4B-IT", [" gemma-4-e4b-it-q4_k_m.gguf "])).toBe(" gemma-4-e4b-it-q4_k_m.gguf ");
  });

  it("does not match a different size in the same family", () => {
    expect(installedMatch("gemma-4-e4b-it", ["gemma-4-E2B-it-Q4_K_M.gguf", "gemma-4-12b-it-Q4_K_M.gguf"])).toBeNull();
  });

  it("has nothing to say about an empty name", () => {
    expect(installedMatch("", ["a.gguf"])).toBeNull();
  });
});

describe("planning what Talk will run", () => {
  it("answers with the chat model", () => {
    expect(planTalkModel({ chatModel: "chat.gguf", installed: ["chat.gguf", "gemma-4-E4B-it-Q4_K_M.gguf"] })).toBe("chat.gguf");
  });

  it("honours a model the user pinned", () => {
    expect(planTalkModel({ override: "my-model.gguf", chatModel: "chat.gguf", installed: ["my-model.gguf", "chat.gguf"] })).toBe(
      "my-model.gguf",
    );
  });

  it("reverts to the chat model when the pinned model has been removed", () => {
    // Deleting a model is not a request to download it again.
    expect(planTalkModel({ override: "my-model.gguf", chatModel: "chat.gguf", installed: ["chat.gguf"] })).toBe("chat.gguf");
  });

  it("treats blank and whitespace as the chat model", () => {
    for (const override of ["", "   ", undefined]) {
      expect(planTalkModel({ override, chatModel: "chat.gguf", installed: ["chat.gguf"] })).toBe("chat.gguf");
    }
  });

  it("answers with a provider's model, which is never on disk", () => {
    expect(planTalkModel({ chatModel: "@openai/gpt-5-mini", installed: [] })).toBe("@openai/gpt-5-mini");
  });

  it("has no model when neither the pinned nor the chat model is usable", () => {
    expect(planTalkModel({ chatModel: "", installed: ["gemma-4-E4B-it-Q4_K_M.gguf"] })).toBe("");
    expect(planTalkModel({ override: "gone.gguf", chatModel: "also-gone.gguf", installed: [] })).toBe("");
  });
});
