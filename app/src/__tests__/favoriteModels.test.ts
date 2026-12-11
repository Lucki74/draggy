// @vitest-environment jsdom
import { afterEach, describe, expect, it } from "vitest";
import { loadSettings } from "../app/settings";
import { patchForMode, settingsForMode } from "../app/modes";
import { sanitizeFavoriteModels, toggleFavoriteModel } from "../providers/favoriteModels";
import { SETTINGS_KEY } from "../storage";

afterEach(() => localStorage.clear());

describe("starring a model", () => {
  it("adds it at the end, and removes it when starred again", () => {
    expect(toggleFavoriteModel(undefined, "qwen3-8b.gguf")).toEqual(["qwen3-8b.gguf"]);
    expect(toggleFavoriteModel(["qwen3-8b.gguf"], "@openai/gpt-x")).toEqual(["qwen3-8b.gguf", "@openai/gpt-x"]);
    expect(toggleFavoriteModel(["qwen3-8b.gguf", "@openai/gpt-x"], "qwen3-8b.gguf")).toEqual(["@openai/gpt-x"]);
  });

  it("ignores a blank name and repairs a damaged list on the way", () => {
    expect(toggleFavoriteModel(["a.gguf"], "  ")).toEqual(["a.gguf"]);
    expect(toggleFavoriteModel(["a.gguf", "a.gguf", ""], "b.gguf")).toEqual(["a.gguf", "b.gguf"]);
  });
});

describe("a saved favorites list", () => {
  it("keeps trimmed names once each, in the order they were starred", () => {
    expect(sanitizeFavoriteModels([" b.gguf ", "a.gguf", "b.gguf", "", 4, null, "@lm/q"])).toEqual(["b.gguf", "a.gguf", "@lm/q"]);
  });

  it("reads anything but a list as empty", () => {
    for (const raw of [undefined, null, "a.gguf", { a: 1 }, 3]) expect(sanitizeFavoriteModels(raw)).toEqual([]);
  });
});

describe("favorites in the settings", () => {
  it("start empty", () => {
    expect(loadSettings().favoriteModels).toEqual([]);
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ modelName: "a.gguf" }));
    expect(loadSettings().favoriteModels).toEqual([]);
  });

  it("come back as saved", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ favoriteModels: ["@openai/gpt-x", "a.gguf"] }));
    expect(loadSettings().favoriteModels).toEqual(["@openai/gpt-x", "a.gguf"]);
  });

  it("are repaired and saved back when the stored value is damaged", () => {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ favoriteModels: ["a.gguf", "a.gguf", 7] }));
    expect(loadSettings().favoriteModels).toEqual(["a.gguf"]);
    expect(JSON.parse(localStorage.getItem(SETTINGS_KEY)!).favoriteModels).toEqual(["a.gguf"]);

    localStorage.setItem(SETTINGS_KEY, JSON.stringify({ favoriteModels: "a.gguf" }));
    expect(loadSettings().favoriteModels).toEqual([]);
  });

  it("are one list for Chat and Code", () => {
    expect(patchForMode("code", { favoriteModels: ["a.gguf"] })).toEqual({ favoriteModels: ["a.gguf"] });
    const settings = { ...loadSettings(), favoriteModels: ["a.gguf"] };
    expect(settingsForMode(settings, "code").favoriteModels).toEqual(["a.gguf"]);
  });
});
