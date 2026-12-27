// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { loadSettings } from "../app/settings";
import { SETTINGS_KEY } from "../storage";

afterEach(() => localStorage.clear());

describe("a Claude model saved as `default`", () => {
  it("opens as `opus`, the model it named, in Chat and Code, and leaves other providers' models alone", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "@claude/default", codeModel: "@claude-2/default" }));
    expect(loadSettings()).toMatchObject({ modelName: "@claude/opus", codeModel: "@claude-2/opus" });

    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "@openai/default", codeModel: "@claude/haiku" }));
    expect(loadSettings()).toMatchObject({ modelName: "@openai/default", codeModel: "@claude/haiku" });
  });
});

describe("a saved model its provider shut down", () => {
  it("opens as the model that took over, and leaves the same name at another provider alone", () => {
    localStorage.setItem(
      SETTINGS_KEY,
      JSON.stringify({ modelName: "@deepseek/deepseek-chat", codeModel: "@deepseek-2/deepseek-reasoner", summaryModel: "@openai/gpt-5-mini", auxModel: "@relay/deepseek-chat" }),
    );
    expect(loadSettings()).toMatchObject({
      modelName: "@deepseek/deepseek-flash",
      codeModel: "@deepseek-2/deepseek-flash",
      summaryModel: "@openai/gpt-6-luna",
      auxModel: "@relay/deepseek-chat",
    });
  });
});

describe("a ChatGPT model saved as gpt-5.5", () => {
  it("opens as gpt-6-astra, Codex's first pick, and leaves the OpenAI key's gpt-5.5 alone", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "@chatgpt/gpt-5.5", codeModel: "@openai/gpt-5.5" }));
    expect(loadSettings()).toMatchObject({ modelName: "@chatgpt/gpt-6-astra", codeModel: "@openai/gpt-5.5" });
  });
});
