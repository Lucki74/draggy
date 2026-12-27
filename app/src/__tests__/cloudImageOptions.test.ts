// @vitest-environment jsdom
import { describe, expect, it } from "vitest";
import { cloudImageGone, decodeImageChoice, encodeImageChoice, imageModelOptions } from "../images/cloudImageOptions";
import { migrateImageModel } from "../app/settings";

describe("image model migration", () => {
  it("turns a bare string into a local choice and keeps empty unset", () => {
    expect(migrateImageModel("flux-dev.gguf")).toEqual({ source: "local", model: "flux-dev.gguf" });
    expect(migrateImageModel("")).toEqual({ source: "local", model: "" });
    expect(migrateImageModel(undefined)).toEqual({ source: "local", model: "" });
  });

  it("keeps a saved cloud choice and drops a cloud choice with no provider", () => {
    expect(migrateImageModel({ source: "cloud", provider: "openai", model: "gpt-image-2.6-flare" })).toEqual({
      source: "cloud",
      provider: "openai",
      model: "gpt-image-2.6-flare",
    });
    expect(migrateImageModel({ source: "cloud", model: "x" })).toEqual({ source: "local", model: "x" });
  });

  it("moves the OpenRouter model nobody serves any more to the one after it", () => {
    const saved = { source: "cloud", model: "openai/gpt-5-image" };
    expect(migrateImageModel({ ...saved, provider: "openrouter" })).toEqual({ source: "cloud", provider: "openrouter", model: "openai/gpt-5.4-image-2" });
    expect(migrateImageModel({ ...saved, provider: "other" })).toEqual({ ...saved, provider: "other" });
  });
});

describe("image picker values", () => {
  it("round trips local and cloud choices, including model ids with colons", () => {
    const cloud = { source: "cloud" as const, provider: "openrouter", model: "google/gemini:free" };
    expect(decodeImageChoice(encodeImageChoice(cloud))).toEqual(cloud);
    const local = { source: "local" as const, model: "sdxl-turbo" };
    expect(decodeImageChoice(encodeImageChoice(local))).toEqual(local);
    expect(encodeImageChoice({ source: "local", model: "" })).toBe("");
  });
});

describe("a saved image model that left the list", () => {
  const cloud = [{ id: "openai", name: "OpenAI", models: ["gpt-image-2.6-flare"] }];

  it("is gone when its provider lists it no more or makes no pictures at all", () => {
    expect(cloudImageGone({ source: "cloud", provider: "openai", model: "gpt-image-2.6-flare" }, cloud)).toBe(false);
    expect(cloudImageGone({ source: "cloud", provider: "openai", model: "old" }, cloud)).toBe(true);
    expect(cloudImageGone({ source: "cloud", provider: "together", model: "black-forest-labs/FLUX.2-pro" }, cloud)).toBe(true);
  });

  it("is never a local or automatic choice", () => {
    expect(cloudImageGone({ source: "local", model: "sdxl-turbo" }, cloud)).toBe(false);
    expect(cloudImageGone({ source: "local", model: "" }, [])).toBe(false);
  });
});

describe("imageModelOptions grouping", () => {
  it("lists automatic, then local models, then one group per connected provider", () => {
    const options = imageModelOptions({
      localModels: [{ id: "sdxl-turbo", label: "SDXL Turbo" }],
      cloud: [
        { id: "openai", name: "OpenAI", models: ["gpt-image-2.6-flare"] },
        { id: "gemini", name: "Google Gemini", models: ["gemini-3.1-flash-image"] },
      ],
      automaticLabel: "Automatic",
      localLabel: "Local",
    });
    expect(options.map((option) => [option.label, option.group, option.groupType])).toEqual([
      ["Automatic", undefined, undefined],
      ["SDXL Turbo", "Local", "draggy"],
      ["gpt-image-2.6-flare", "OpenAI", "openai"],
      ["gemini-3.1-flash-image", "Google Gemini", "gemini"],
    ]);
  });

  it("omits providers with no models", () => {
    const options = imageModelOptions({
      localModels: [],
      cloud: [{ id: "xai", name: "xAI", models: [] }],
      automaticLabel: "Automatic",
      localLabel: "Local",
    });
    expect(options).toHaveLength(1);
  });
});
