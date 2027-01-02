import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { imageFailure } from "../ai/engineErrors";
import { languages, translations } from "../translations";
import cloudFailures from "../../../shared/fixtures/tools/image-cloud-failure.json";

/** Image engine failures in the reader's words, each linked to its article where the site has one. */

let lang = "en";

beforeEach(() => {
  lang = "en";
  vi.stubGlobal("document", { documentElement: { get lang() { return lang; } } });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe("imageFailure", () => {
  it("links each engine failure to the article on it", () => {
    const cases: [Record<string, unknown>, string][] = [
      [{ code: "E_VRAM", params: { needGB: "2.5" } }, "image-out-of-memory"],
      [{ code: "E_ENGINE_START", params: { reason: "boom" } }, "image-engine-would-not-start"],
      [{ code: "E_CRASH" }, "image-engine-would-not-start"],
      [{ kind: "missing-library" }, "image-engine-would-not-start"],
      [{ kind: "needs-library", params: { library: "libgomp.so.1" } }, "image-engine-would-not-start"],
      [{ kind: "failed", error: "boom" }, "image-engine-would-not-start"],
      [{ kind: "unsupported-cpu" }, "image-engine-unsupported-cpu"],
      [{ code: "E_MODEL_HASH" }, "image-model-damaged"],
    ];
    for (const [result, slug] of cases) {
      expect(imageFailure(result), slug).toContain(`https://docs.draggy.org/error#${slug}`);
    }
  });

  it("fills in the numbers and names the message asks for", () => {
    expect(imageFailure({ code: "E_VRAM", params: { needGB: "6.0" } })).toContain("about 6.0 GB");
    expect(imageFailure({ code: "E_LORA", params: { name: "ink" } })).toContain("no LoRA called ink");
    expect(imageFailure({ code: "E_ENGINE_START", error: "x", params: { reason: "missing weights" } })).toContain("missing weights");
  });

  it("names a provider's image model that is gone and says where to pick another", () => {
    const text = imageFailure({ code: "E_MODEL_GONE", error: "unknown-provider", params: { model: "black-forest-labs/FLUX.2-pro" } });
    expect(text).toBe("black-forest-labs/FLUX.2-pro is no longer available. Pick another image model in Settings, under Models.");
  });

  it("keeps the engine's own words for a failure it has no message for", () => {
    expect(imageFailure({ code: "E_FAILED", error: "generate_image returned empty results" })).toContain("generate_image returned empty results");
  });

  it.each(cloudFailures.cases)("tells a cloud model's failure as a chat does: $name", ({ input, expected }) => {
    const { provider, text } = expected.params;
    const sentence = translations.en[expected.key].replace("{provider}", provider).replace("{text}", text);
    expect(imageFailure(input, { markdown: true })).toBe(`${sentence} [More about this error](https://docs.draggy.org/error#${expected.article})`);
  });

  it("links to the article in the reader's language", () => {
    lang = "fr";
    expect(imageFailure({ code: "E_VRAM", params: { needGB: "2" } }, { markdown: true })).toContain("](https://docs.draggy.org/fr/error#image-out-of-memory)");
  });
});

describe("the image messages in every language", () => {
  const keys = Object.keys(translations.en).filter((key) => /^(image|generateImageCommand)/.test(key));
  const placeholders = (text: string) => [...text.matchAll(/\{(\w+)\}/g)].map((match) => match[1]).sort();

  it("finds them", () => {
    expect(keys.length).toBeGreaterThanOrEqual(30);
  });

  for (const { code } of languages) {
    it(`${code} keeps the placeholders English has`, () => {
      const wrong = keys.filter((key) => placeholders(translations[code][key]).join() !== placeholders(translations.en[key]).join());
      expect(wrong).toEqual([]);
    });
  }
});
